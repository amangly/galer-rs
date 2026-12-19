//! Pure-Rust Triple-Barrier Purged Walk-Forward Calibration Engine (López de Prado, AFML).
//!
//! Computes cost-adjusted, causally filled triple-barrier outcomes (`TpHit` / `SlHit` / `Timeout` / `Open`)
//! with conservative intrabar SL-first ordering, AFML Ch. 4 event uniqueness (`n_eff`),
//! zero-edge Gambler's Ruin Beta-Binomial shrinkage (`p0 = 1 / (1 + R_eff)`), 5-fold purged/embargoed
//! expanding walk-forward Pardo `WFE`, Bailey–López de Prado `PSR`/`DSR`, L2-regularized Platt scaling,
//! and a strict selective `WAIT` abstention gate.

use galer_indicators::atr;
use galer_series::BarSeries;
use galer_types::Bar;
use serde::{Deserialize, Serialize};

/// Triple-barrier exit classification for a single historical setup evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BarrierOutcome {
    TpHit,
    SlHit,
    Timeout,
    #[default]
    Open,
}

/// Realistic execution friction model (all quantities in basis points, `1 bp = 0.01%`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CostModel {
    pub spread_bps: f64,
    pub fee_bps_per_side: f64,
    pub slip_bps_per_side: f64,
    pub funding_bps_per_8h: f64,
}

impl Default for CostModel {
    fn default() -> Self {
        Self::for_asset_class("crypto", false)
    }
}

impl CostModel {
    /// Returns conservative Tier-0 default friction assumptions for the given asset class and maker/taker mode.
    pub fn for_asset_class(asset_class: &str, is_maker: bool) -> Self {
        let cls = asset_class.trim().to_ascii_lowercase();
        if cls.contains("fx") || cls.contains("forex") {
            Self {
                spread_bps: if is_maker { 0.4 } else { 1.0 },
                fee_bps_per_side: if is_maker { 0.0 } else { 0.5 },
                slip_bps_per_side: if is_maker { 0.0 } else { 0.5 },
                funding_bps_per_8h: 0.0,
            }
        } else if cls.contains("stock") || cls.contains("equit") || cls.contains("etf") {
            Self {
                spread_bps: if is_maker { 1.0 } else { 2.0 },
                fee_bps_per_side: if is_maker { 0.0 } else { 1.0 },
                slip_bps_per_side: if is_maker { 0.0 } else { 1.5 },
                funding_bps_per_8h: 0.0,
            }
        } else if cls.contains("commod") || cls.contains("metal") || cls.contains("energy") {
            Self {
                spread_bps: if is_maker { 1.5 } else { 3.0 },
                fee_bps_per_side: if is_maker { 0.5 } else { 1.5 },
                slip_bps_per_side: if is_maker { 0.0 } else { 2.0 },
                funding_bps_per_8h: 0.0,
            }
        } else {
            // Crypto perpetual / spot conservative Tier-0 defaults
            Self {
                spread_bps: if is_maker { 0.0 } else { 2.0 },
                fee_bps_per_side: if is_maker { 2.0 } else { 5.0 },
                slip_bps_per_side: if is_maker { 0.0 } else { 2.5 },
                funding_bps_per_8h: 1.0,
            }
        }
    }

    /// Total estimated round-trip execution cost in basis points (excluding time-dependent funding carry).
    pub fn round_trip_bps(&self) -> f64 {
        let spread = self.spread_bps.max(0.0);
        let fees = 2.0 * self.fee_bps_per_side.max(0.0);
        let slip = 2.0 * self.slip_bps_per_side.max(0.0);
        spread + fees + slip
    }
}

/// Triple-barrier specification evaluated causally at each historical signal index.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TripleBarrierSpec {
    /// Trade direction: `1` (or positive) = Long, `-1` (or negative) = Short.
    pub direction: i8,
    /// Stop-loss distance as a multiple of bar-local `ATR(14)`.
    pub stop_mult_atr: f64,
    /// Profit target distance expressed in gross R-multiples relative to stop distance.
    pub target_r: f64,
    /// Vertical barrier maximum holding horizon in bars (`H`).
    pub horizon_bars: usize,
    /// Bar duration in seconds (used for funding carry and annualization).
    pub timeframe_seconds: u32,
    /// Execution friction model applied to entry, exit, and holding carry.
    pub cost: CostModel,
}

impl Default for TripleBarrierSpec {
    fn default() -> Self {
        Self {
            direction: 1,
            stop_mult_atr: 1.5,
            target_r: 2.0,
            horizon_bars: 24,
            timeframe_seconds: 900,
            cost: CostModel::default(),
        }
    }
}

/// Per-signal triple-barrier path evaluation with AFML Ch. 4 event uniqueness.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BarrierTradeEval {
    pub entry_idx: usize,
    pub exit_idx: usize,
    pub outcome: BarrierOutcome,
    pub net_r: f64,
    pub mfe_r: f64,
    pub mae_r: f64,
    pub uniqueness: f64,
}

/// Empirical walk-forward calibration & selective `WAIT` abstention gate report (`[e8]`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EmpiricalEdgeReport {
    pub bars_evaluated: usize,
    pub raw_signals: usize,
    pub effective_n: f64,
    pub p_tp_post: f64,
    pub p_tp_lower_90: f64,
    pub p_sl_post: f64,
    pub p_timeout: f64,
    pub avg_win_r: f64,
    pub avg_loss_r: f64,
    pub avg_timeout_r: f64,
    pub ev_r: f64,
    pub ev_r_lower_90: f64,
    pub profit_factor: Option<f64>,
    pub wfe: Option<f64>,
    pub psr: Option<f64>,
    pub dsr: Option<f64>,
    pub gate_passed: bool,
    pub abstention_reasons: Vec<String>,
}

/// Evaluates a single causal triple-barrier trade for a signal firing on bar close `signal_idx`.
///
/// - Enters at `bars[signal_idx + 1].open` with half-spread + entry slippage.
/// - Scans `k = signal_idx + 1 ..= min(signal_idx + horizon_bars, len - 1)`:
///   checks **SL FIRST** (adverse open fill on gap-through), then **TP SECOND** (exact TP fill,
///   zero phantom gap bonus), else vertical **Timeout** at `bars[end_idx].close`.
/// - Deducts round-trip fees, exit spread/slip on SL/Timeout, and perp 8h funding carry.
pub fn evaluate_single_barrier(
    bars: &[Bar],
    signal_idx: usize,
    atr_at_signal: f64,
    spec: &TripleBarrierSpec,
) -> Option<BarrierTradeEval> {
    let entry_idx = signal_idx.checked_add(1)?;
    let entry_bar = bars.get(entry_idx)?;
    if !entry_bar.open.is_finite() || entry_bar.open <= 0.0 {
        return None;
    }
    if !atr_at_signal.is_finite() || atr_at_signal <= 1e-12 {
        return None;
    }
    let dir = if spec.direction >= 0 { 1.0_f64 } else { -1.0_f64 };
    let is_long = spec.direction >= 0;

    let stop_mult = spec.stop_mult_atr.max(0.1);
    let target_r = spec.target_r.max(0.1);
    let horizon = spec.horizon_bars.max(1);
    let raw_stop_dist = atr_at_signal * stop_mult;
    if !raw_stop_dist.is_finite() || raw_stop_dist <= 1e-12 {
        return None;
    }

    let half_spread = spec.cost.spread_bps.max(0.0) * 0.5 / 10_000.0;
    let slip = spec.cost.slip_bps_per_side.max(0.0) / 10_000.0;
    let fee_rate = spec.cost.fee_bps_per_side.max(0.0) / 10_000.0;
    let funding_rate_per_8h = spec.cost.funding_bps_per_8h.max(0.0) / 10_000.0;

    let entry_fill = if is_long {
        entry_bar.open * (1.0 + half_spread + slip)
    } else {
        entry_bar.open * (1.0 - half_spread - slip)
    };
    if !entry_fill.is_finite() || entry_fill <= 0.0 {
        return None;
    }

    let stop_px = entry_fill - dir * raw_stop_dist;
    let tp_px = entry_fill + dir * (raw_stop_dist * target_r);
    if !stop_px.is_finite() || !tp_px.is_finite() || (is_long && stop_px <= 0.0) || (!is_long && tp_px <= 0.0)
    {
        return None;
    }

    let max_idx = entry_idx
        .saturating_add(horizon.saturating_sub(1))
        .min(bars.len().saturating_sub(1));

    let mut exit_idx = max_idx;
    let mut outcome = BarrierOutcome::Timeout;
    let mut raw_exit_px = bars.get(max_idx)?.close;
    let mut mfe_px = 0.0_f64;
    let mut mae_px = 0.0_f64;

    for k in entry_idx..=max_idx {
        let Some(b) = bars.get(k) else {
            break;
        };
        if is_long {
            mfe_px = mfe_px.max(b.high - entry_fill);
            mae_px = mae_px.min(b.low - entry_fill);
            // Conservative intrabar ordering: SL checked BEFORE TP.
            if b.low <= stop_px {
                // Gap-through fills adversely at bar open if open already breached SL.
                let trigger = stop_px.min(b.open);
                raw_exit_px = trigger * (1.0 - half_spread - slip);
                exit_idx = k;
                outcome = BarrierOutcome::SlHit;
                break;
            }
            if b.high >= tp_px {
                // Exact TP fill — zero phantom gap bonus.
                raw_exit_px = tp_px;
                exit_idx = k;
                outcome = BarrierOutcome::TpHit;
                break;
            }
        } else {
            mfe_px = mfe_px.max(entry_fill - b.low);
            mae_px = mae_px.min(entry_fill - b.high);
            // Conservative intrabar ordering: SL checked BEFORE TP.
            if b.high >= stop_px {
                let trigger = stop_px.max(b.open);
                raw_exit_px = trigger * (1.0 + half_spread + slip);
                exit_idx = k;
                outcome = BarrierOutcome::SlHit;
                break;
            }
            if b.low <= tp_px {
                raw_exit_px = tp_px;
                exit_idx = k;
                outcome = BarrierOutcome::TpHit;
                break;
            }
        }
    }

    if outcome == BarrierOutcome::Timeout {
        raw_exit_px = if is_long {
            raw_exit_px * (1.0 - half_spread - slip)
        } else {
            raw_exit_px * (1.0 + half_spread + slip)
        };
    }

    let gross_pnl = dir * (raw_exit_px - entry_fill);
    let fees = (entry_fill + raw_exit_px) * fee_rate;
    let bars_held = exit_idx.saturating_sub(entry_idx).saturating_add(1) as f64;
    let hours_held = (bars_held * f64::from(spec.timeframe_seconds.max(1))) / 3_600.0;
    let funding_cost = if is_long {
        entry_fill * funding_rate_per_8h * (hours_held / 8.0)
    } else {
        // Conservative: do not credit speculative positive funding rebates to shorts.
        0.0
    };
    let net_pnl = gross_pnl - fees - funding_cost;
    let net_r = net_pnl / raw_stop_dist;
    let mfe_r = mfe_px / raw_stop_dist;
    let mae_r = mae_px / raw_stop_dist;

    if !net_r.is_finite() {
        return None;
    }

    Some(BarrierTradeEval {
        entry_idx,
        exit_idx,
        outcome,
        net_r,
        mfe_r,
        mae_r,
        uniqueness: 1.0,
    })
}

/// Computes AFML Ch. 4 average event uniqueness `u_i = mean_{t in [entry_i, exit_i]} (1 / concurrency_t)`
/// in `O(T + N)` time using a difference array.
pub fn compute_event_uniqueness(evals: &mut [BarrierTradeEval], bar_len: usize) {
    if evals.is_empty() || bar_len == 0 {
        return;
    }
    let mut diff = vec![0_i64; bar_len.saturating_add(1)];
    for ev in evals.iter() {
        let s = ev.entry_idx.min(bar_len.saturating_sub(1));
        let e = ev.exit_idx.min(bar_len.saturating_sub(1)).max(s);
        if let Some(slot) = diff.get_mut(s) {
            *slot = slot.saturating_add(1);
        }
        if let Some(slot) = diff.get_mut(e.saturating_add(1)) {
            *slot = slot.saturating_sub(1);
        }
    }

    let mut prefix_inv = Vec::with_capacity(bar_len.saturating_add(1));
    prefix_inv.push(0.0_f64);
    let mut conc = 0_i64;
    let mut running = 0.0_f64;
    for t in 0..bar_len {
        conc = conc.saturating_add(diff.get(t).copied().unwrap_or(0));
        if conc > 0 {
            running += 1.0 / (conc as f64);
        }
        prefix_inv.push(running);
    }

    for ev in evals.iter_mut() {
        let s = ev.entry_idx.min(bar_len.saturating_sub(1));
        let e = ev.exit_idx.min(bar_len.saturating_sub(1)).max(s);
        let span = e.saturating_sub(s).saturating_add(1) as f64;
        let sum_inv = prefix_inv.get(e.saturating_add(1)).copied().unwrap_or(0.0)
            - prefix_inv.get(s).copied().unwrap_or(0.0);
        ev.uniqueness = (sum_inv / span).clamp(0.0, 1.0);
    }
}

/// Evaluates triple-barrier outcomes over `series` for all causal signal indices `signal_indices`
/// and produces a purged 5-fold expanding walk-forward [`EmpiricalEdgeReport`].
pub fn evaluate_setup_walk_forward(
    series: &BarSeries,
    signal_indices: &[usize],
    spec: &TripleBarrierSpec,
    trials_k: usize,
    is_synthetic: bool,
) -> EmpiricalEdgeReport {
    let bars: Vec<Bar> = series.iter().collect();
    evaluate_setup_walk_forward_bars(&bars, signal_indices, spec, trials_k, is_synthetic)
}

/// Evaluates triple-barrier outcomes over a raw bar slice `bars` for all causal `signal_indices`.
pub fn evaluate_setup_walk_forward_bars(
    bars: &[Bar],
    signal_indices: &[usize],
    spec: &TripleBarrierSpec,
    trials_k: usize,
    is_synthetic: bool,
) -> EmpiricalEdgeReport {
    let bar_len = bars.len();
    let mut report = EmpiricalEdgeReport {
        bars_evaluated: bar_len,
        ..EmpiricalEdgeReport::default()
    };

    if bar_len < 20 || signal_indices.is_empty() {
        report
            .abstention_reasons
            .push("insufficient bars or empty signal set".to_owned());
        if is_synthetic {
            report
                .abstention_reasons
                .push("synthetic bar series blocked from live edge gate".to_owned());
        }
        return report;
    }

    let atr_vals = atr(bars, 14);
    let mut sorted_indices = signal_indices.to_vec();
    sorted_indices.sort_unstable();
    sorted_indices.dedup();

    let mut evals = Vec::with_capacity(sorted_indices.len());
    for sig_idx in sorted_indices {
        if sig_idx.saturating_add(1) >= bar_len {
            continue;
        }
        let Some(a) = atr_vals.get(sig_idx).and_then(|v| *v) else {
            continue;
        };
        if let Some(ev) = evaluate_single_barrier(bars, sig_idx, a, spec) {
            evals.push(ev);
        }
    }

    report.raw_signals = evals.len();
    if evals.is_empty() {
        report
            .abstention_reasons
            .push("no valid triple-barrier evaluations".to_owned());
        if is_synthetic {
            report
                .abstention_reasons
                .push("synthetic bar series blocked from live edge gate".to_owned());
        }
        return report;
    }

    compute_event_uniqueness(&mut evals, bar_len);

    // Weighted summary stats using AFML event uniqueness `u_i`
    let mut n_eff = 0.0_f64;
    let mut w_tp = 0.0_f64;
    let mut w_sl = 0.0_f64;
    let mut w_to = 0.0_f64;
    let mut sum_win_r = 0.0_f64;
    let mut sum_loss_r = 0.0_f64; // positive magnitude
    let mut sum_to_r = 0.0_f64;
    let mut gross_pos_r = 0.0_f64;
    let mut gross_neg_r = 0.0_f64;

    for ev in &evals {
        let u = ev.uniqueness.max(1e-6);
        n_eff += u;
        if ev.net_r > 0.0 {
            gross_pos_r += u * ev.net_r;
        } else if ev.net_r < 0.0 {
            gross_neg_r += u * (-ev.net_r);
        }
        match ev.outcome {
            BarrierOutcome::TpHit => {
                w_tp += u;
                sum_win_r += u * ev.net_r;
            }
            BarrierOutcome::SlHit => {
                w_sl += u;
                sum_loss_r += u * (-ev.net_r).max(0.0);
            }
            BarrierOutcome::Timeout | BarrierOutcome::Open => {
                w_to += u;
                sum_to_r += u * ev.net_r;
            }
        }
    }

    let target_r_fallback = spec.target_r.max(0.1);
    let avg_win_r = if w_tp > 1e-9 {
        sum_win_r / w_tp
    } else {
        target_r_fallback
    };
    let avg_loss_r = if w_sl > 1e-9 {
        sum_loss_r / w_sl
    } else {
        1.0
    };
    let avg_timeout_r = if w_to > 1e-9 { sum_to_r / w_to } else { 0.0 };

    // Effective realized reward:risk ratio drives the zero-edge Gambler's Ruin prior (NEVER 0.50!).
    let r_eff = (avg_win_r.max(1e-6) / avg_loss_r.max(1e-6)).max(0.05);
    let p0 = 1.0 / (1.0 + r_eff);
    let kappa = 10.0_f64;

    let alpha_post = p0 * kappa + w_tp;
    let beta_post = (1.0 - p0) * kappa + w_sl;
    let decided_n = w_tp + w_sl;
    let p_to = if n_eff > 1e-9 {
        (w_to / n_eff).clamp(0.0, 1.0)
    } else {
        0.0
    };

    // Conditional TP probability given resolved barrier (TP or SL), scaled by (1 - p_to) for 3-outcome EV.
    let p_tp_cond_post = alpha_post / (alpha_post + beta_post);
    let beta_lb_10 = beta_quantile_approx(alpha_post, beta_post, 0.10);
    // One-sided 90% Wilson lower bound uses z = 1.28155
    let (wilson_lb_90, _) = wilson_interval(w_tp, decided_n.max(1e-9), 1.281_551_565_544_600_4);
    let p_tp_cond_lb = if decided_n > 1e-9 {
        beta_lb_10.min(wilson_lb_90).clamp(0.0, 1.0)
    } else {
        beta_lb_10.clamp(0.0, 1.0)
    };

    let p_tp_post = ((1.0 - p_to) * p_tp_cond_post).clamp(0.0, 1.0);
    let p_sl_post = ((1.0 - p_to) * (1.0 - p_tp_cond_post)).clamp(0.0, 1.0);
    let p_tp_lower_90 = ((1.0 - p_to) * p_tp_cond_lb).clamp(0.0, 1.0);
    let p_sl_upper_90 = ((1.0 - p_to) * (1.0 - p_tp_cond_lb)).clamp(0.0, 1.0);

    let ev_r = p_tp_post * avg_win_r - p_sl_post * avg_loss_r + p_to * avg_timeout_r;
    let ev_r_lower_90 =
        p_tp_lower_90 * avg_win_r - p_sl_upper_90 * avg_loss_r + p_to * avg_timeout_r;

    let profit_factor = if gross_neg_r > 1e-9 {
        Some(gross_pos_r / gross_neg_r)
    } else if gross_pos_r > 0.0 {
        Some(99.99)
    } else {
        None
    };

    // 5-fold purged & embargoed expanding walk-forward for Pardo WFE = EV_OOS / EV_IS
    let wfe = compute_purged_walk_forward_wfe(&evals, bar_len, spec.horizon_bars);

    // Bailey & López de Prado Probabilistic Sharpe Ratio (PSR) & Deflated Sharpe Ratio (DSR)
    let r_vec: Vec<f64> = evals.iter().map(|e| e.net_r).collect();
    let w_vec: Vec<f64> = evals.iter().map(|e| e.uniqueness.max(1e-6)).collect();
    let (psr, dsr) = compute_psr_dsr(&r_vec, &w_vec, n_eff, trials_k.max(1));

    let mut abstention_reasons = Vec::new();
    if is_synthetic {
        abstention_reasons.push("synthetic bar series blocked".to_owned());
    }
    if n_eff < 20.0 {
        abstention_reasons.push(format!("low effective sample size (n_eff={n_eff:.1} < 20)"));
    }
    if ev_r_lower_90 <= 0.0 {
        abstention_reasons.push(format!(
            "90% lower-bound expectancy <= 0 (EV_LB={ev_r_lower_90:+.3}R)"
        ));
    }
    if ev_r < 0.08 {
        abstention_reasons.push(format!("point expectancy below edge hurdle (EV={ev_r:+.3}R < +0.08R)"));
    }
    if let Some(w) = wfe
        && w < 0.50
    {
        abstention_reasons.push(format!("weak walk-forward efficiency (WFE={:.0}% < 50%)", w * 100.0));
    }

    let gate_passed = (n_eff >= 20.0)
        && (ev_r_lower_90 > 0.0)
        && (ev_r >= 0.08)
        && (wfe.unwrap_or(1.0) >= 0.50)
        && !is_synthetic;

    report.effective_n = n_eff;
    report.p_tp_post = p_tp_post;
    report.p_tp_lower_90 = p_tp_lower_90;
    report.p_sl_post = p_sl_post;
    report.p_timeout = p_to;
    report.avg_win_r = avg_win_r;
    report.avg_loss_r = avg_loss_r;
    report.avg_timeout_r = avg_timeout_r;
    report.ev_r = ev_r;
    report.ev_r_lower_90 = ev_r_lower_90;
    report.profit_factor = profit_factor;
    report.wfe = wfe;
    report.psr = psr;
    report.dsr = dsr;
    report.gate_passed = gate_passed;
    report.abstention_reasons = abstention_reasons;
    report
}

fn compute_purged_walk_forward_wfe(
    evals: &[BarrierTradeEval],
    bar_len: usize,
    horizon_bars: usize,
) -> Option<f64> {
    const FOLDS: usize = 5;
    if evals.len() < 10 || bar_len < 30 {
        return None;
    }
    let embargo = (horizon_bars / 4).max(1);
    let fold_len = (bar_len / FOLDS).max(1);

    let mut is_w = 0.0_f64;
    let mut is_wr = 0.0_f64;
    let mut oos_w = 0.0_f64;
    let mut oos_wr = 0.0_f64;

    for fold in 1..FOLDS {
        let test_start = fold.saturating_mul(fold_len);
        let test_end = if fold + 1 == FOLDS {
            bar_len
        } else {
            (fold + 1).saturating_mul(fold_len)
        };
        let purge_cutoff = test_start.saturating_sub(embargo);

        for ev in evals {
            let u = ev.uniqueness.max(1e-6);
            if ev.exit_idx < purge_cutoff {
                is_w += u;
                is_wr += u * ev.net_r;
            } else if ev.entry_idx >= test_start && ev.entry_idx < test_end {
                oos_w += u;
                oos_wr += u * ev.net_r;
            }
        }
    }

    if is_w < 3.0 || oos_w < 2.0 {
        return None;
    }
    let ev_is = is_wr / is_w;
    let ev_oos = oos_wr / oos_w;
    if ev_is <= 1e-6 {
        return if ev_oos > 0.0 {
            Some(1.0)
        } else {
            Some(0.0)
        };
    }
    let ratio = ev_oos / ev_is;
    if ratio.is_finite() {
        Some(ratio.clamp(-2.0, 3.0))
    } else {
        None
    }
}

/// Computes Bailey & López de Prado Probabilistic Sharpe Ratio (`PSR(0)`) and Deflated Sharpe Ratio (`DSR`).
fn compute_psr_dsr(
    returns: &[f64],
    weights: &[f64],
    n_eff: f64,
    trials_k: usize,
) -> (Option<f64>, Option<f64>) {
    if returns.len() < 4 || n_eff < 3.0 {
        return (None, None);
    }
    let w_sum: f64 = weights.iter().copied().sum();
    if w_sum <= 1e-9 {
        return (None, None);
    }
    let mean = returns
        .iter()
        .zip(weights.iter())
        .map(|(r, w)| r * w)
        .sum::<f64>()
        / w_sum;
    let var = returns
        .iter()
        .zip(weights.iter())
        .map(|(r, w)| {
            let d = r - mean;
            w * d * d
        })
        .sum::<f64>()
        / w_sum;
    if var <= 1e-12 || !var.is_finite() {
        return (None, None);
    }
    let std = var.sqrt();
    let sr = mean / std;

    let mut m3 = 0.0_f64;
    let mut m4 = 0.0_f64;
    for (r, w) in returns.iter().zip(weights.iter()) {
        let z = (r - mean) / std;
        let z2 = z * z;
        m3 += w * z2 * z;
        m4 += w * z2 * z2;
    }
    let skew = (m3 / w_sum).clamp(-5.0, 5.0);
    let kurt = (m4 / w_sum).clamp(1.0, 20.0);

    let denom_sq = (1.0 - skew * sr + 0.25 * (kurt - 1.0) * sr * sr).max(1e-6);
    let sr_std = (denom_sq / (n_eff - 1.0).max(1.0)).sqrt();
    if !sr_std.is_finite() || sr_std <= 1e-12 {
        return (None, None);
    }

    let psr = normal_cdf(sr / sr_std).clamp(0.0, 1.0);

    // Expected maximum Sharpe under K independent null trials (Bailey & López de Prado 2014).
    let k = (trials_k.max(1)) as f64;
    let sr_star = if k <= 1.0 {
        0.0
    } else {
        let euler_gamma = std::f64::consts::EULER_GAMMA;
        let z1 = normal_inv_cdf(1.0 - 1.0 / k);
        let z2 = normal_inv_cdf(1.0 - 1.0 / (k * std::f64::consts::E));
        let sr_cross_sec_std = (1.0 / (n_eff - 1.0).max(1.0)).sqrt();
        sr_cross_sec_std * ((1.0 - euler_gamma) * z1 + euler_gamma * z2).max(0.0)
    };
    let dsr = normal_cdf((sr - sr_star) / sr_std).clamp(0.0, 1.0);
    (Some(psr), Some(dsr))
}

/// Wilson score confidence interval `(lower, upper)` in `[0.0, 1.0]` for `wins` out of `n` trials at normal quantile `z`.
pub fn wilson_interval(wins: f64, n: f64, z: f64) -> (f64, f64) {
    if !n.is_finite() || n <= 1e-12 {
        return (0.0, 1.0);
    }
    let p_hat = (wins / n).clamp(0.0, 1.0);
    let z2 = z.max(0.0) * z.max(0.0);
    let denom = 1.0 + z2 / n;
    let center = (p_hat + z2 / (2.0 * n)) / denom;
    let margin = (z.max(0.0) * ((p_hat * (1.0 - p_hat) + z2 / (4.0 * n)) / n).max(0.0).sqrt()) / denom;
    ((center - margin).clamp(0.0, 1.0), (center + margin).clamp(0.0, 1.0))
}

/// Pure-Rust Beta distribution inverse CDF `F^{-1}(p; alpha, beta)` via bisection over the regularized incomplete beta function.
pub fn beta_quantile_approx(alpha: f64, beta: f64, p: f64) -> f64 {
    let a = if alpha.is_finite() && alpha > 1e-6 {
        alpha
    } else {
        1.0
    };
    let b = if beta.is_finite() && beta > 1e-6 {
        beta
    } else {
        1.0
    };
    let target = p.clamp(0.0, 1.0);
    if target <= 0.0 {
        return 0.0;
    }
    if target >= 1.0 {
        return 1.0;
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..56 {
        let mid = 0.5 * (lo + hi);
        let cdf = betai(a, b, mid);
        if cdf < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// L2-regularized Platt logistic calibration `p = sigmoid(a * score + b)` fit via pure-Rust Newton-Raphson.
/// Returns `(a, b)` defaulting to `(1.0, 0.0)` when fewer than 6 valid samples are supplied.
pub fn fit_platt_l2(scores: &[f64], outcomes: &[f64], l2: f64) -> (f64, f64) {
    let n = scores.len().min(outcomes.len());
    if n < 6 {
        return (1.0, 0.0);
    }
    let lambda = l2.max(1e-4);
    let mut a = 1.0_f64;
    let mut b = 0.0_f64;

    for _ in 0..30 {
        let mut g_a = lambda * (a - 1.0);
        let mut g_b = lambda * b;
        let mut h_aa = lambda;
        let mut h_ab = 0.0_f64;
        let mut h_bb = lambda;

        let mut used = 0_usize;
        for i in 0..n {
            let (Some(&x), Some(&y_raw)) = (scores.get(i), outcomes.get(i)) else {
                continue;
            };
            if !x.is_finite() || !y_raw.is_finite() {
                continue;
            }
            let y = y_raw.clamp(0.0, 1.0);
            let p = sigmoid(a * x + b);
            let diff = p - y;
            let w = (p * (1.0 - p)).max(1e-6);

            g_a += diff * x;
            g_b += diff;
            h_aa += w * x * x;
            h_ab += w * x;
            h_bb += w;
            used = used.saturating_add(1);
        }

        if used < 6 {
            return (1.0, 0.0);
        }

        let det = h_aa * h_bb - h_ab * h_ab;
        if !det.is_finite() || det.abs() <= 1e-12 {
            break;
        }
        let step_a = (h_bb * g_a - h_ab * g_b) / det;
        let step_b = (-h_ab * g_a + h_aa * g_b) / det;
        if !step_a.is_finite() || !step_b.is_finite() {
            break;
        }
        a = (a - step_a.clamp(-2.0, 2.0)).clamp(0.05, 8.0);
        b = (b - step_b.clamp(-2.0, 2.0)).clamp(-5.0, 5.0);
        if step_a.abs() < 1e-6 && step_b.abs() < 1e-6 {
            break;
        }
    }

    if a.is_finite() && b.is_finite() {
        (a, b)
    } else {
        (1.0, 0.0)
    }
}

/// Standard logistic sigmoid helper clamped safely against overflow.
pub fn sigmoid(z: f64) -> f64 {
    let x = z.clamp(-40.0, 40.0);
    1.0 / (1.0 + (-x).exp())
}

/// Standard normal CDF approximation (Abramowitz & Stegun 7.1.26, max error < 1.5e-7).
fn normal_cdf(x: f64) -> f64 {
    let z = x / std::f64::consts::SQRT_2;
    0.5 * (1.0 + erf_approx(z))
}

fn erf_approx(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-ax * ax).exp();
    sign * y
}

/// Peter John Acklam rational approximation for standard normal inverse CDF.
fn normal_inv_cdf(p_in: f64) -> f64 {
    let p = p_in.clamp(1e-9, 1.0 - 1e-9);
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    const P_LOW: f64 = 0.024_25;
    const P_HIGH: f64 = 1.0 - P_LOW;

    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= P_HIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// Lanczos approximation for `ln(Gamma(x))`.
fn ln_gamma(x: f64) -> f64 {
    const COEFFS: [f64; 6] = [
        76.180_091_729_471_46,
        -86.505_320_329_416_77,
        24.014_098_240_830_91,
        -1.231_739_572_450_155,
        0.120_865_097_386_617_9e-2,
        -0.539_523_938_495_3e-5,
    ];
    let mut y = x;
    let mut tmp = x + 5.5;
    tmp -= (x + 0.5) * tmp.ln();
    let mut ser = 1.000_000_000_190_015_f64;
    for c in COEFFS {
        y += 1.0;
        ser += c / y;
    }
    -tmp + (2.506_628_274_631_000_5 * ser / x).ln()
}

/// Regularized incomplete beta function `I_x(a, b)` via Lentz's continued fraction.
fn betai(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let ln_bt = ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln();
    let bt = ln_bt.exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        (bt * betacf(a, b, x) / a).clamp(0.0, 1.0)
    } else {
        (1.0 - bt * betacf(b, a, 1.0 - x) / b).clamp(0.0, 1.0)
    }
}

fn betacf(a: f64, b: f64, x: f64) -> f64 {
    const MAXIT: usize = 200;
    const EPS: f64 = 1e-12;
    const FPMIN: f64 = 1e-30;

    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;
    let mut c = 1.0_f64;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < FPMIN {
        d = FPMIN;
    }
    d = 1.0 / d;
    let mut h = d;

    for m in 1..=MAXIT {
        let mf = m as f64;
        let m2 = 2.0 * mf;
        let aa_even = mf * (b - mf) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa_even * d;
        if d.abs() < FPMIN {
            d = FPMIN;
        }
        c = 1.0 + aa_even / c;
        if c.abs() < FPMIN {
            c = FPMIN;
        }
        d = 1.0 / d;
        h *= d * c;

        let aa_odd = -(a + mf) * (qab + mf) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa_odd * d;
        if d.abs() < FPMIN {
            d = FPMIN;
        }
        c = 1.0 + aa_odd / c;
        if c.abs() < FPMIN {
            c = FPMIN;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < EPS {
            break;
        }
    }
    h
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use galer_types::{InstrumentId, Timeframe};

    #[test]
    fn conservative_barrier_checks_sl_first_and_no_phantom_tp_gap_bonus() {
        let bars = vec![
            Bar::new(0, 100.0, 101.0, 99.0, 100.0, 10.0).unwrap(),
            // Bar 1: entry at open=100.0, ATR=2.0, stop_mult=1.0 -> SL=98.0, TP=104.0 (target_r=2.0)
            // Both SL (low=97.0) and TP (high=106.0) hit inside the same bar -> MUST resolve as SlHit!
            Bar::new(900_000, 100.0, 106.0, 97.0, 105.0, 10.0).unwrap(),
        ];
        let spec = TripleBarrierSpec {
            direction: 1,
            stop_mult_atr: 1.0,
            target_r: 2.0,
            horizon_bars: 5,
            timeframe_seconds: 900,
            cost: CostModel {
                spread_bps: 0.0,
                fee_bps_per_side: 0.0,
                slip_bps_per_side: 0.0,
                funding_bps_per_8h: 0.0,
            },
        };
        let ev = evaluate_single_barrier(&bars, 0, 2.0, &spec).unwrap();
        assert_eq!(ev.outcome, BarrierOutcome::SlHit);
        assert!((ev.net_r - (-1.0)).abs() < 1e-9);

        // Now test a massive gap-up TP bar: open=110.0, low=109.0, high=112.0 -> MUST fill at exact TP=104.0 (2.0R), NOT open=110.0 (5.0R)!
        let gap_bars = vec![
            Bar::new(0, 100.0, 101.0, 99.0, 100.0, 10.0).unwrap(),
            Bar::new(900_000, 100.0, 101.0, 99.5, 100.5, 10.0).unwrap(),
            Bar::new(1_800_000, 110.0, 112.0, 109.0, 111.0, 10.0).unwrap(),
        ];
        let ev_tp = evaluate_single_barrier(&gap_bars, 0, 2.0, &spec).unwrap();
        assert_eq!(ev_tp.outcome, BarrierOutcome::TpHit);
        assert!(
            (ev_tp.net_r - 2.0).abs() < 1e-9,
            "expected exact TP=2.0R with zero phantom gap bonus, got {}",
            ev_tp.net_r
        );
    }

    #[test]
    fn gamblers_ruin_prior_wilson_beta_quantile_and_platt_l2_are_exact() {
        // Wilson 95% CI on 50/100 centered around 0.5
        let (lb, ub) = wilson_interval(50.0, 100.0, 1.959_964);
        assert!(lb > 0.39 && lb < 0.41, "lb={lb}");
        assert!(ub > 0.59 && ub < 0.61, "ub={ub}");

        // Beta quantile symmetry and monotonicity
        let q10 = beta_quantile_approx(5.0, 15.0, 0.10);
        let q50 = beta_quantile_approx(5.0, 15.0, 0.50);
        let q90 = beta_quantile_approx(5.0, 15.0, 0.90);
        assert!(q10 < q50 && q50 < q90);
        assert!((beta_quantile_approx(10.0, 10.0, 0.50) - 0.50).abs() < 1e-6);

        // Zero-signal/random prior shrinks toward p0 = 1 / (1 + target_r) ≈ 0.2857 at 2.5R (NOT 0.50!)
        let mut s = BarSeries::new(InstrumentId::new("BINANCE:BTCUSDT").unwrap(), Timeframe::M15);
        for i in 0..80_i64 {
            let c = 100.0 + ((i as f64) * 0.7).sin() * 0.5;
            s.push(Bar::new(i * 900_000, c, c + 1.0, c - 1.0, c, 100.0).unwrap())
                .unwrap();
        }
        let spec = TripleBarrierSpec {
            direction: 1,
            stop_mult_atr: 1.5,
            target_r: 2.5,
            horizon_bars: 6,
            timeframe_seconds: 900,
            cost: CostModel::default(),
        };
        // Only 2 signals -> posterior heavily dominated by prior p0 = 1 / (1 + 2.5) ≈ 0.286
        let rep = evaluate_setup_walk_forward(&s, &[20, 40], &spec, 1, false);
        assert!(!rep.gate_passed, "n_eff < 20 must fail abstention gate");
        let cond_p = rep.p_tp_post / (1.0 - rep.p_timeout).max(1e-6);
        assert!(
            cond_p < 0.40,
            "Gambler's Ruin prior at 2.5R must shrink well below 0.50, got cond_p={cond_p}"
        );

        // Synthetic series MUST always fail gate_passed
        let mut trend_s =
            BarSeries::new(InstrumentId::new("BINANCE:BTCUSDT").unwrap(), Timeframe::M15);
        let mut px = 100.0;
        for i in 0..260_i64 {
            let o = px;
            let c = px + 1.2;
            trend_s
                .push(Bar::new(i * 900_000, o, c + 0.3, o - 0.1, c, 100.0).unwrap())
                .unwrap();
            px = c;
        }
        let idxs: Vec<usize> = (20..220).step_by(6).collect();
        let rep_live = evaluate_setup_walk_forward(&trend_s, &idxs, &spec, 1, false);
        let rep_syn = evaluate_setup_walk_forward(&trend_s, &idxs, &spec, 1, true);
        assert!(
            rep_live.effective_n >= 20.0 && rep_live.ev_r > 0.5,
            "strong trend should yield high EV_R, got {:?}",
            rep_live
        );
        assert!(rep_live.gate_passed);
        assert!(!rep_syn.gate_passed);
        assert!(rep_syn.abstention_reasons.iter().any(|r| r.contains("synthetic")));

        // L2-regularized Platt scaling learns positive slope on separable data
        let scores = vec![-2.0, -1.5, -1.0, -0.5, 0.5, 1.0, 1.5, 2.0];
        let outcomes = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        let (a, b) = fit_platt_l2(&scores, &outcomes, 0.1);
        assert!(a > 0.5, "expected positive slope a, got {a}");
        assert!(b.abs() < 0.5, "expected near-zero intercept b, got {b}");
    }
}
