//! Session-scoped `EvidenceStore` (`[e1]..[eN]`) and `DecisionMemory` mirroring
//! `TauricResearch/TradingAgents` (`src/tools/evidence-store.ts`, `src/tools/references.ts`,
//! `src/contracts/citations.ts`, `src/engine/memory.ts`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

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

/// Recorded committee or analyst decision tracked for forward price settlement & lesson recall.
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
}

/// Append-only decision memory that recalls prior theses per symbol and settles outcomes
/// against subsequent observed prices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DecisionMemory {
    decisions: Vec<DecisionRecord>,
    next_id: usize,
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

    /// Count of unsettled (open) decisions awaiting price settlement.
    pub fn open_count(&self) -> usize {
        self.decisions
            .iter()
            .filter(|d| d.settled_return_pct.is_none())
            .count()
    }

    /// Count of decisions already settled against subsequent price moves.
    pub fn settled_count(&self) -> usize {
        self.decisions
            .iter()
            .filter(|d| d.settled_return_pct.is_some())
            .count()
    }

    /// Retains at most the most recent `max_records` decisions to keep persisted state bounded.
    pub fn retain_recent(&mut self, max_records: usize) {
        if self.decisions.len() > max_records {
            let overflow = self.decisions.len().saturating_sub(max_records);
            self.decisions.drain(0..overflow);
        }
    }

    /// Serializes the full `DecisionMemory` ledger to pretty JSON for export / persistence.
    pub fn export_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("decision memory export failed: {e}"))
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

    /// Settles every open (unsettled) decision matching `symbol` against `current_price`,
    /// recording realized return percentage and a concise post-trade lesson.
    ///
    /// Returns the number of decisions settled.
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
                    format!(
                        "Target reached ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): bullish thesis validated.",
                        decision.entry_price
                    )
                } else if decision.stop_price > 0.0
                    && decision.stop_price < decision.entry_price
                    && current_price <= decision.stop_price
                {
                    format!(
                        "Stop invalidated ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): tighten entry confirmation and respect invalidation.",
                        decision.entry_price
                    )
                } else if raw_ret_pct >= 0.0 {
                    format!(
                        "Favorable drift ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}) aligned with {rating_upper} stance.",
                        decision.entry_price
                    )
                } else {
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
                    format!(
                        "Bear target reached ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): bearish thesis validated.",
                        decision.entry_price
                    )
                } else if decision.stop_price > decision.entry_price
                    && current_price >= decision.stop_price
                {
                    format!(
                        "Bear stop invalidated ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}): upside squeeze exceeded risk stop.",
                        decision.entry_price
                    )
                } else if raw_ret_pct <= 0.0 {
                    format!(
                        "Favorable downside move ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}) aligned with {rating_upper} stance.",
                        decision.entry_price
                    )
                } else {
                    format!(
                        "Adverse rally ({raw_ret_pct:+.2}% from ${:.2} to ${current_price:.2}) against {rating_upper} stance; review trend filters.",
                        decision.entry_price
                    )
                }
            } else {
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
                let outcome = match (d.settled_return_pct, d.lesson.as_deref()) {
                    (Some(r), Some(lesson)) => format!("Settled {r:+.2}% ({lesson})"),
                    (Some(r), None) => format!("Settled {r:+.2}%"),
                    _ => "Open / pending settlement".to_owned(),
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
        });
        assert_eq!(next_id, "d6", "imported DecisionMemory must preserve monotonic next_id");
    }
}
