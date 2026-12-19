//! Session-scoped `EvidenceStore` (`[e1]..[eN]`) and `DecisionMemory` mirroring
//! `TauricResearch/TradingAgents` (`src/tools/evidence-store.ts`, `src/tools/references.ts`,
//! `src/contracts/citations.ts`, `src/engine/memory.ts`).

use galer_types::Bar;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Maximum historical decisions retained in `DecisionMemory` (persisted in dedicated `redb` key `decision_ledger:v2`).
pub const MAX_DECISION_MEMORY_RECORDS: usize = 10_000;

/// Triple-barrier settlement outcome for recorded decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BarrierOutcome {
    #[default]
    Open,
    TpHit,
    SlHit,
    Timeout,
}

/// Single tool or computation result recorded in the session evidence ledger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceRecord {
    pub id: String,
    pub source: String,
    pub tool: String,
    pub as_of_ms: i64,
    pub summary: String,
    pub payload: Value,
}

/// Session-scoped evidence store assigning monotonic `[e1]..[eN]` identifiers,
/// resolving JSON path/index/slice references, and extracting cited IDs from prose.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EvidenceStore {
    records: Vec<EvidenceRecord>,
    next_id: usize,
}

impl EvidenceStore {
    /// Creates an empty session evidence store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Publishes a new evidence record under the next monotonic id (`e1`, `e2`, ...).
    pub fn publish(
        &mut self,
        source: impl Into<String>,
        tool: impl Into<String>,
        as_of_ms: i64,
        summary: impl Into<String>,
        payload: Value,
    ) -> String {
        self.next_id = self.next_id.saturating_add(1);
        let id = format!("e{}", self.next_id);
        self.records.push(EvidenceRecord {
            id: id.clone(),
            source: source.into(),
            tool: tool.into(),
            as_of_ms,
            summary: summary.into(),
            payload,
        });
        id
    }

    /// Looks up a recorded evidence block by its id (e.g. `"e1"`).
    pub fn get(&self, id: &str) -> Option<&EvidenceRecord> {
        self.records.iter().find(|rec| rec.id == id)
    }

    /// Returns all recorded evidence blocks in publication order.
    pub fn records(&self) -> &[EvidenceRecord] {
        &self.records
    }

    /// Number of recorded evidence blocks.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns true when no evidence blocks have been published yet.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Resolves a reference path into a recorded evidence payload.
    ///
    /// Supports:
    /// - Empty path (`""`) -> whole payload
    /// - Field traversal (`.field`, `a.b.c`)
    /// - Positive and negative array indexing (`[0]`, `[-1]`)
    /// - Python-style slicing (`[-20:]`, `[:5]`, `[2:10]`, `[:]`) on arrays and strings
    pub fn resolve_ref(&self, id: &str, path: &str) -> Option<Value> {
        let record = self.get(id)?;
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Some(record.payload.clone());
        }
        let steps = parse_ref_path(trimmed)?;
        let mut current = record.payload.clone();
        for step in steps {
            current = apply_ref_step(&current, &step)?;
        }
        Some(current)
    }

    /// Extracts deduplicated `[eN]` citation IDs in appearance order from `text`.
    ///
    /// Handles single brackets (`[e1]`), comma/semicolon lists (`[e1, e3; e4]`), and ranges
    /// (`[e1-e4]`, `[e1..e4]`, en-dash/em-dash). When expanding range interiors, uses stored
    /// records if present so only existing interior IDs are expanded.
    pub fn citations_of(&self, text: &str) -> Vec<String> {
        extract_citations_impl(text, (!self.records.is_empty()).then_some(self))
    }

    /// Returns cited IDs in `text` that do not exist in this store.
    pub fn missing_citations(&self, text: &str) -> Vec<String> {
        self.citations_of(text)
            .into_iter()
            .filter(|id| self.get(id).is_none())
            .collect()
    }
}

/// Extracts deduplicated `[eN]` citation IDs in appearance order from arbitrary text.
pub fn citations_of(text: &str) -> Vec<String> {
    extract_citations_impl(text, None)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RefStep {
    Field(String),
    Index(isize),
    Slice(Option<isize>, Option<isize>),
}

fn parse_ref_path(raw: &str) -> Option<Vec<RefStep>> {
    let trimmed = raw.strip_prefix('.').unwrap_or(raw);
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let mut pos = 0_usize;
    let mut steps = Vec::new();

    while pos < len {
        let b = *bytes.get(pos)?;
        if b == b'.' {
            pos = pos.saturating_add(1);
            if pos >= len {
                return None;
            }
            let next_b = *bytes.get(pos)?;
            if !is_ident_start(next_b) {
                return None;
            }
            let start = pos;
            while let Some(&c) = bytes.get(pos) {
                if is_ident_cont(c) {
                    pos = pos.saturating_add(1);
                } else {
                    break;
                }
            }
            let field = trimmed.get(start..pos)?;
            steps.push(RefStep::Field(field.to_owned()));
        } else if b == b'[' {
            pos = pos.saturating_add(1);
            let start = pos;
            let mut close = None;
            while let Some(&c) = bytes.get(pos) {
                if c == b']' {
                    close = Some(pos);
                    pos = pos.saturating_add(1);
                    break;
                }
                pos = pos.saturating_add(1);
            }
            let end = close?;
            let inside = trimmed.get(start..end)?.trim();
            if inside.is_empty() {
                return None;
            }
            if let Some((left, right)) = inside.split_once(':') {
                if right.contains(':') {
                    return None;
                }
                let from = parse_opt_isize(left.trim())?;
                let to = parse_opt_isize(right.trim())?;
                steps.push(RefStep::Slice(from, to));
            } else {
                let idx = inside.parse::<isize>().ok()?;
                steps.push(RefStep::Index(idx));
            }
        } else if is_ident_start(b) {
            // Only valid at start of path; after another step a dot is required.
            if !steps.is_empty() {
                return None;
            }
            let start = pos;
            while let Some(&c) = bytes.get(pos) {
                if is_ident_cont(c) {
                    pos = pos.saturating_add(1);
                } else {
                    break;
                }
            }
            let field = trimmed.get(start..pos)?;
            steps.push(RefStep::Field(field.to_owned()));
        } else {
            return None;
        }
    }

    if steps.is_empty() { None } else { Some(steps) }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn parse_opt_isize(s: &str) -> Option<Option<isize>> {
    if s.is_empty() {
        Some(None)
    } else {
        s.parse::<isize>().ok().map(Some)
    }
}

fn apply_ref_step(current: &Value, step: &RefStep) -> Option<Value> {
    match step {
        RefStep::Field(name) => current.as_object()?.get(name).cloned(),
        RefStep::Index(idx) => {
            let arr = current.as_array()?;
            let len = isize::try_from(arr.len()).ok()?;
            let resolved = if *idx < 0 { len.checked_add(*idx)? } else { *idx };
            if resolved < 0 || resolved >= len {
                return None;
            }
            let pos = usize::try_from(resolved).ok()?;
            arr.get(pos).cloned()
        }
        RefStep::Slice(start_opt, end_opt) => match current {
            Value::Array(arr) => {
                let (s, e) = resolve_slice_bounds(arr.len(), *start_opt, *end_opt)?;
                let sliced = arr.get(s..e)?;
                if sliced.is_empty() {
                    None
                } else {
                    Some(Value::Array(sliced.to_vec()))
                }
            }
            Value::String(text) => {
                let chars: Vec<char> = text.chars().collect();
                let (s, e) = resolve_slice_bounds(chars.len(), *start_opt, *end_opt)?;
                let sliced = chars.get(s..e)?;
                if sliced.is_empty() {
                    None
                } else {
                    Some(Value::String(sliced.iter().collect()))
                }
            }
            _ => None,
        },
    }
}

fn resolve_slice_bounds(
    len: usize,
    start_opt: Option<isize>,
    end_opt: Option<isize>,
) -> Option<(usize, usize)> {
    let n = isize::try_from(len).ok()?;
    let clamp_bound = |opt: Option<isize>, default: isize| -> isize {
        match opt {
            None => default,
            Some(v) if v < 0 => n.saturating_add(v).clamp(0, n),
            Some(v) => v.clamp(0, n),
        }
    };
    let s = usize::try_from(clamp_bound(start_opt, 0)).ok()?;
    let e = usize::try_from(clamp_bound(end_opt, n)).ok()?;
    if s >= e { None } else { Some((s, e)) }
}

fn extract_citations_impl(text: &str, store: Option<&EvidenceStore>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut i = 0_usize;

    while i < len {
        if chars.get(i) == Some(&'[') {
            let start = i.saturating_add(1);
            let mut end = None;
            let mut j = start;
            while j < len {
                match chars.get(j) {
                    Some(']') => {
                        end = Some(j);
                        break;
                    }
                    Some('[') => break,
                    _ => j = j.saturating_add(1),
                }
            }
            if let Some(close_idx) = end {
                if let Some(group_slice) = chars.get(start..close_idx) {
                    let group: String = group_slice.iter().collect();
                    if let Some(ids) = parse_citation_group(&group, store) {
                        for id in ids {
                            if seen.insert(id.clone()) {
                                out.push(id);
                            }
                        }
                    }
                }
                i = close_idx.saturating_add(1);
                continue;
            }
        }
        i = i.saturating_add(1);
    }

    out
}

fn parse_citation_group(group: &str, store: Option<&EvidenceStore>) -> Option<Vec<String>> {
    let trimmed = group.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for raw_item in trimmed.split([',', ';']) {
        let item = raw_item.trim();
        if item.is_empty() {
            return None;
        }
        if let Some((lhs, rhs)) = split_range_item(item) {
            let a = parse_evidence_num(lhs.trim())?;
            let b = parse_evidence_num(rhs.trim())?;
            out.push(format!("e{a}"));
            if a != b {
                let diff = a.abs_diff(b);
                if diff <= 128 {
                    if a < b {
                        for n in (a + 1)..b {
                            let cand = format!("e{n}");
                            if store.is_none_or(|st| st.get(&cand).is_some()) {
                                out.push(cand);
                            }
                        }
                    } else {
                        for n in ((b + 1)..a).rev() {
                            let cand = format!("e{n}");
                            if store.is_none_or(|st| st.get(&cand).is_some()) {
                                out.push(cand);
                            }
                        }
                    }
                }
                out.push(format!("e{b}"));
            }
        } else {
            let n = parse_evidence_num(item)?;
            out.push(format!("e{n}"));
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn split_range_item(item: &str) -> Option<(&str, &str)> {
    if let Some((a, b)) = item.split_once("..") {
        return Some((a, b));
    }
    for sep in ['-', '\u{2013}', '\u{2014}'] {
        if let Some((a, b)) = item.split_once(sep) {
            return Some((a, b));
        }
    }
    None
}

fn parse_evidence_num(token: &str) -> Option<usize> {
    let rest = token.strip_prefix('e')?;
    if rest.is_empty() || rest.starts_with('0') || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<usize>().ok().filter(|n| *n > 0)
}

/// Recorded committee or analyst decision tracked for bar-path triple-barrier settlement,
/// empirical probability calibration, and closed-loop lesson recall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub id: String,
    pub symbol: String,
    pub timeframe: String,
    pub rating: String,
    pub horizon: String,
    pub entry_price: f64,
    pub stop_price: f64,
    pub target_price: f64,
    pub confidence_score: f64,
    pub thesis_summary: String,
    pub evidence_ids: Vec<String>,
    pub recorded_at_ms: i64,
    pub settled_return_pct: Option<f64>,
    pub lesson: Option<String>,
    #[serde(default)]
    pub asset_class: String,
    #[serde(default)]
    pub regime: String,
    #[serde(default)]
    pub setup_family: String,
    #[serde(default)]
    pub predicted_p_tp: f64,
    #[serde(default)]
    pub expected_r: f64,
    #[serde(default)]
    pub horizon_bars: usize,
    #[serde(default)]
    pub cost_bps: f64,
    #[serde(default)]
    pub is_synthetic: bool,
    #[serde(default)]
    pub outcome: BarrierOutcome,
    #[serde(default)]
    pub realized_r: Option<f64>,
    #[serde(default)]
    pub mfe_r: f64,
    #[serde(default)]
    pub mae_r: f64,
    #[serde(default)]
    pub settled_at_ms: Option<i64>,
}

/// Single decile/quintile reliability bucket for empirical probability calibration UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReliabilityBin {
    pub bin_center: f64,
    pub predicted_mean: f64,
    pub observed_rate: f64,
    pub count: usize,
}

/// Closed-loop calibration diagnostics (Brier score, Brier Skill Score, ECE, reliability bins,
/// and L2-regularized Platt scaling parameters) persisted under `calibration_model:v1`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CalibrationSummary {
    pub settled_count: usize,
    pub brier_score: Option<f64>,
    pub baseline_brier: Option<f64>,
    pub brier_skill_score: Option<f64>,
    pub ece: Option<f64>,
    #[serde(default)]
    pub reliability_bins: Vec<ReliabilityBin>,
    pub platt_a: Option<f64>,
    pub platt_b: Option<f64>,
    #[serde(default)]
    pub platt_active: bool,
    #[serde(default)]
    pub regime_brier_skill: BTreeMap<String, f64>,
}

impl CalibrationSummary {
    /// Serializes calibration state to JSON for `calibration_model:v1` persistence.
    pub fn export_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| format!("calibration summary export failed: {e}"))
    }

    /// Deserializes calibration state from `calibration_model:v1` JSON.
    pub fn import_json(raw: &str) -> Result<Self, String> {
        serde_json::from_str(raw).map_err(|e| format!("calibration summary import failed: {e}"))
    }
}

/// Append-only decision memory that recalls prior theses per symbol, settles outcomes via
/// conservative SL-first bar-path scanning, and drives closed-loop Beta-Binomial / Platt calibration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DecisionMemory {
    decisions: Vec<DecisionRecord>,
    next_id: usize,
    #[serde(default)]
    cached_calibration: Option<CalibrationSummary>,
}

impl DecisionMemory {
    /// Creates an empty decision memory ledger.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a decision, auto-assigning a monotonic id (`d1`, `d2`, ...) if `id` is empty.
    pub fn record(&mut self, mut decision: DecisionRecord) -> String {
        self.next_id = self.next_id.saturating_add(1);
        if decision.id.trim().is_empty() {
            decision.id = format!("d{}", self.next_id);
        }
        let id = decision.id.clone();
        self.decisions.push(decision);
        self.retain_recent(MAX_DECISION_MEMORY_RECORDS);
        id
    }

    /// Recalls all decisions for `symbol` (case-insensitive), newest first.
    pub fn recall_for_symbol(&self, symbol: &str) -> Vec<&DecisionRecord> {
        let mut matched: Vec<(usize, &DecisionRecord)> = self
            .decisions
            .iter()
            .enumerate()
            .filter(|(_, d)| d.symbol.eq_ignore_ascii_case(symbol))
            .collect();
        matched.sort_by(|(idx_a, a), (idx_b, b)| {
            b.recorded_at_ms
                .cmp(&a.recorded_at_ms)
                .then_with(|| idx_b.cmp(idx_a))
        });
        matched.into_iter().map(|(_, d)| d).collect()
    }

    /// Returns all stored decisions in recording order.
    pub fn all(&self) -> &[DecisionRecord] {
        &self.decisions
    }

    /// Total number of recorded decisions.
    pub fn len(&self) -> usize {
        self.decisions.len()
    }

    /// Returns `true` when no decisions have been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.decisions.is_empty()
    }

    /// Count of unsettled (open) decisions awaiting bar-path settlement.
    pub fn open_count(&self) -> usize {
        self.decisions
            .iter()
            .filter(|d| d.settled_return_pct.is_none() && d.outcome == BarrierOutcome::Open)
            .count()
    }

    /// Count of decisions already settled against subsequent price moves.
    pub fn settled_count(&self) -> usize {
        self.decisions
            .iter()
            .filter(|d| d.settled_return_pct.is_some() || d.outcome != BarrierOutcome::Open)
            .count()
    }

    /// Retains at most the most recent `max_records` decisions to keep persisted state bounded.
    pub fn retain_recent(&mut self, max_records: usize) {
        if self.decisions.len() > max_records {
            let overflow = self.decisions.len().saturating_sub(max_records);
            self.decisions.drain(0..overflow);
        }
    }

    /// Serializes the full `DecisionMemory` ledger to pretty JSON for `decision_ledger:v2`.
    pub fn export_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| format!("decision memory export failed: {e}"))
    }

    /// Deserializes a `DecisionMemory` ledger from JSON, restoring monotonic `next_id`.
    pub fn import_json(raw: &str) -> Result<Self, String> {
        let mut mem: Self = serde_json::from_str(raw)
            .map_err(|e| format!("decision memory import failed: {e}"))?;
        let max_seen = mem
            .decisions
            .iter()
            .filter_map(|d| d.id.strip_prefix('d').and_then(|n| n.parse::<usize>().ok()))
            .max()
            .unwrap_or(0);
        mem.next_id = mem.next_id.max(max_seen).max(mem.decisions.len());
        Ok(mem)
    }

    /// Applies an imported `CalibrationSummary` snapshot from `calibration_model:v1`.
    pub fn set_cached_calibration(&mut self, cal: CalibrationSummary) {
        self.cached_calibration = Some(cal);
    }

    /// Settles open non-synthetic decisions for `(symbol, timeframe)` by scanning live OHLCV bars
    /// strictly after `recorded_at_ms`.
    ///
    /// Rules:
    /// - Strictly ignores `is_synthetic == true` records.
    /// - Checks conservative **SL-first** ordering on every bar, **exact TP** second.
    /// - Settles vertical **Timeout** ONLY once `bars_elapsed >= effective_horizon` (never prematurely
    ///   closing a live setup on the next turn!).
    /// - Tracks `mfe_r`, `mae_r`, cost-adjusted `realized_r`, and sign-correct `settled_return_pct`
    ///   for both longs and shorts.
    pub fn settle_against_bars(
        &mut self,
        symbol: &str,
        timeframe: &str,
        bars: &[Bar],
        fee_bps: f64,
        spread_bps: f64,
    ) -> usize {
        if bars.is_empty() {
            return 0;
        }
        let default_cost_bps = (2.0 * fee_bps.max(0.0) + spread_bps.max(0.0)).max(0.0);
        let mut settled_now = 0_usize;

        for decision in &mut self.decisions {
            if decision.is_synthetic
                || decision.outcome != BarrierOutcome::Open
                || decision.settled_return_pct.is_some()
                || !decision.symbol.eq_ignore_ascii_case(symbol)
                || (!timeframe.is_empty()
                    && !decision.timeframe.is_empty()
                    && !decision.timeframe.eq_ignore_ascii_case(timeframe))
                || !decision.entry_price.is_finite()
                || decision.entry_price <= 0.0
                || !decision.stop_price.is_finite()
                || decision.stop_price <= 0.0
            {
                continue;
            }

            let rating_upper = decision.rating.trim().to_uppercase();
            let is_long = match rating_upper.as_str() {
                "BUY" | "OVERWEIGHT" => true,
                "SELL" | "UNDERWEIGHT" => false,
                _ => continue,
            };

            let risk_dist = (decision.entry_price - decision.stop_price).abs();
            if risk_dist <= 1e-12 {
                continue;
            }
            let effective_cost_bps = if decision.cost_bps > 0.0 {
                decision.cost_bps
            } else {
                default_cost_bps
            };
            let cost_px = decision.entry_price * (effective_cost_bps / 10_000.0);
            let cost_r = cost_px / risk_dist;
            let effective_horizon = if decision.horizon_bars > 0 {
                decision.horizon_bars
            } else {
                24
            };

            let mut bars_elapsed = 0_usize;
            let mut mfe_r = decision.mfe_r;
            let mut mae_r = decision.mae_r;
            let mut resolved: Option<(BarrierOutcome, f64, i64)> = None;

            for bar in bars {
                if bar.time_ms <= decision.recorded_at_ms {
                    continue;
                }
                if !bar.high.is_finite() || !bar.low.is_finite() || !bar.close.is_finite() {
                    continue;
                }
                bars_elapsed = bars_elapsed.saturating_add(1);

                let (fav_move, adv_move) = if is_long {
                    (
                        (bar.high - decision.entry_price).max(0.0),
                        (decision.entry_price - bar.low).max(0.0),
                    )
                } else {
                    (
                        (decision.entry_price - bar.low).max(0.0),
                        (bar.high - decision.entry_price).max(0.0),
                    )
                };
                mfe_r = mfe_r.max(fav_move / risk_dist);
                mae_r = mae_r.max(adv_move / risk_dist);

                // Conservative SL-first ambiguity resolution
                let sl_hit = if is_long {
                    bar.low <= decision.stop_price
                } else {
                    bar.high >= decision.stop_price
                };
                if sl_hit {
                    // Gap-through uses adverse open fill when open gaps beyond stop
                    let exit_px = if is_long {
                        bar.open.min(decision.stop_price)
                    } else {
                        bar.open.max(decision.stop_price)
                    };
                    resolved = Some((BarrierOutcome::SlHit, exit_px, bar.time_ms));
                    break;
                }

                // Exact TP fill second (zero phantom gap bonus)
                let tp_hit = if is_long {
                    decision.target_price > decision.entry_price && bar.high >= decision.target_price
                } else {
                    decision.target_price > 0.0
                        && decision.target_price < decision.entry_price
                        && bar.low <= decision.target_price
                };
                if tp_hit {
                    resolved = Some((BarrierOutcome::TpHit, decision.target_price, bar.time_ms));
                    break;
                }

                // Vertical time-stop only once full horizon_bars has elapsed
                if bars_elapsed >= effective_horizon {
                    resolved = Some((BarrierOutcome::Timeout, bar.close, bar.time_ms));
                    break;
                }
            }

            decision.mfe_r = (mfe_r * 100.0).round() / 100.0;
            decision.mae_r = (mae_r * 100.0).round() / 100.0;

            if let Some((outcome, exit_px, exit_ms)) = resolved {
                let signed_move = if is_long {
                    exit_px - decision.entry_price
                } else {
                    decision.entry_price - exit_px
                };
                let net_r = (signed_move / risk_dist) - cost_r;
                let signed_ret_pct = ((signed_move - cost_px) / decision.entry_price) * 100.0;
                let rounded_r = (net_r * 100.0).round() / 100.0;
                let rounded_ret = (signed_ret_pct * 100.0).round() / 100.0;

                decision.outcome = outcome;
                decision.realized_r = Some(if rounded_r == 0.0 { 0.0 } else { rounded_r });
                decision.settled_return_pct =
                    Some(if rounded_ret == 0.0 { 0.0 } else { rounded_ret });
                decision.settled_at_ms = Some(exit_ms);
                decision.lesson = Some(match outcome {
                    BarrierOutcome::TpHit => format!(
                        "TP hit ({rounded_r:+.2}R, {rounded_ret:+.2}%, MFE {:.2}R / MAE {:.2}R in {bars_elapsed}b): {rating_upper} thesis validated.",
                        decision.mfe_r, decision.mae_r
                    ),
                    BarrierOutcome::SlHit => format!(
                        "SL invalidated ({rounded_r:+.2}R, {rounded_ret:+.2}%, MFE {:.2}R / MAE {:.2}R in {bars_elapsed}b): tighten entry pullback or regime filter.",
                        decision.mfe_r, decision.mae_r
                    ),
                    BarrierOutcome::Timeout => format!(
                        "Time-stop exit after {bars_elapsed}b ({rounded_r:+.2}R, {rounded_ret:+.2}%, MFE {:.2}R / MAE {:.2}R): momentum stalled before target.",
                        decision.mfe_r, decision.mae_r
                    ),
                    BarrierOutcome::Open => String::new(),
                });
                settled_now = settled_now.saturating_add(1);
            }
        }

        if settled_now > 0 {
            self.cached_calibration = Some(self.compute_calibration_summary());
        }
        settled_now
    }

    /// Computes closed-loop calibration diagnostics (`Brier Score`, `Brier Skill Score`, `ECE`,
    /// 5-bin reliability diagram, and L2-regularized Platt scaling when `n_settled >= 30`).
    pub fn calibration_summary(&self) -> CalibrationSummary {
        let live = self.compute_calibration_summary();
        if live.settled_count > 0 {
            live
        } else {
            self.cached_calibration.clone().unwrap_or(live)
        }
    }

    fn compute_calibration_summary(&self) -> CalibrationSummary {
        let mut samples: Vec<(f64, f64, &str)> = Vec::new();
        for d in &self.decisions {
            if d.is_synthetic {
                continue;
            }
            let y = match d.outcome {
                BarrierOutcome::TpHit => 1.0,
                BarrierOutcome::SlHit => 0.0,
                BarrierOutcome::Timeout => {
                    if d.realized_r.is_some_and(|r| r > 0.0) {
                        1.0
                    } else {
                        0.0
                    }
                }
                BarrierOutcome::Open => {
                    // Legacy settled records (prior to bar-path upgrade)
                    if let Some(ret) = d.settled_return_pct {
                        let rating_up = d.rating.trim().to_uppercase();
                        let is_short = rating_up == "SELL" || rating_up == "UNDERWEIGHT";
                        let win = if is_short { ret < 0.0 } else { ret > 0.0 };
                        if win { 1.0 } else { 0.0 }
                    } else {
                        continue;
                    }
                }
            };
            let p_raw = if d.predicted_p_tp.is_finite() && d.predicted_p_tp > 0.0 {
                d.predicted_p_tp.clamp(0.02, 0.98)
            } else if d.confidence_score.is_finite() && d.confidence_score > 0.0 {
                (d.confidence_score / 100.0).clamp(0.05, 0.95)
            } else {
                0.35
            };
            samples.push((p_raw, y, d.regime.as_str()));
        }

        let n = samples.len();
        if n == 0 {
            return CalibrationSummary::default();
        }
        let n_f = n as f64;
        let base_rate = samples.iter().map(|(_, y, _)| *y).sum::<f64>() / n_f;
        let brier = samples
            .iter()
            .map(|(p, y, _)| (p - y).powi(2))
            .sum::<f64>()
            / n_f;
        let baseline_brier = samples
            .iter()
            .map(|(_, y, _)| (base_rate - y).powi(2))
            .sum::<f64>()
            / n_f;
        let bss = if baseline_brier > 1e-12 {
            Some(((1.0 - brier / baseline_brier) * 10_000.0).round() / 10_000.0)
        } else {
            Some(0.0)
        };

        // 5-bin reliability histogram over [0, 1]
        let mut bins_acc: [(f64, f64, usize); 5] = [(0.0, 0.0, 0); 5];
        for (p, y, _) in &samples {
            let idx = ((*p * 5.0).floor() as usize).min(4);
            if let Some(slot) = bins_acc.get_mut(idx) {
                slot.0 += *p;
                slot.1 += *y;
                slot.2 = slot.2.saturating_add(1);
            }
        }
        let mut ece = 0.0_f64;
        let mut reliability_bins = Vec::with_capacity(5);
        for (idx, (sum_p, sum_y, cnt)) in bins_acc.into_iter().enumerate() {
            let center = (idx as f64 + 0.5) * 0.2;
            if cnt > 0 {
                let cnt_f = cnt as f64;
                let pred_mean = sum_p / cnt_f;
                let obs_rate = sum_y / cnt_f;
                ece += (cnt_f / n_f) * (pred_mean - obs_rate).abs();
                reliability_bins.push(ReliabilityBin {
                    bin_center: (center * 100.0).round() / 100.0,
                    predicted_mean: (pred_mean * 1000.0).round() / 1000.0,
                    observed_rate: (obs_rate * 1000.0).round() / 1000.0,
                    count: cnt,
                });
            } else {
                reliability_bins.push(ReliabilityBin {
                    bin_center: (center * 100.0).round() / 100.0,
                    predicted_mean: (center * 100.0).round() / 100.0,
                    observed_rate: 0.0,
                    count: 0,
                });
            }
        }

        // Per-regime Brier Skill Score for regime-level dampening when BSS < 0
        let mut regime_groups: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
        for (p, y, reg) in &samples {
            if !reg.trim().is_empty() {
                regime_groups
                    .entry((*reg).to_owned())
                    .or_default()
                    .push((*p, *y));
            }
        }
        let mut regime_brier_skill = BTreeMap::new();
        for (reg, grp) in regime_groups {
            if grp.len() >= 5 {
                let gf = grp.len() as f64;
                let br = grp.iter().map(|(_, y)| *y).sum::<f64>() / gf;
                let b_mod = grp.iter().map(|(p, y)| (p - y).powi(2)).sum::<f64>() / gf;
                let b_ref = grp.iter().map(|(_, y)| (br - y).powi(2)).sum::<f64>() / gf;
                let r_bss = if b_ref > 1e-12 {
                    ((1.0 - b_mod / b_ref) * 1000.0).round() / 1000.0
                } else {
                    0.0
                };
                regime_brier_skill.insert(reg, r_bss);
            }
        }

        // L2-regularized Platt scaling once n_settled >= 30
        let (platt_a, platt_b, platt_active) = if n >= 30 {
            let logits: Vec<f64> = samples
                .iter()
                .map(|(p, _, _)| {
                    let pc = p.clamp(1e-4, 1.0 - 1e-4);
                    (pc / (1.0 - pc)).ln()
                })
                .collect();
            let outcomes: Vec<f64> = samples.iter().map(|(_, y, _)| *y).collect();
            let (a, b) = galer_engine::galer_backtest::calibration::fit_platt_l2(&logits, &outcomes, 0.5);
            (
                Some((a * 10_000.0).round() / 10_000.0),
                Some((b * 10_000.0).round() / 10_000.0),
                true,
            )
        } else {
            (None, None, false)
        };

        CalibrationSummary {
            settled_count: n,
            brier_score: Some((brier * 10_000.0).round() / 10_000.0),
            baseline_brier: Some((baseline_brier * 10_000.0).round() / 10_000.0),
            brier_skill_score: bss,
            ece: Some((ece * 10_000.0).round() / 10_000.0),
            reliability_bins,
            platt_a,
            platt_b,
            platt_active,
            regime_brier_skill,
        }
    }

    /// Pools a walk-forward / model probability `raw_p` with live `DecisionMemory` hierarchical
    /// Beta-Binomial shrinkage (`global -> asset_class -> regime -> setup_family`, anchored at the
    /// Gambler's Ruin zero-edge prior `1 / (1 + R_eff)`) and optional L2-Platt recalibration
    /// (`n_settled >= 30`) in log-odds space.
    ///
    /// Returns `(calibrated_p, regime_bss_opt)`.
    pub fn pool_calibrated_probability(
        &self,
        raw_p: f64,
        asset_class: &str,
        regime: &str,
        setup_family: &str,
        r_eff: f64,
    ) -> (f64, Option<f64>) {
        let p_in = raw_p.clamp(0.02, 0.98);
        let r_safe = if r_eff.is_finite() && r_eff > 0.1 {
            r_eff
        } else {
            1.5
        };
        // Zero-edge Gambler's Ruin prior (NEVER 0.50!)
        let p0 = (1.0 / (1.0 + r_safe)).clamp(0.05, 0.90);

        let mut g_wins = 0.0_f64;
        let mut g_n = 0.0_f64;
        let mut ac_wins = 0.0_f64;
        let mut ac_n = 0.0_f64;
        let mut reg_wins = 0.0_f64;
        let mut reg_n = 0.0_f64;
        let mut fam_wins = 0.0_f64;
        let mut fam_n = 0.0_f64;

        for d in &self.decisions {
            if d.is_synthetic {
                continue;
            }
            let win = match d.outcome {
                BarrierOutcome::TpHit => 1.0,
                BarrierOutcome::SlHit => 0.0,
                BarrierOutcome::Timeout => {
                    if d.realized_r.is_some_and(|r| r > 0.0) {
                        1.0
                    } else {
                        0.0
                    }
                }
                BarrierOutcome::Open => continue,
            };
            g_wins += win;
            g_n += 1.0;
            if !asset_class.is_empty() && d.asset_class.eq_ignore_ascii_case(asset_class) {
                ac_wins += win;
                ac_n += 1.0;
            }
            if !regime.is_empty() && d.regime.eq_ignore_ascii_case(regime) {
                reg_wins += win;
                reg_n += 1.0;
            }
            if !setup_family.is_empty() && d.setup_family.eq_ignore_ascii_case(setup_family) {
                fam_wins += win;
                fam_n += 1.0;
            }
        }

        let summary = self.calibration_summary();
        let reg_bss = summary.regime_brier_skill.get(regime).copied();

        if g_n < 1.0 {
            return (p_in, reg_bss);
        }

        // Hierarchical Beta-Binomial shrinkage: prior -> global -> asset_class -> regime -> setup_family
        let k = 10.0_f64;
        let p_global = (k * p0 + g_wins) / (k + g_n);
        let p_ac = (k * p_global + ac_wins) / (k + ac_n);
        let p_reg = (k * p_ac + reg_wins) / (k + reg_n);
        let p_live = (k * p_reg + fam_wins) / (k + fam_n);

        // Apply L2 Platt scaling to raw_p if active (n >= 30)
        let p_model = match (summary.platt_active, summary.platt_a, summary.platt_b) {
            (true, Some(a), Some(b)) => {
                let logit = (p_in / (1.0 - p_in)).ln();
                sigmoid(a * logit + b).clamp(0.02, 0.98)
            }
            _ => p_in,
        };

        // Pool walk-forward/Platt model and live empirical posterior in log-odds space
        // Weight on live empirical history grows smoothly up to 0.50 as live settled N grows.
        let w_live = (g_n / (g_n + 20.0)).min(0.50);
        let logit_m = (p_model / (1.0 - p_model)).ln();
        let logit_l = (p_live.clamp(0.02, 0.98) / (1.0 - p_live.clamp(0.02, 0.98))).ln();
        let mut pooled = sigmoid((1.0 - w_live) * logit_m + w_live * logit_l);

        // Dampen back toward Gambler's Ruin zero-edge prior if rolling regime BSS < 0
        if reg_bss.is_some_and(|bss| bss < 0.0) {
            pooled = 0.5 * pooled + 0.5 * p0;
        }
        (pooled.clamp(0.02, 0.98), reg_bss)
    }

    /// Legacy scalar-price settlement retained for backward-compatible tests only; production
    /// code uses [`DecisionMemory::settle_against_bars`] so live trades are never prematurely closed.
    pub fn settle_against_price(&mut self, symbol: &str, current_price: f64) -> usize {
        if !current_price.is_finite() || current_price <= 0.0 {
            return 0;
        }
        let mut settled_count = 0_usize;
        for decision in &mut self.decisions {
            if !decision.symbol.eq_ignore_ascii_case(symbol)
                || decision.settled_return_pct.is_some()
                || !decision.entry_price.is_finite()
                || decision.entry_price <= 0.0
            {
                continue;
            }
            let raw_ret_pct = ((current_price / decision.entry_price) - 1.0) * 100.0;
            let rounded_ret = (raw_ret_pct * 100.0).round() / 100.0;
            decision.settled_return_pct = Some(if rounded_ret == 0.0 { 0.0 } else { rounded_ret });

            let rating_upper = decision.rating.trim().to_uppercase();
            let lesson = if rating_upper == "BUY" || rating_upper == "OVERWEIGHT" {
                if decision.target_price > decision.entry_price
                    && current_price >= decision.target_price
                {
                    decision.outcome = BarrierOutcome::TpHit;
                    format!(
                        "Target reached ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): bullish thesis validated.",
                        decision.entry_price
                    )
                } else if decision.stop_price > 0.0
                    && decision.stop_price < decision.entry_price
                    && current_price <= decision.stop_price
                {
                    decision.outcome = BarrierOutcome::SlHit;
                    format!(
                        "Stop invalidated ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): tighten entry confirmation and respect invalidation.",
                        decision.entry_price
                    )
                } else if raw_ret_pct >= 0.0 {
                    decision.outcome = BarrierOutcome::Timeout;
                    format!(
                        "Favorable drift ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}) aligned with {rating_upper} stance.",
                        decision.entry_price
                    )
                } else {
                    decision.outcome = BarrierOutcome::Timeout;
                    format!(
                        "Adverse move ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}) against {rating_upper} stance; re-check regime and momentum.",
                        decision.entry_price
                    )
                }
            } else if rating_upper == "SELL" || rating_upper == "UNDERWEIGHT" {
                if decision.target_price > 0.0
                    && decision.target_price < decision.entry_price
                    && current_price <= decision.target_price
                {
                    decision.outcome = BarrierOutcome::TpHit;
                    format!(
                        "Bear target reached ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): bearish thesis validated.",
                        decision.entry_price
                    )
                } else if decision.stop_price > decision.entry_price
                    && current_price >= decision.stop_price
                {
                    decision.outcome = BarrierOutcome::SlHit;
                    format!(
                        "Bear stop invalidated ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): upside squeeze exceeded risk stop.",
                        decision.entry_price
                    )
                } else if raw_ret_pct <= 0.0 {
                    decision.outcome = BarrierOutcome::Timeout;
                    format!(
                        "Favorable downside move ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}) aligned with {rating_upper} stance.",
                        decision.entry_price
                    )
                } else {
                    decision.outcome = BarrierOutcome::Timeout;
                    format!(
                        "Adverse rally ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}) against {rating_upper} stance; review trend filters.",
                        decision.entry_price
                    )
                }
            } else {
                decision.outcome = BarrierOutcome::Timeout;
                format!(
                    "Neutral {rating_upper} stance observed {raw_ret_pct:+.2}% move (${:.2} -> ${current_price:.2}).",
                    decision.entry_price
                )
            };

            decision.lesson = Some(lesson);
            settled_count = settled_count.saturating_add(1);
        }
        settled_count
    }

    /// Formats recalled history for `symbol` as a concise context block.
    pub fn format_recall_summary(&self, symbol: &str) -> String {
        let items = self.recall_for_symbol(symbol);
        if items.is_empty() {
            return format!("No prior decisions recorded for {symbol}.");
        }
        let lines: Vec<String> = items
            .into_iter()
            .take(5)
            .map(|d| {
                let outcome = match (d.realized_r, d.settled_return_pct, d.lesson.as_deref()) {
                    (Some(rr), Some(r), Some(lesson)) => {
                        format!("Settled {rr:+.2}R / {r:+.2}% ({lesson})")
                    }
                    (None, Some(r), Some(lesson)) => format!("Settled {r:+.2}% ({lesson})"),
                    (_, Some(r), None) => format!("Settled {r:+.2}%"),
                    _ => "Open / pending bar-path settlement".to_owned(),
                };
                format!(
                    "- [{}] {} {} ({}, entry ${:.2}, stop ${:.2}, target ${:.2}): {} | {}",
                    d.id,
                    d.symbol,
                    d.rating,
                    d.horizon,
                    d.entry_price,
                    d.stop_price,
                    d.target_price,
                    d.thesis_summary,
                    outcome
                )
            })
            .collect();
        lines.join("\n")
    }
}

fn sigmoid(x: f64) -> f64 {
    if x >= 0.0 {
        1.0 / (1.0 + (-x).exp())
    } else {
        let ex = x.exp();
        ex / (1.0 + ex)
    }
}

/// Pure-Rust L2-regularized Newton-Raphson Platt scaling (`P(y=1|x) = sigmoid(a*x + b)`).
pub fn fit_platt_l2_newton(scores: &[f64], outcomes: &[f64], l2: f64) -> (f64, f64) {
    let n = scores.len().min(outcomes.len());
    if n == 0 {
        return (1.0, 0.0);
    }
    let reg = l2.max(1e-4);
    let mut a = 1.0_f64;
    let mut b = 0.0_f64;
    for _ in 0..25 {
        let mut g_a = reg * (a - 1.0);
        let mut g_b = reg * b;
        let mut h_aa = reg;
        let mut h_bb = reg;
        let mut h_ab = 0.0_f64;
        for i in 0..n {
            let x = scores.get(i).copied().unwrap_or(0.0);
            let y = outcomes.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            let p = sigmoid(a * x + b);
            let w = (p * (1.0 - p)).max(1e-6);
            let diff = p - y;
            g_a += diff * x;
            g_b += diff;
            h_aa += w * x * x;
            h_bb += w;
            h_ab += w * x;
        }
        let det = h_aa * h_bb - h_ab * h_ab;
        if !det.is_finite() || det.abs() < 1e-12 {
            break;
        }
        let step_a = (h_bb * g_a - h_ab * g_b) / det;
        let step_b = (-h_ab * g_a + h_aa * g_b) / det;
        a = (a - step_a).clamp(0.1, 5.0);
        b = (b - step_b).clamp(-4.0, 4.0);
        if step_a.abs() < 1e-6 && step_b.abs() < 1e-6 {
            break;
        }
    }
    (a, b)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn evidence_store_publishes_monotonic_ids_and_resolves_paths_and_slices() {
        let mut store = EvidenceStore::new();
        let id1 = store.publish(
            "galer-compute",
            "returns_risk",
            1_700_000_000_000,
            "BTCUSDT risk metrics",
            json!({
                "closes": [100.0, 102.0, 101.0, 105.0, 110.0],
                "nested": {
                    "label": "BTCUSDT",
                    "periods": [
                        { "window": "5b", "ret": 10.0 },
                        { "window": "20b", "ret": 24.5 }
                    ]
                }
            }),
        );
        let id2 = store.publish(
            "galer-liquidity",
            "nbbo",
            1_700_000_000_100,
            "NBBO spread",
            json!({ "spread_bps": 1.25 }),
        );

        assert_eq!(id1, "e1");
        assert_eq!(id2, "e2");
        assert_eq!(store.records().len(), 2);
        assert_eq!(store.get("e1").unwrap().tool, "returns_risk");

        // Whole payload
        assert!(store.resolve_ref("e1", "").is_some());
        // Nested field & positive/negative indices
        assert_eq!(store.resolve_ref("e1", ".closes[0]"), Some(json!(100.0)));
        assert_eq!(store.resolve_ref("e1", "closes[-1]"), Some(json!(110.0)));
        assert_eq!(store.resolve_ref("e1", "closes[-2]"), Some(json!(105.0)));
        assert_eq!(
            store.resolve_ref("e1", "nested.periods[1].window"),
            Some(json!("20b"))
        );
        assert_eq!(
            store.resolve_ref("e1", "nested.periods[-1].ret"),
            Some(json!(24.5))
        );
        // Slicing
        assert_eq!(
            store.resolve_ref("e1", "closes[-2:]"),
            Some(json!([105.0, 110.0]))
        );
        assert_eq!(
            store.resolve_ref("e1", "closes[:2]"),
            Some(json!([100.0, 102.0]))
        );
        assert_eq!(
            store.resolve_ref("e1", "closes[1:4]"),
            Some(json!([102.0, 101.0, 105.0]))
        );
        assert_eq!(
            store.resolve_ref("e1", "nested.label[:3]"),
            Some(json!("BTC"))
        );
        // Out of bounds / invalid paths return None without panicking
        assert_eq!(store.resolve_ref("e1", "closes[99]"), None);
        assert_eq!(store.resolve_ref("e1", "closes[-99]"), None);
        assert_eq!(store.resolve_ref("e1", "closes[4:2]"), None);
        assert_eq!(store.resolve_ref("e1", "closes[0:3:1]"), None);
        assert_eq!(store.resolve_ref("e99", "closes"), None);
    }

    #[test]
    fn citations_of_deduplicates_in_appearance_order_and_expands_ranges() {
        let mut store = EvidenceStore::new();
        for n in 1..=5 {
            store.publish("src", "tool", n * 1000, format!("rec {n}"), json!({}));
        }
        let text = "Price [e2] rose on momentum [e1, e2; e4] while risks [e3-e5] and [not-a-cite] [e0] appeared.";
        let cited = store.citations_of(text);
        assert_eq!(cited, vec!["e2", "e1", "e4", "e3", "e5"]);
        assert!(store.missing_citations(text).is_empty());

        let free_cited = citations_of("Check [e7] then [e1..e3] and again [e2].");
        assert_eq!(free_cited, vec!["e7", "e1", "e2", "e3"]);
    }

    #[test]
    fn decision_memory_records_recalls_and_settles_against_price() {
        let mut mem = DecisionMemory::new();
        let d1 = mem.record(DecisionRecord {
            id: String::new(),
            symbol: "BINANCE:BTCUSDT".to_owned(),
            timeframe: "15m".to_owned(),
            rating: "BUY".to_owned(),
            horizon: "Swing (2-10 days)".to_owned(),
            entry_price: 100.0,
            stop_price: 95.0,
            target_price: 112.0,
            confidence_score: 78.0,
            thesis_summary: "EMA stack + breakout volume".to_owned(),
            evidence_ids: vec!["e1".to_owned(), "e2".to_owned()],
            recorded_at_ms: 1_000,
            settled_return_pct: None,
            lesson: None,
            asset_class: "crypto".to_owned(),
            regime: "TrendUp".to_owned(),
            setup_family: "pullback".to_owned(),
            predicted_p_tp: 0.48,
            expected_r: 0.25,
            horizon_bars: 20,
            cost_bps: 12.0,
            is_synthetic: false,
            outcome: BarrierOutcome::Open,
            realized_r: None,
            mfe_r: 0.0,
            mae_r: 0.0,
            settled_at_ms: None,
        });
        let d2 = mem.record(DecisionRecord {
            id: String::new(),
            symbol: "BINANCE:ETHUSDT".to_owned(),
            timeframe: "1h".to_owned(),
            rating: "SELL".to_owned(),
            horizon: "Intraday".to_owned(),
            entry_price: 200.0,
            stop_price: 210.0,
            target_price: 180.0,
            confidence_score: 65.0,
            thesis_summary: "Breakdown below EMA50".to_owned(),
            evidence_ids: vec!["e1".to_owned()],
            recorded_at_ms: 2_000,
            settled_return_pct: None,
            lesson: None,
            asset_class: "crypto".to_owned(),
            regime: "TrendDown".to_owned(),
            setup_family: "pullback".to_owned(),
            predicted_p_tp: 0.44,
            expected_r: 0.20,
            horizon_bars: 20,
            cost_bps: 12.0,
            is_synthetic: false,
            outcome: BarrierOutcome::Open,
            realized_r: None,
            mfe_r: 0.0,
            mae_r: 0.0,
            settled_at_ms: None,
        });
        assert_eq!(d1, "d1");
        assert_eq!(d2, "d2");
        assert_eq!(mem.recall_for_symbol("binance:btcusdt").len(), 1);

        let settled = mem.settle_against_price("BINANCE:BTCUSDT", 115.0);
        assert_eq!(settled, 1);
        let btc = mem.recall_for_symbol("BINANCE:BTCUSDT");
        assert_eq!(btc.first().unwrap().settled_return_pct, Some(15.0));
        assert!(
            btc.first()
                .unwrap()
                .lesson
                .as_deref()
                .is_some_and(|l| l.contains("Target reached"))
        );

        // Settling again does not overwrite already-settled records
        assert_eq!(mem.settle_against_price("BINANCE:BTCUSDT", 80.0), 0);
        assert_eq!(
            mem.recall_for_symbol("BINANCE:BTCUSDT")
                .first()
                .unwrap()
                .settled_return_pct,
            Some(15.0)
        );

        // Bearish settlement (target reached) + summary formatting
        let settled_eth = mem.settle_against_price("BINANCE:ETHUSDT", 175.0);
        assert_eq!(settled_eth, 1);
        let eth = mem.recall_for_symbol("BINANCE:ETHUSDT");
        assert_eq!(eth.first().unwrap().settled_return_pct, Some(-12.5));
        assert!(
            eth.first()
                .unwrap()
                .lesson
                .as_deref()
                .is_some_and(|l| l.contains("Bear target reached"))
        );
        let summary = mem.format_recall_summary("BINANCE:ETHUSDT");
        assert!(summary.contains("BINANCE:ETHUSDT"));
        assert!(summary.contains("Settled -12.50%"));
        assert_eq!(mem.all().len(), 2);
    }

    #[test]
    fn missing_citations_and_reverse_ranges_work() {
        let mut store = EvidenceStore::new();
        for n in 1..=4 {
            store.publish("src", "tool", n * 1000, format!("r{n}"), json!({}));
        }
        let cited = store.citations_of("Reverse [e4-e2] and missing [e9]");
        assert_eq!(cited, vec!["e4", "e3", "e2", "e9"]);
        assert_eq!(store.missing_citations("Reverse [e4-e2] and missing [e9]"), vec!["e9"]);
    }

    #[test]
    fn decision_memory_json_export_import_retain_and_counts_work() {
        let mut mem = DecisionMemory::new();
        assert!(mem.is_empty());
        for idx in 1..=5 {
            mem.record(DecisionRecord {
                id: String::new(),
                symbol: "BINANCE:BTCUSDT".to_owned(),
                timeframe: "15m".to_owned(),
                rating: "BUY".to_owned(),
                horizon: "Intraday".to_owned(),
                entry_price: 90_000.0 + (idx as f64) * 100.0,
                stop_price: 89_000.0,
                target_price: 94_000.0,
                confidence_score: 70.0,
                thesis_summary: format!("Setup #{idx}"),
                evidence_ids: vec!["e1".to_owned()],
                recorded_at_ms: idx * 1_000,
                settled_return_pct: None,
                lesson: None,
                asset_class: "crypto".to_owned(),
                regime: "TrendUp".to_owned(),
                setup_family: "pullback".to_owned(),
                predicted_p_tp: 0.45,
                expected_r: 0.22,
                horizon_bars: 20,
                cost_bps: 10.0,
                is_synthetic: false,
                outcome: BarrierOutcome::Open,
                realized_r: None,
                mfe_r: 0.0,
                mae_r: 0.0,
                settled_at_ms: None,
            });
        }
        assert_eq!(mem.len(), 5);
        assert_eq!(mem.open_count(), 5);
        assert_eq!(mem.settled_count(), 0);

        mem.retain_recent(3);
        assert_eq!(mem.len(), 3);
        assert_eq!(mem.all().first().unwrap().id, "d3");

        let settled = mem.settle_against_price("BINANCE:BTCUSDT", 95_000.0);
        assert_eq!(settled, 3);
        assert_eq!(mem.open_count(), 0);
        assert_eq!(mem.settled_count(), 3);

        let raw = mem.export_json().unwrap();
        let mut restored = DecisionMemory::import_json(&raw).unwrap();
        assert_eq!(restored.len(), 3);
        assert_eq!(restored.settled_count(), 3);
        let next_id = restored.record(DecisionRecord {
            id: String::new(),
            symbol: "NASDAQ:NVDA".to_owned(),
            timeframe: "1D".to_owned(),
            rating: "HOLD".to_owned(),
            horizon: "Position".to_owned(),
            entry_price: 140.0,
            stop_price: 132.0,
            target_price: 160.0,
            confidence_score: 55.0,
            thesis_summary: "Consolidation".to_owned(),
            evidence_ids: vec!["e2".to_owned()],
            recorded_at_ms: 9_000,
            settled_return_pct: None,
            lesson: None,
            asset_class: "equity".to_owned(),
            regime: "MeanRevertRange".to_owned(),
            setup_family: "wait".to_owned(),
            predicted_p_tp: 0.30,
            expected_r: 0.0,
            horizon_bars: 15,
            cost_bps: 8.0,
            is_synthetic: false,
            outcome: BarrierOutcome::Open,
            realized_r: None,
            mfe_r: 0.0,
            mae_r: 0.0,
            settled_at_ms: None,
        });
        assert_eq!(next_id, "d6", "imported DecisionMemory must preserve monotonic next_id");
    }

    #[test]
    fn decision_memory_settle_against_bars_respects_sl_first_horizon_and_synthetic() {
        let mut mem = DecisionMemory::new();
        mem.record(DecisionRecord {
            id: String::new(),
            symbol: "BINANCE:BTCUSDT".to_owned(),
            timeframe: "15m".to_owned(),
            rating: "BUY".to_owned(),
            horizon: "Intraday".to_owned(),
            entry_price: 100.0,
            stop_price: 95.0,
            target_price: 110.0,
            confidence_score: 60.0,
            thesis_summary: "Live pullback".to_owned(),
            evidence_ids: vec!["e1".to_owned()],
            recorded_at_ms: 1_000,
            settled_return_pct: None,
            lesson: None,
            asset_class: "crypto".to_owned(),
            regime: "TrendUp".to_owned(),
            setup_family: "pullback".to_owned(),
            predicted_p_tp: 0.45,
            expected_r: 0.30,
            horizon_bars: 5,
            cost_bps: 10.0,
            is_synthetic: false,
            outcome: BarrierOutcome::Open,
            realized_r: None,
            mfe_r: 0.0,
            mae_r: 0.0,
            settled_at_ms: None,
        });
        mem.record(DecisionRecord {
            id: String::new(),
            symbol: "BINANCE:BTCUSDT".to_owned(),
            timeframe: "15m".to_owned(),
            rating: "BUY".to_owned(),
            horizon: "Intraday".to_owned(),
            entry_price: 100.0,
            stop_price: 95.0,
            target_price: 110.0,
            confidence_score: 60.0,
            thesis_summary: "Synthetic test".to_owned(),
            evidence_ids: vec!["e1".to_owned()],
            recorded_at_ms: 1_000,
            settled_return_pct: None,
            lesson: None,
            asset_class: "crypto".to_owned(),
            regime: "TrendUp".to_owned(),
            setup_family: "pullback".to_owned(),
            predicted_p_tp: 0.45,
            expected_r: 0.30,
            horizon_bars: 5,
            cost_bps: 10.0,
            is_synthetic: true,
            outcome: BarrierOutcome::Open,
            realized_r: None,
            mfe_r: 0.0,
            mae_r: 0.0,
            settled_at_ms: None,
        });

        // 1 bar only inside range -> MUST NOT prematurely settle!
        let short_bars = vec![Bar {
            time_ms: 2_000,
            open: 100.0,
            high: 102.0,
            low: 99.0,
            close: 101.0,
            volume: 100.0,
        }];
        assert_eq!(mem.settle_against_bars("BINANCE:BTCUSDT", "15m", &short_bars, 5.0, 2.0), 0);
        assert_eq!(mem.open_count(), 2);

        // Bar touching both SL (94) and TP (112) -> conservative SL-first MUST settle as SlHit;
        // synthetic record MUST stay ignored!
        let both_bars = vec![
            short_bars.first().copied().unwrap(),
            Bar {
                time_ms: 3_000,
                open: 101.0,
                high: 112.0,
                low: 94.0,
                close: 108.0,
                volume: 200.0,
            },
        ];
        assert_eq!(mem.settle_against_bars("BINANCE:BTCUSDT", "15m", &both_bars, 5.0, 2.0), 1);
        let d1 = mem.all().first().unwrap();
        assert_eq!(d1.outcome, BarrierOutcome::SlHit);
        assert!(d1.realized_r.unwrap() < -1.0); // includes cost_r
        assert_eq!(mem.all().get(1).unwrap().outcome, BarrierOutcome::Open);

        let cal = mem.calibration_summary();
        assert_eq!(cal.settled_count, 1);
        assert!(cal.brier_score.is_some());
        let raw_cal = cal.export_json().unwrap();
        assert_eq!(CalibrationSummary::import_json(&raw_cal).unwrap().settled_count, 1);
    }

    #[test]
    fn phase4_platt_scaling_brier_skill_calibration_summary_and_pooling() {
        let mut mem = DecisionMemory::new();
        for idx in 0..40_i64 {
            let is_win = idx < 25;
            mem.record(DecisionRecord {
                id: String::new(),
                symbol: "BINANCE:BTCUSDT".to_owned(),
                timeframe: "15m".to_owned(),
                rating: "BUY".to_owned(),
                horizon: "Intraday".to_owned(),
                entry_price: 100.0,
                stop_price: 96.0,
                target_price: 108.0,
                confidence_score: if is_win { 72.0 } else { 28.0 },
                thesis_summary: format!("Live setup {idx}"),
                evidence_ids: vec!["e1".to_owned(), "e8".to_owned()],
                recorded_at_ms: 1_000 + idx * 100,
                settled_return_pct: Some(if is_win { 8.0 } else { -4.0 }),
                lesson: Some("settled".to_owned()),
                asset_class: "crypto".to_owned(),
                regime: "TrendUp".to_owned(),
                setup_family: "pullback".to_owned(),
                predicted_p_tp: if is_win { 0.72 } else { 0.28 },
                expected_r: 0.35,
                horizon_bars: 20,
                cost_bps: 10.0,
                is_synthetic: false,
                outcome: if is_win {
                    BarrierOutcome::TpHit
                } else {
                    BarrierOutcome::SlHit
                },
                realized_r: Some(if is_win { 1.95 } else { -1.03 }),
                mfe_r: if is_win { 2.0 } else { 0.2 },
                mae_r: if is_win { 0.1 } else { 1.0 },
                settled_at_ms: Some(2_000 + idx * 100),
            });
        }
        // Add 5 synthetic records -> MUST be excluded from calibration_summary!
        for idx in 0..5_i64 {
            mem.record(DecisionRecord {
                id: String::new(),
                symbol: "BINANCE:BTCUSDT".to_owned(),
                timeframe: "15m".to_owned(),
                rating: "BUY".to_owned(),
                horizon: "Intraday".to_owned(),
                entry_price: 100.0,
                stop_price: 96.0,
                target_price: 108.0,
                confidence_score: 90.0,
                thesis_summary: format!("Synthetic {idx}"),
                evidence_ids: vec!["e1".to_owned()],
                recorded_at_ms: 9_000 + idx * 100,
                settled_return_pct: Some(-4.0),
                lesson: None,
                asset_class: "crypto".to_owned(),
                regime: "TrendUp".to_owned(),
                setup_family: "pullback".to_owned(),
                predicted_p_tp: 0.90,
                expected_r: 0.5,
                horizon_bars: 20,
                cost_bps: 10.0,
                is_synthetic: true,
                outcome: BarrierOutcome::SlHit,
                realized_r: Some(-1.05),
                mfe_r: 0.0,
                mae_r: 1.0,
                settled_at_ms: Some(10_000 + idx * 100),
            });
        }

        let cal = mem.calibration_summary();
        assert_eq!(cal.settled_count, 40, "synthetic records must be excluded from calibration");
        assert!(cal.platt_active, "L2 Platt scaling must activate at n >= 30");
        assert!(cal.platt_a.is_some() && cal.platt_b.is_some());
        assert!(
            cal.brier_skill_score.is_some_and(|bss| bss > 0.0),
            "well-calibrated signals must produce positive BSS, got {:?}",
            cal.brier_skill_score
        );
        assert_eq!(cal.reliability_bins.len(), 5);
        assert!(cal.ece.is_some_and(|e| e < 0.35));

        let (pooled_hi, reg_bss) =
            mem.pool_calibrated_probability(0.65, "crypto", "TrendUp", "pullback", 2.0);
        let (pooled_lo, _) =
            mem.pool_calibrated_probability(0.30, "crypto", "TrendUp", "pullback", 2.0);
        assert!(pooled_hi > pooled_lo);
        assert!(reg_bss.is_some_and(|b| b > 0.0));
        assert_eq!(MAX_DECISION_MEMORY_RECORDS, 10_000);
    }
}
