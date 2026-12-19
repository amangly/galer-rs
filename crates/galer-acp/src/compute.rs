//! Pure-Rust quantitative compute library mirroring `TauricResearch/TradingAgents/src/compute/`
//! plus GALER trading-desk sizing, regime detection, and scenario engines.
//!
//! Zero `unsafe`, zero `.unwrap()`/`.expect()`/`panic!`, zero direct slice indexing.

use crate::tools::compute_market_structure;
use galer_indicators::{adx, atr, bollinger_values, ema, keltner, macd, rsi};
use galer_types::Bar;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const SPLIT_LIKE_DROP: f64 = -0.45;
const ANNUALIZED_MIN_DAYS: f64 = 90.0;
const VARIANCE_TOLERANCE: f64 = 1e-12;
const WEIGHT_SUM_TOLERANCE: f64 = 1e-9;
const OPT_TOLERANCE: f64 = 1e-13;
const OPT_END_TOLERANCE: f64 = 1e-10;
const OPT_SHARE_TOLERANCE: f64 = 1e-8;
const OPT_ACTIVE_SET_ITERS: usize = 1_000;
const OPT_RISK_PARITY_SWEEPS: usize = 10_000;
const OPT_SEARCH_STEPS: usize = 60;
const TERMINAL_HEAVY_PCT: f64 = 75.0;
const DESK_HEAT_CAP_PCT: f64 = 6.0;
const MAX_EXPR_DEPTH: usize = 64;

fn round_digits(value: f64, digits: i32) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let scale = 10.0_f64.powi(digits);
    let rounded = (value * scale).round() / scale;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn mat_get(m: &[Vec<f64>], r: usize, c: usize) -> f64 {
    m.get(r).and_then(|row| row.get(c)).copied().unwrap_or(0.0)
}

fn mat_set(m: &mut [Vec<f64>], r: usize, c: usize, val: f64) {
    if let Some(slot) = m.get_mut(r).and_then(|row| row.get_mut(c)) {
        *slot = val;
    }
}

fn vec_get(v: &[f64], i: usize) -> f64 {
    v.get(i).copied().unwrap_or(0.0)
}

fn vec_set(v: &mut [f64], i: usize, val: f64) {
    if let Some(slot) = v.get_mut(i) {
        *slot = val;
    }
}

fn mean_slice(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        0.0
    } else {
        xs.iter().sum::<f64>() / (xs.len() as f64)
    }
}

fn sample_variance(xs: &[f64]) -> Option<f64> {
    if xs.len() < 2 {
        return None;
    }
    let first = xs.first().copied()?;
    if xs.iter().all(|&x| (x - first).abs() == 0.0) {
        return Some(0.0);
    }
    let m = mean_slice(xs);
    let sum_sq: f64 = xs.iter().map(|&x| (x - m).powi(2)).sum();
    let var = sum_sq / ((xs.len() - 1) as f64);
    var.is_finite().then_some(var.max(0.0))
}

fn sample_std(xs: &[f64]) -> Option<f64> {
    sample_variance(xs).map(f64::sqrt)
}

fn simple_returns(closes: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(closes.len().saturating_sub(1));
    for pair in closes.windows(2) {
        if let (Some(&prev), Some(&cur)) = (pair.first(), pair.get(1))
            && prev > 0.0
        {
            out.push((cur / prev) - 1.0);
        }
    }
    out
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

fn mat_vec(matrix: &[Vec<f64>], vector: &[f64]) -> Vec<f64> {
    matrix.iter().map(|row| dot(row, vector)).collect()
}

fn quadratic(sigma: &[Vec<f64>], w: &[f64]) -> f64 {
    let sw = mat_vec(sigma, w);
    dot(w, &sw)
}

fn sample_covariance(columns: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let p = columns.len();
    let n = columns.first().map_or(0, Vec::len);
    if p == 0 || n < 2 {
        return vec![vec![0.0; p]; p];
    }
    let centred: Vec<Vec<f64>> = columns
        .iter()
        .map(|col| {
            let m = mean_slice(col);
            col.iter().map(|&x| x - m).collect()
        })
        .collect();
    let denom = (n - 1) as f64;
    let mut sigma = vec![vec![0.0; p]; p];
    for (i, xi) in centred.iter().enumerate() {
        for (j, xj) in centred.iter().enumerate() {
            let cov = dot(xi, xj) / denom;
            mat_set(&mut sigma, i, j, cov);
        }
    }
    sigma
}

fn variance_shares(sigma: &[Vec<f64>], weights: &[f64]) -> Vec<f64> {
    let marginal = mat_vec(sigma, weights);
    let variance = dot(weights, &marginal);
    let apart: f64 = weights
        .iter()
        .enumerate()
        .map(|(i, &w)| w * w * mat_get(sigma, i, i))
        .sum();
    if variance > VARIANCE_TOLERANCE * apart && variance.is_finite() {
        weights
            .iter()
            .zip(marginal.iter())
            .map(|(&w, &m)| (w * m) / variance)
            .collect()
    } else {
        Vec::new()
    }
}

fn pearson_corr(xs: &[f64], ys: &[f64]) -> Option<f64> {
    let n = xs.len().min(ys.len());
    if n < 3 {
        return None;
    }
    let xs_s = xs.get(..n)?;
    let ys_s = ys.get(..n)?;
    let mx = mean_slice(xs_s);
    let my = mean_slice(ys_s);
    let mut cov = 0.0_f64;
    let mut vx = 0.0_f64;
    let mut vy = 0.0_f64;
    for (&x, &y) in xs_s.iter().zip(ys_s.iter()) {
        let dx = x - mx;
        let dy = y - my;
        cov += dx * dy;
        vx += dx * dx;
        vy += dy * dy;
    }
    if vx <= 1e-24 || vy <= 1e-24 {
        return None;
    }
    let denom = (vx * vy).sqrt();
    if denom <= 1e-24 || !denom.is_finite() {
        return None;
    }
    Some((cov / denom).clamp(-1.0, 1.0))
}

// ============================================================================
// 1. Extended Returns & Risk (mirroring TradingAgents/src/compute/risk.ts)
// ============================================================================

/// Deepest peak-to-trough drawdown with timestamps and recovery tracking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedDrawdown {
    /// Positive drawdown depth percentage (e.g. `12.5` for a `-12.5%` drawdown).
    pub depth_pct: f64,
    pub peak_time_ms: i64,
    pub trough_time_ms: i64,
    pub recovered_time_ms: Option<i64>,
    pub peak_bars_ago: usize,
    pub trough_bars_ago: usize,
    pub recovered: bool,
}

/// Upgraded multi-window returns and institutional risk metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedReturnsRisk {
    pub bar_count: usize,
    pub return_count: usize,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub last_close: Option<f64>,
    pub periods_per_year: f64,
    pub risk_free_annual_pct: f64,
    pub total_return_pct: f64,
    pub return_5b_pct: Option<f64>,
    pub return_20b_pct: Option<f64>,
    pub return_60b_pct: Option<f64>,
    pub return_120b_pct: Option<f64>,
    pub annualized_return_pct: Option<f64>,
    pub volatility_pct: Option<f64>,
    pub volatility_20b_pct: Option<f64>,
    pub max_drawdown: Option<ExtendedDrawdown>,
    pub var_95_bar_pct: Option<f64>,
    pub cvar_95_bar_pct: Option<f64>,
    pub sharpe: Option<f64>,
    pub sortino: Option<f64>,
    pub calmar: Option<f64>,
    pub best_bar_pct: Option<f64>,
    pub worst_bar_pct: Option<f64>,
    pub split_like_warning: bool,
    pub notes: Vec<String>,
}

/// Total seconds in a 24/7 crypto year (365 calendar days).
pub const CRYPTO_SECONDS_PER_YEAR: f64 = 365.0 * 86_400.0;
/// Standard US equity trading days per year.
pub const EQUITY_TRADING_DAYS_PER_YEAR: f64 = 252.0;
/// Regular US equity cash session seconds per trading day (6.5 hours: 09:30–16:00).
pub const EQUITY_SESSION_SECONDS_PER_DAY: f64 = 6.5 * 3_600.0;

/// Computes exact annualization periods-per-year (`PPY`) for a candle interval (`timeframe_seconds`).
///
/// - 24/7 crypto assets (`is_crypto == true`): `365 * 86_400 / timeframe_seconds`
///   (e.g. `1d -> 365`, `1h -> 8_760`, `15m -> 35_040`, `5m -> 105_120`, `1m -> 525_600`).
/// - Equities / regular-session assets (`is_crypto == false`):
///   - Intraday (`< 1d`): `252 * 23_400 / timeframe_seconds`
///     (e.g. `1h -> 1_638`, `15m -> 6_552`, `5m -> 19_656`, `1m -> 98_280`).
///   - Daily (`1d`): `252`.
///   - Multi-day (`2d..6d`): `252 * (86_400 / timeframe_seconds)`.
///   - Weekly+ (`>= 7d`): `365 * 86_400 / timeframe_seconds` (e.g. `1w -> ~52.14`).
pub fn periods_per_year_for_timeframe(timeframe_seconds: u32, is_crypto: bool) -> f64 {
    let tf_s = f64::from(timeframe_seconds.max(1));
    if is_crypto {
        (CRYPTO_SECONDS_PER_YEAR / tf_s).clamp(1.0, CRYPTO_SECONDS_PER_YEAR)
    } else if timeframe_seconds < 86_400 {
        ((EQUITY_TRADING_DAYS_PER_YEAR * EQUITY_SESSION_SECONDS_PER_DAY) / tf_s)
            .clamp(EQUITY_TRADING_DAYS_PER_YEAR, CRYPTO_SECONDS_PER_YEAR)
    } else if timeframe_seconds < 604_800 {
        (EQUITY_TRADING_DAYS_PER_YEAR * (86_400.0 / tf_s))
            .clamp(1.0, EQUITY_TRADING_DAYS_PER_YEAR)
    } else {
        (CRYPTO_SECONDS_PER_YEAR / tf_s).clamp(1.0, EQUITY_TRADING_DAYS_PER_YEAR)
    }
}

/// Infers the median positive candle spacing in seconds directly from bar timestamps.
pub fn infer_bar_interval_seconds(bars: &[Bar]) -> Option<u32> {
    let mut deltas: Vec<i64> = Vec::new();
    let mut prev_ms: Option<i64> = None;
    for b in bars {
        if !b.close.is_finite() || b.close <= 0.0 {
            continue;
        }
        if let Some(prev) = prev_ms {
            let diff_ms = b.time_ms.saturating_sub(prev);
            if diff_ms >= 1_000 {
                deltas.push(diff_ms / 1_000);
            }
        }
        prev_ms = Some(b.time_ms);
    }
    if deltas.is_empty() {
        return None;
    }
    deltas.sort_unstable();
    let mid = deltas.len() / 2;
    let median_s = deltas.get(mid).copied()?;
    u32::try_from(median_s.clamp(1, i64::from(u32::MAX))).ok()
}

/// Timeframe-aware wrapper around [`compute_extended_returns_risk`] that automatically scales
/// volatility, Sharpe, and Sortino annualization by `timeframe_seconds` and market schedule.
pub fn compute_extended_returns_risk_for_timeframe(
    bars: &[Bar],
    timeframe_seconds: u32,
    is_crypto: bool,
    risk_free_annual_pct: f64,
) -> ExtendedReturnsRisk {
    let ppy = periods_per_year_for_timeframe(timeframe_seconds, is_crypto);
    compute_extended_returns_risk(bars, ppy, risk_free_annual_pct)
}

/// Computes extended returns & risk metrics directly from live [`Bar`] closes.
///
/// Matches `TradingAgents` conventions:
/// - Simple bar-to-bar returns
/// - Multi-window returns (`5b`, `20b`, `60b`, `120b`)
/// - Geometric annualized return when calendar span >= 90 days (or >= 90 bars if timestamps degenerate)
/// - `risk_free_annual_pct` subtracted per bar in both Sharpe and Sortino
/// - Sortino downside deviation divides squared shortfalls by ALL `n` returns
/// - Calmar = geometric annualized return / deepest drawdown depth
/// - Split-like warning when any single bar drops `<= -45%`
/// - Historical 95% VaR and Expected Shortfall (CVaR) as positive loss %
pub fn compute_extended_returns_risk(
    bars: &[Bar],
    periods_per_year: f64,
    risk_free_annual_pct: f64,
) -> ExtendedReturnsRisk {
    let ppy = if periods_per_year.is_finite() && periods_per_year > 0.0 {
        periods_per_year
    } else {
        infer_bar_interval_seconds(bars)
            .map_or(252.0, |secs| periods_per_year_for_timeframe(secs, false))
    };
    let rf_annual = if risk_free_annual_pct.is_finite() {
        risk_free_annual_pct
    } else {
        0.0
    };
    let mut notes = Vec::new();
    let valid: Vec<(i64, f64)> = bars
        .iter()
        .filter(|b| b.close.is_finite() && b.close > 0.0)
        .map(|b| (b.time_ms, b.close))
        .collect();

    if valid.len() < 2 {
        notes.push(format!(
            "Insufficient valid bars ({}); returns require at least 2 positive closes.",
            valid.len()
        ));
        return ExtendedReturnsRisk {
            bar_count: bars.len(),
            return_count: 0,
            from_ms: valid.first().map(|(t, _)| *t),
            to_ms: valid.last().map(|(t, _)| *t),
            last_close: valid.last().map(|(_, c)| *c),
            periods_per_year: ppy,
            risk_free_annual_pct: rf_annual,
            total_return_pct: 0.0,
            return_5b_pct: None,
            return_20b_pct: None,
            return_60b_pct: None,
            return_120b_pct: None,
            annualized_return_pct: None,
            volatility_pct: None,
            volatility_20b_pct: None,
            max_drawdown: None,
            var_95_bar_pct: None,
            cvar_95_bar_pct: None,
            sharpe: None,
            sortino: None,
            calmar: None,
            best_bar_pct: None,
            worst_bar_pct: None,
            split_like_warning: false,
            notes,
        };
    }

    let closes: Vec<f64> = valid.iter().map(|(_, c)| *c).collect();
    let times: Vec<i64> = valid.iter().map(|(t, _)| *t).collect();
    let rets = simple_returns(&closes);
    let n = rets.len();
    let from_ms = times.first().copied();
    let to_ms = times.last().copied();
    let first_c = closes.first().copied().unwrap_or(1.0);
    let last_c = closes.last().copied().unwrap_or(first_c);
    let total = (last_c / first_c) - 1.0;

    let window_ret = |lookback: usize| -> Option<f64> {
        if closes.len() > lookback {
            closes
                .get(closes.len().saturating_sub(lookback + 1))
                .copied()
                .filter(|&c0| c0 > 0.0)
                .map(|c0| round_digits(((last_c / c0) - 1.0) * 100.0, 2))
        } else {
            None
        }
    };

    let sqrt_ppy = ppy.sqrt();
    let std_all = if n >= 20 { sample_std(&rets) } else { None };
    let vol_ann = std_all.map(|s| s * sqrt_ppy);
    let volatility_pct = vol_ann.map(|v| round_digits(v * 100.0, 2));
    let volatility_20b_pct = if n >= 20 {
        rets.get(n.saturating_sub(20)..)
            .and_then(sample_std)
            .map(|s| round_digits(s * sqrt_ppy * 100.0, 2))
    } else {
        notes.push(format!(
            "Volatility, Sharpe, and Sortino require at least 20 returns; window has {n}."
        ));
        None
    };

    let rf_bar = (rf_annual / 100.0) / ppy;
    let excess_rets: Vec<f64> = rets.iter().map(|&r| r - rf_bar).collect();
    let mean_excess = mean_slice(&excess_rets);

    let sharpe = vol_ann
        .filter(|&v| v > 1e-12)
        .map(|v| round_digits((mean_excess * ppy) / v, 3));

    // Sortino downside deviation: root mean square of negative excess returns over ALL n bars.
    let sortino = if n >= 20 {
        let sum_shortfall_sq: f64 = excess_rets.iter().map(|&e| e.min(0.0).powi(2)).sum();
        let downside_ann = ((sum_shortfall_sq / (n as f64)) * ppy).sqrt();
        if downside_ann > 1e-12 && downside_ann.is_finite() {
            Some(round_digits((mean_excess * ppy) / downside_ann, 3))
        } else {
            None
        }
    } else {
        None
    };

    // Historical 95% VaR & CVaR
    let mut sorted = rets.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let k = ((0.05 * (n as f64)).ceil() as usize).clamp(1, n.max(1));
    let (var_95_bar_pct, cvar_95_bar_pct) = if n >= 40 {
        if n < 100 {
            notes.push(format!(
                "95% VaR/CVaR computed over {n} returns (< 100); tail rests on {k} worst bars."
            ));
        } else if n < 250 {
            notes.push(format!("Expected shortfall rests on {k} worst bars only."));
        }
        let var_v = sorted
            .get(k.saturating_sub(1))
            .copied()
            .map(|r| round_digits((-r).max(0.0) * 100.0, 2));
        let tail = sorted.get(..k).unwrap_or(&[]);
        let cvar_v = if tail.is_empty() {
            None
        } else {
            Some(round_digits((-mean_slice(tail)).max(0.0) * 100.0, 2))
        };
        (var_v, cvar_v)
    } else {
        notes.push(format!(
            "95% VaR and CVaR require at least 40 returns; window has {n}."
        ));
        (None, None)
    };

    // Geometric annualized return (when spanning >= 90 calendar days, or >= 90 bars if timestamps flat)
    let span_days = match (from_ms, to_ms) {
        (Some(f), Some(t)) if t > f => ((t - f) as f64) / 86_400_000.0,
        _ => 0.0,
    };
    let min_bars_for_flat_cagr = (ANNUALIZED_MIN_DAYS * (ppy / 365.0)).max(ANNUALIZED_MIN_DAYS);
    let annualized_frac = if span_days >= ANNUALIZED_MIN_DAYS && (1.0 + total) > 0.0 {
        Some((1.0 + total).powf(365.0 / span_days) - 1.0)
    } else if span_days <= 0.0 && (n as f64) >= min_bars_for_flat_cagr && (1.0 + total) > 0.0 {
        Some((1.0 + total).powf(ppy / (n as f64)) - 1.0)
    } else {
        notes.push(format!(
            "Geometric annualized return and Calmar require >= 90 calendar days (span {span_days:.1}d)."
        ));
        None
    };

    // Deepest drawdown & recovery timestamp
    let mut peak_val = first_c;
    let mut peak_idx = 0_usize;
    let mut best_dd = 0.0_f64;
    let mut best_peak_idx = 0_usize;
    let mut best_trough_idx = 0_usize;
    for (i, &c) in closes.iter().enumerate() {
        if c > peak_val {
            peak_val = c;
            peak_idx = i;
        }
        let dd = if peak_val > 0.0 {
            (c / peak_val) - 1.0
        } else {
            0.0
        };
        if dd < best_dd {
            best_dd = dd;
            best_peak_idx = peak_idx;
            best_trough_idx = i;
        }
    }
    let max_drawdown = if best_dd < 0.0 {
        let peak_price = closes.get(best_peak_idx).copied().unwrap_or(peak_val);
        let recovered_idx = closes
            .get((best_trough_idx + 1)..)
            .and_then(|after| after.iter().position(|&c| c >= peak_price))
            .map(|offset| best_trough_idx + 1 + offset);
        let last_idx = closes.len().saturating_sub(1);
        Some(ExtendedDrawdown {
            depth_pct: round_digits((-best_dd) * 100.0, 2),
            peak_time_ms: times.get(best_peak_idx).copied().unwrap_or(0),
            trough_time_ms: times.get(best_trough_idx).copied().unwrap_or(0),
            recovered_time_ms: recovered_idx.and_then(|idx| times.get(idx).copied()),
            peak_bars_ago: last_idx.saturating_sub(best_peak_idx),
            trough_bars_ago: last_idx.saturating_sub(best_trough_idx),
            recovered: recovered_idx.is_some(),
        })
    } else {
        None
    };

    let calmar = match (annualized_frac, &max_drawdown) {
        (Some(ann), Some(dd)) if dd.depth_pct > 1e-12 => {
            Some(round_digits((ann * 100.0) / dd.depth_pct, 3))
        }
        _ => None,
    };

    let mut split_like_warning = false;
    for (i, &r) in rets.iter().enumerate() {
        if r <= SPLIT_LIKE_DROP {
            split_like_warning = true;
            let ts = times.get(i + 1).copied().unwrap_or(0);
            notes.push(format!(
                "Single-bar move {:.1}% at time_ms={ts} looks like an unadjusted split or data anomaly; verify before relying on figures.",
                r * 100.0
            ));
        }
    }

    ExtendedReturnsRisk {
        bar_count: bars.len(),
        return_count: n,
        from_ms,
        to_ms,
        last_close: Some(last_c),
        periods_per_year: ppy,
        risk_free_annual_pct: rf_annual,
        total_return_pct: round_digits(total * 100.0, 2),
        return_5b_pct: window_ret(5),
        return_20b_pct: window_ret(20),
        return_60b_pct: window_ret(60),
        return_120b_pct: window_ret(120),
        annualized_return_pct: annualized_frac.map(|a| round_digits(a * 100.0, 2)),
        volatility_pct,
        volatility_20b_pct,
        max_drawdown,
        var_95_bar_pct,
        cvar_95_bar_pct,
        sharpe,
        sortino,
        calmar,
        best_bar_pct: sorted.last().copied().map(|r| round_digits(r * 100.0, 2)),
        worst_bar_pct: sorted.first().copied().map(|r| round_digits(r * 100.0, 2)),
        split_like_warning,
        notes,
    }
}

// ============================================================================
// 2. Beta, Jensen's Alpha, Tracking Error & Information Ratio
// ============================================================================

/// Relative regression & active-risk metrics of an asset against a benchmark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BetaAlphaReport {
    pub observations: usize,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub beta: Option<f64>,
    pub beta_se: Option<f64>,
    pub correlation: Option<f64>,
    pub r_squared: Option<f64>,
    pub alpha_annual_pct: Option<f64>,
    pub tracking_error_pct: Option<f64>,
    pub information_ratio: Option<f64>,
    pub excess_return_pct: Option<f64>,
    pub notes: Vec<String>,
}

/// Computes timestamp-aligned beta, standard error, correlation, R^2, annualized Jensen's Alpha,
/// tracking error, information ratio, and cumulative excess return.
pub fn compute_beta_alpha(
    asset_bars: &[Bar],
    bench_bars: &[Bar],
    periods_per_year: f64,
    risk_free_annual_pct: f64,
) -> BetaAlphaReport {
    let ppy = if periods_per_year.is_finite() && periods_per_year > 0.0 {
        periods_per_year
    } else {
        infer_bar_interval_seconds(asset_bars)
            .map_or(252.0, |secs| periods_per_year_for_timeframe(secs, false))
    };
    let rf_annual = if risk_free_annual_pct.is_finite() {
        risk_free_annual_pct
    } else {
        0.0
    };
    let mut notes = Vec::new();

    let mut asset_map = BTreeMap::new();
    for b in asset_bars {
        if b.close.is_finite() && b.close > 0.0 {
            asset_map.insert(b.time_ms, b.close);
        }
    }
    let mut bench_map = BTreeMap::new();
    for b in bench_bars {
        if b.close.is_finite() && b.close > 0.0 {
            bench_map.insert(b.time_ms, b.close);
        }
    }

    let mut shared_times = Vec::new();
    let mut a_closes = Vec::new();
    let mut b_closes = Vec::new();
    for (&ts, &ac) in &asset_map {
        if let Some(&bc) = bench_map.get(&ts) {
            shared_times.push(ts);
            a_closes.push(ac);
            b_closes.push(bc);
        }
    }

    let ra = simple_returns(&a_closes);
    let rb = simple_returns(&b_closes);
    let n = ra.len();
    let from_ms = shared_times.first().copied();
    let to_ms = shared_times.last().copied();

    if n < 3 {
        notes.push(format!(
            "Asset and benchmark share only {n} aligned returns; regression needs at least 3."
        ));
        return BetaAlphaReport {
            observations: n,
            from_ms,
            to_ms,
            beta: None,
            beta_se: None,
            correlation: None,
            r_squared: None,
            alpha_annual_pct: None,
            tracking_error_pct: None,
            information_ratio: None,
            excess_return_pct: None,
            notes,
        };
    }

    if n < 60 {
        notes.push(format!(
            "Aligned return sample ({n}) is below the 60-observation institutional reliability threshold."
        ));
    }

    let ma = mean_slice(&ra);
    let mb = mean_slice(&rb);
    let mut cov = 0.0_f64;
    let mut va = 0.0_f64;
    let mut vb = 0.0_f64;
    for (&x, &y) in ra.iter().zip(rb.iter()) {
        let dx = x - ma;
        let dy = y - mb;
        cov += dx * dy;
        va += dx * dx;
        vb += dy * dy;
    }

    if vb <= 1e-24 {
        notes.push("Benchmark has zero return variance over the aligned window.".to_owned());
        return BetaAlphaReport {
            observations: n,
            from_ms,
            to_ms,
            beta: None,
            beta_se: None,
            correlation: None,
            r_squared: None,
            alpha_annual_pct: None,
            tracking_error_pct: None,
            information_ratio: None,
            excess_return_pct: None,
            notes,
        };
    }

    let beta = cov / vb;
    let resid_ss: f64 = ra
        .iter()
        .zip(rb.iter())
        .map(|(&x, &y)| (x - ma - beta * (y - mb)).powi(2))
        .sum();
    let beta_se = (resid_ss / ((n - 2) as f64) / vb).max(0.0).sqrt();
    let corr = if va <= 1e-24 {
        0.0
    } else {
        (cov / (va * vb).sqrt()).clamp(-1.0, 1.0)
    };
    let r_sq = corr * corr;

    let rf_bar = (rf_annual / 100.0) / ppy;
    let alpha_ann = (ma - rf_bar - beta * (mb - rf_bar)) * ppy;

    let active: Vec<f64> = ra.iter().zip(rb.iter()).map(|(&x, &y)| x - y).collect();
    let te_ann = sample_std(&active).unwrap_or(0.0) * ppy.sqrt();
    let info_ratio = if te_ann > 1e-12 {
        Some(round_digits((mean_slice(&active) * ppy) / te_ann, 3))
    } else {
        None
    };

    let excess_return_pct = match (
        a_closes.first(),
        a_closes.last(),
        b_closes.first(),
        b_closes.last(),
    ) {
        (Some(&a0), Some(&a1), Some(&b0), Some(&b1)) if a0 > 0.0 && b0 > 0.0 => {
            let a_ret = (a1 / a0) - 1.0;
            let b_ret = (b1 / b0) - 1.0;
            Some(round_digits((a_ret - b_ret) * 100.0, 2))
        }
        _ => None,
    };

    if rf_annual.abs() <= 1e-12 {
        notes.push(
            "With risk-free rate = 0%, alpha reflects excess return over beta rather than Jensen's alpha over cash."
                .to_owned(),
        );
    }

    BetaAlphaReport {
        observations: n,
        from_ms,
        to_ms,
        beta: Some(round_digits(beta, 4)),
        beta_se: Some(round_digits(beta_se, 4)),
        correlation: Some(round_digits(corr, 4)),
        r_squared: Some(round_digits(r_sq, 4)),
        alpha_annual_pct: Some(round_digits(alpha_ann * 100.0, 2)),
        tracking_error_pct: Some(round_digits(te_ann * 100.0, 2)),
        information_ratio: info_ratio,
        excess_return_pct,
        notes,
    }
}

// ============================================================================
// 3. Pairwise Pearson Correlation Matrix
// ============================================================================

/// Pairwise Pearson correlation matrix across 2..=10 series.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorrelationMatrixReport {
    pub of_returns: bool,
    pub observations: usize,
    pub labels: Vec<String>,
    pub matrix: Vec<Vec<Option<f64>>>,
    pub notes: Vec<String>,
}

/// Computes a pairwise Pearson correlation matrix across 2..=10 series of simple returns or levels.
/// Clamps values to `[-1.0, 1.0]` and returns `None` for any pair containing a zero-variance series.
pub fn compute_correlation_matrix(
    series: &[(String, Vec<f64>)],
    of_returns: bool,
) -> CorrelationMatrixReport {
    let mut notes = Vec::new();
    let capped = if series.len() > 10 {
        notes.push(format!(
            "Received {} series; truncated to the first 10.",
            series.len()
        ));
        series.get(..10).unwrap_or(series)
    } else {
        series
    };

    let labels: Vec<String> = capped.iter().map(|(lbl, _)| lbl.clone()).collect();
    let m = capped.len();
    if m < 2 {
        notes.push("Correlation matrix requires at least 2 series.".to_owned());
        return CorrelationMatrixReport {
            of_returns,
            observations: 0,
            labels,
            matrix: vec![vec![None; m]; m],
            notes,
        };
    }

    let min_len = capped.iter().map(|(_, v)| v.len()).min().unwrap_or(0);
    let max_len = capped.iter().map(|(_, v)| v.len()).max().unwrap_or(0);
    if min_len != max_len {
        notes.push(format!(
            "Series lengths differ ({min_len}..{max_len}); aligned on trailing {min_len} values."
        ));
    }

    let aligned: Vec<Vec<f64>> = capped
        .iter()
        .map(|(_, v)| {
            let start = v.len().saturating_sub(min_len);
            v.get(start..).unwrap_or(&[]).to_vec()
        })
        .collect();

    if aligned
        .iter()
        .any(|col| col.iter().any(|x| !x.is_finite()))
    {
        notes.push("Non-finite values found in series.".to_owned());
        return CorrelationMatrixReport {
            of_returns,
            observations: 0,
            labels,
            matrix: vec![vec![None; m]; m],
            notes,
        };
    }

    if of_returns && aligned.iter().any(|col| col.iter().any(|&x| x <= 0.0)) {
        notes.push("Non-positive values found; simple returns are undefined.".to_owned());
        return CorrelationMatrixReport {
            of_returns,
            observations: 0,
            labels,
            matrix: vec![vec![None; m]; m],
            notes,
        };
    }

    let prepared: Vec<Vec<f64>> = if of_returns {
        aligned.iter().map(|col| simple_returns(col)).collect()
    } else {
        aligned
    };
    let observations = prepared.first().map_or(0, Vec::len);
    if observations < 3 {
        notes.push(format!(
            "Need at least 3 aligned observations; found {observations}."
        ));
        return CorrelationMatrixReport {
            of_returns,
            observations,
            labels,
            matrix: vec![vec![None; m]; m],
            notes,
        };
    }

    let mut matrix = Vec::with_capacity(m);
    for row_col in &prepared {
        let mut row = Vec::with_capacity(m);
        for col_col in &prepared {
            row.push(pearson_corr(row_col, col_col));
        }
        matrix.push(row);
    }

    CorrelationMatrixReport {
        of_returns,
        observations,
        labels,
        matrix,
        notes,
    }
}

// ============================================================================
// 4. Indicators History, Slopes & Dated Crossings
// ============================================================================

/// Summary facts and OLS slope per bar for one indicator over the lookback window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndicatorLineFacts {
    pub name: String,
    pub count: usize,
    pub start_time_ms: Option<i64>,
    pub start_value: Option<f64>,
    pub latest_time_ms: Option<i64>,
    pub latest_value: Option<f64>,
    pub change: Option<f64>,
    pub min_value: Option<f64>,
    pub max_value: Option<f64>,
    pub slope_per_bar: Option<f64>,
    /// `"rising"` | `"falling"` | `"flat"`
    pub direction: String,
}

/// One dated crossing event between two indicator lines or a line and a level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossingEvent {
    pub time_ms: i64,
    pub bars_ago: usize,
    pub direction: String,
    pub event: String,
}

/// Current side and recent crossing history for a named pair/threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndicatorCrossing {
    pub kind: String,
    /// `"above"` | `"below"` | `"neutral"`
    pub current_side: String,
    pub total_in_window: usize,
    /// Most recent crossings, newest first.
    pub events: Vec<CrossingEvent>,
}

/// Comprehensive indicator snapshot, lookback OLS slopes, and dated crossings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndicatorHistoryReport {
    pub bar_count: usize,
    pub lookback_bars: usize,
    pub roc_12: Option<f64>,
    pub bb_upper: Option<f64>,
    pub bb_middle: Option<f64>,
    pub bb_lower: Option<f64>,
    pub bb_percent_b: Option<f64>,
    pub bb_bandwidth_pct: Option<f64>,
    pub stoch_k: Option<f64>,
    pub stoch_d: Option<f64>,
    pub zscore_75: Option<f64>,
    pub ema_20: Option<f64>,
    pub ema_50: Option<f64>,
    pub rsi_14: Option<f64>,
    pub macd_line: Option<f64>,
    pub macd_signal: Option<f64>,
    pub macd_hist: Option<f64>,
    pub adx_14: Option<f64>,
    pub plus_di_14: Option<f64>,
    pub minus_di_14: Option<f64>,
    pub lines: Vec<IndicatorLineFacts>,
    pub crossings: Vec<IndicatorCrossing>,
}

/// Computes `ROC(12)`, `Bollinger %B` & `bandwidth_pct`, `Lane Slow Stochastic (%K/%D)`,
/// `Z-Score(75)`, OLS slopes (`rising`/`falling`/`flat`) over `lookback_bars`, and dated crossings.
pub fn compute_indicators_history(bars: &[Bar], lookback_bars: usize) -> IndicatorHistoryReport {
    let n = bars.len();
    let lookback = lookback_bars.max(2);
    let from = n.saturating_sub(lookback);
    let times: Vec<i64> = bars.iter().map(|b| b.time_ms).collect();
    let closes_opt: Vec<Option<f64>> = bars
        .iter()
        .map(|b| b.close.is_finite().then_some(b.close))
        .collect();

    let ema20 = ema(bars, 20);
    let ema50 = ema(bars, 50);
    let rsi14 = rsi(bars, 14);
    let (macd_l, macd_s, macd_h) = macd(bars, 12, 26, 9);
    let (adx14, pdi14, mdi14) = adx(bars, 14);
    let (bb_mid, bb_up, bb_lo) = bollinger_values(&closes_opt, 20, 2.0);

    // Bollinger %B & Bandwidth %
    let mut bb_pct_b = Vec::with_capacity(n);
    let mut bb_bw = Vec::with_capacity(n);
    for i in 0..n {
        let c = closes_opt.get(i).and_then(|v| *v);
        let u = bb_up.get(i).and_then(|v| *v);
        let m = bb_mid.get(i).and_then(|v| *v);
        let l = bb_lo.get(i).and_then(|v| *v);
        match (c, u, m, l) {
            (Some(cv), Some(uv), Some(mv), Some(lv)) => {
                let width = uv - lv;
                bb_pct_b.push((width > 1e-12).then_some((cv - lv) / width));
                bb_bw.push((mv.abs() > 1e-12).then_some((width / mv) * 100.0));
            }
            _ => {
                bb_pct_b.push(None);
                bb_bw.push(None);
            }
        }
    }

    // ROC(12)
    let roc12 = roc_series(bars, 12);

    // Lane Slow Stochastic (14, 3)
    let (stoch_k_s, stoch_d_s) = lane_slow_stochastic(bars, 14, 3);

    // Z-Score(75)
    let zscore75 = zscore_series(bars, 75);

    let lines = vec![
        line_facts("EMA20", &times, &ema20, from),
        line_facts("EMA50", &times, &ema50, from),
        line_facts("RSI14", &times, &rsi14, from),
        line_facts("MACD", &times, &macd_l, from),
        line_facts("MACD Signal", &times, &macd_s, from),
        line_facts("MACD Hist", &times, &macd_h, from),
        line_facts("ADX14", &times, &adx14, from),
        line_facts("BB %B", &times, &bb_pct_b, from),
        line_facts("BB Bandwidth %", &times, &bb_bw, from),
        line_facts("ROC12", &times, &roc12, from),
        line_facts("Stoch %K", &times, &stoch_k_s, from),
        line_facts("Stoch %D", &times, &stoch_d_s, from),
        line_facts("Z-Score75", &times, &zscore75, from),
    ];

    let crossings = vec![
        crossings_series("close vs EMA20", &times, &closes_opt, &ema20, from, ("above", "below")),
        crossings_series("EMA20 vs EMA50", &times, &ema20, &ema50, from, ("above", "below")),
        crossings_level("RSI vs 70", &times, &rsi14, 70.0, from, ("into above 70", "back below 70")),
        crossings_level("RSI vs 30", &times, &rsi14, 30.0, from, ("back above 30", "into below 30")),
        crossings_series("MACD vs signal", &times, &macd_l, &macd_s, from, ("above", "below")),
        crossings_level("MACD vs 0", &times, &macd_l, 0.0, from, ("above", "below")),
        crossings_series(
            "close vs BB upper",
            &times,
            &closes_opt,
            &bb_up,
            from,
            ("outside above", "back inside"),
        ),
        crossings_series(
            "close vs BB lower",
            &times,
            &closes_opt,
            &bb_lo,
            from,
            ("back inside", "outside below"),
        ),
        crossings_level("ADX vs 25", &times, &adx14, 25.0, from, ("above", "below")),
    ];

    IndicatorHistoryReport {
        bar_count: n,
        lookback_bars: lookback,
        roc_12: last_some(&roc12),
        bb_upper: last_some(&bb_up),
        bb_middle: last_some(&bb_mid),
        bb_lower: last_some(&bb_lo),
        bb_percent_b: last_some(&bb_pct_b),
        bb_bandwidth_pct: last_some(&bb_bw),
        stoch_k: last_some(&stoch_k_s),
        stoch_d: last_some(&stoch_d_s),
        zscore_75: last_some(&zscore75),
        ema_20: last_some(&ema20),
        ema_50: last_some(&ema50),
        rsi_14: last_some(&rsi14),
        macd_line: last_some(&macd_l),
        macd_signal: last_some(&macd_s),
        macd_hist: last_some(&macd_h),
        adx_14: last_some(&adx14),
        plus_di_14: last_some(&pdi14),
        minus_di_14: last_some(&mdi14),
        lines,
        crossings,
    }
}

fn last_some(values: &[Option<f64>]) -> Option<f64> {
    values
        .iter()
        .rev()
        .find_map(|v| v.filter(|x| x.is_finite()))
}

fn roc_series(bars: &[Bar], period: usize) -> Vec<Option<f64>> {
    let mut out = Vec::with_capacity(bars.len());
    for (i, bar) in bars.iter().enumerate() {
        if i >= period
            && let Some(prev) = bars.get(i - period)
            && prev.close.is_finite()
            && prev.close > 0.0
            && bar.close.is_finite()
        {
            out.push(Some(((bar.close / prev.close) - 1.0) * 100.0));
        } else {
            out.push(None);
        }
    }
    out
}

fn lane_slow_stochastic(
    bars: &[Bar],
    period: usize,
    smooth: usize,
) -> (Vec<Option<f64>>, Vec<Option<f64>>) {
    let n = bars.len();
    if period == 0 || smooth == 0 {
        return (vec![None; n], vec![None; n]);
    }
    let mut raw = Vec::with_capacity(n);
    for i in 0..n {
        if i + 1 < period {
            raw.push(None);
            continue;
        }
        let start = i + 1 - period;
        let val = bars.get(start..=i).and_then(|win| {
            let mut hi = f64::NEG_INFINITY;
            let mut lo = f64::INFINITY;
            for b in win {
                if !b.high.is_finite() || !b.low.is_finite() || !b.close.is_finite() {
                    return None;
                }
                hi = hi.max(b.high);
                lo = lo.min(b.low);
            }
            let close = win.last()?.close;
            let span = hi - lo;
            if span <= 1e-12 {
                None
            } else {
                Some((((close - lo) / span) * 100.0).clamp(0.0, 100.0))
            }
        });
        raw.push(val);
    }
    let k = mean_of_defined(&raw, smooth);
    let d = mean_of_defined(&k, smooth);
    (k, d)
}

fn mean_of_defined(values: &[Option<f64>], period: usize) -> Vec<Option<f64>> {
    let mut out = Vec::with_capacity(values.len());
    for i in 0..values.len() {
        if i + 1 < period {
            out.push(None);
            continue;
        }
        let start = i + 1 - period;
        let avg = values.get(start..=i).and_then(|win| {
            let mut sum = 0.0_f64;
            for item in win {
                let v = (*item)?;
                if !v.is_finite() {
                    return None;
                }
                sum += v;
            }
            Some(sum / (period as f64))
        });
        out.push(avg);
    }
    out
}

fn zscore_series(bars: &[Bar], period: usize) -> Vec<Option<f64>> {
    let mut out = Vec::with_capacity(bars.len());
    if period < 2 {
        return vec![None; bars.len()];
    }
    for i in 0..bars.len() {
        if i + 1 < period {
            out.push(None);
            continue;
        }
        let start = i + 1 - period;
        let z = bars.get(start..=i).and_then(|win| {
            let vals: Vec<f64> = win.iter().map(|b| b.close).collect();
            if vals.iter().any(|v| !v.is_finite()) {
                return None;
            }
            let m = mean_slice(&vals);
            let sd = sample_std(&vals)?;
            let last = *vals.last()?;
            if sd <= 1e-12 {
                None
            } else {
                Some((last - m) / sd)
            }
        });
        out.push(z);
    }
    out
}

fn line_facts(name: &str, times: &[i64], values: &[Option<f64>], from: usize) -> IndicatorLineFacts {
    let mut pts: Vec<(usize, f64)> = Vec::new();
    for i in from..values.len() {
        if let Some(v) = values.get(i).and_then(|x| *x).filter(|x| x.is_finite()) {
            pts.push((i, v));
        }
    }
    let (Some(&(first_i, first_v)), Some(&(last_i, last_v))) = (pts.first(), pts.last()) else {
        return IndicatorLineFacts {
            name: name.to_owned(),
            count: 0,
            start_time_ms: None,
            start_value: None,
            latest_time_ms: None,
            latest_value: None,
            change: None,
            min_value: None,
            max_value: None,
            slope_per_bar: None,
            direction: "flat".to_owned(),
        };
    };

    let mut min_v = first_v;
    let mut max_v = first_v;
    for &(_, v) in &pts {
        min_v = min_v.min(v);
        max_v = max_v.max(v);
    }

    let count = pts.len();
    let mean_i = pts.iter().map(|&(i, _)| i as f64).sum::<f64>() / (count as f64);
    let mean_v = pts.iter().map(|&(_, v)| v).sum::<f64>() / (count as f64);
    let spread: f64 = pts.iter().map(|&(i, _)| ((i as f64) - mean_i).powi(2)).sum();
    let slope = if spread > 0.0 {
        let cov: f64 = pts
            .iter()
            .map(|&(i, v)| ((i as f64) - mean_i) * (v - mean_v))
            .sum();
        Some(cov / spread)
    } else {
        None
    };

    let direction = match slope {
        Some(s) if count >= 2 => {
            let fitted_move = s * ((last_i.saturating_sub(first_i)).max(1) as f64);
            let tol = (max_v - min_v).abs() * 0.02 + mean_v.abs() * 1e-4 + 1e-9;
            if fitted_move > tol {
                "rising"
            } else if fitted_move < -tol {
                "falling"
            } else {
                "flat"
            }
        }
        _ => "flat",
    };

    IndicatorLineFacts {
        name: name.to_owned(),
        count,
        start_time_ms: times.get(first_i).copied(),
        start_value: Some(round_digits(first_v, 4)),
        latest_time_ms: times.get(last_i).copied(),
        latest_value: Some(round_digits(last_v, 4)),
        change: Some(round_digits(last_v - first_v, 4)),
        min_value: Some(round_digits(min_v, 4)),
        max_value: Some(round_digits(max_v, 4)),
        slope_per_bar: slope.map(|s| round_digits(s, 6)),
        direction: direction.to_owned(),
    }
}

fn crossings_series(
    kind: &str,
    times: &[i64],
    a: &[Option<f64>],
    b: &[Option<f64>],
    from: usize,
    labels: (&str, &str),
) -> IndicatorCrossing {
    let n = a.len().min(b.len());
    let last_idx = n.saturating_sub(1);
    let mut side: i8 = 0;
    let mut events = Vec::new();

    for i in 0..n {
        let Some(x) = a.get(i).and_then(|v| *v).filter(|v| v.is_finite()) else {
            continue;
        };
        let Some(y) = b.get(i).and_then(|v| *v).filter(|v| v.is_finite()) else {
            continue;
        };
        if (x - y).abs() <= 1e-12 {
            continue;
        }
        let now: i8 = if x > y { 1 } else { -1 };
        if side != 0 && now != side && i >= from {
            events.push(CrossingEvent {
                time_ms: times.get(i).copied().unwrap_or(0),
                bars_ago: last_idx.saturating_sub(i),
                direction: if now > 0 {
                    "above".to_owned()
                } else {
                    "below".to_owned()
                },
                event: if now > 0 {
                    labels.0.to_owned()
                } else {
                    labels.1.to_owned()
                },
            });
        }
        side = now;
    }

    events.reverse();
    let total_in_window = events.len();
    IndicatorCrossing {
        kind: kind.to_owned(),
        current_side: match side {
            1 => "above".to_owned(),
            -1 => "below".to_owned(),
            _ => "neutral".to_owned(),
        },
        total_in_window,
        events,
    }
}

fn crossings_level(
    kind: &str,
    times: &[i64],
    a: &[Option<f64>],
    level: f64,
    from: usize,
    labels: (&str, &str),
) -> IndicatorCrossing {
    let level_series = vec![Some(level); a.len()];
    crossings_series(kind, times, a, &level_series, from, labels)
}

// ============================================================================
// 5. Portfolio Risk (mirroring TradingAgents/src/compute/portfolio.ts)
// ============================================================================

/// Per-holding weight and variance contribution inside a portfolio risk analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioHoldingRisk {
    pub label: String,
    pub given_weight: f64,
    pub weight: f64,
    pub marginal_variance: f64,
    pub variance_share_pct: Option<f64>,
}

/// Constant-weight daily-rebalanced portfolio risk report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioRiskReport {
    pub holdings: Vec<PortfolioHoldingRisk>,
    pub periods_per_year: f64,
    pub observations: usize,
    pub nav_series: Vec<f64>,
    pub covariance_matrix: Vec<Vec<f64>>,
    pub correlation: CorrelationMatrixReport,
    pub effective_n_by_weight: f64,
    pub effective_n_by_risk: Option<f64>,
    pub risk: ExtendedReturnsRisk,
    pub notes: Vec<String>,
}

/// Computes normalized weights, synthetic NAV from 100, sample covariance matrix,
/// marginal variance, variance share %, effective N by weight & risk, correlation matrix,
/// and combined [`ExtendedReturnsRisk`].
pub fn compute_portfolio_risk(
    holdings: &[(String, f64, Vec<f64>)],
    periods_per_year: f64,
    risk_free_annual_pct: f64,
) -> PortfolioRiskReport {
    let ppy = if periods_per_year.is_finite() && periods_per_year > 0.0 {
        periods_per_year
    } else {
        252.0
    };
    let mut notes = Vec::new();
    let empty_risk = compute_extended_returns_risk(&[], ppy, risk_free_annual_pct);
    let empty_corr = CorrelationMatrixReport {
        of_returns: true,
        observations: 0,
        labels: Vec::new(),
        matrix: Vec::new(),
        notes: Vec::new(),
    };

    if holdings.is_empty() {
        notes.push("Portfolio requires at least one holding.".to_owned());
        return PortfolioRiskReport {
            holdings: Vec::new(),
            periods_per_year: ppy,
            observations: 0,
            nav_series: Vec::new(),
            covariance_matrix: Vec::new(),
            correlation: empty_corr,
            effective_n_by_weight: 0.0,
            effective_n_by_risk: None,
            risk: empty_risk,
            notes,
        };
    }

    if holdings.iter().any(|(_, w, _)| !w.is_finite() || *w < 0.0) {
        notes.push("Negative or non-finite holding weight rejected (long-only measure).".to_owned());
        return PortfolioRiskReport {
            holdings: Vec::new(),
            periods_per_year: ppy,
            observations: 0,
            nav_series: Vec::new(),
            covariance_matrix: Vec::new(),
            correlation: empty_corr,
            effective_n_by_weight: 0.0,
            effective_n_by_risk: None,
            risk: empty_risk,
            notes,
        };
    }

    let total_w: f64 = holdings.iter().map(|(_, w, _)| *w).sum();
    if total_w <= 0.0 || !total_w.is_finite() {
        notes.push("Holding weights sum to zero.".to_owned());
        return PortfolioRiskReport {
            holdings: Vec::new(),
            periods_per_year: ppy,
            observations: 0,
            nav_series: Vec::new(),
            covariance_matrix: Vec::new(),
            correlation: empty_corr,
            effective_n_by_weight: 0.0,
            effective_n_by_risk: None,
            risk: empty_risk,
            notes,
        };
    }
    if (total_w - 1.0).abs() > WEIGHT_SUM_TOLERANCE {
        notes.push(format!(
            "Weights sum to {}; normalized to 1.0.",
            round_digits(total_w, 6)
        ));
    }
    let weights: Vec<f64> = holdings.iter().map(|(_, w, _)| *w / total_w).collect();

    let min_len = holdings.iter().map(|(_, _, c)| c.len()).min().unwrap_or(0);
    let max_len = holdings.iter().map(|(_, _, c)| c.len()).max().unwrap_or(0);
    if min_len != max_len {
        notes.push(format!(
            "Holding lengths differ ({min_len}..{max_len}); aligned on trailing {min_len} bars."
        ));
    }
    if min_len < 3 {
        notes.push(format!(
            "Shared holding history ({min_len} closes) is too short; need at least 3."
        ));
        return PortfolioRiskReport {
            holdings: Vec::new(),
            periods_per_year: ppy,
            observations: 0,
            nav_series: Vec::new(),
            covariance_matrix: Vec::new(),
            correlation: empty_corr,
            effective_n_by_weight: 0.0,
            effective_n_by_risk: None,
            risk: empty_risk,
            notes,
        };
    }

    let aligned: Vec<Vec<f64>> = holdings
        .iter()
        .map(|(_, _, c)| {
            let start = c.len().saturating_sub(min_len);
            c.get(start..).unwrap_or(&[]).to_vec()
        })
        .collect();
    if aligned
        .iter()
        .any(|c| c.iter().any(|&v| !v.is_finite() || v <= 0.0))
    {
        notes.push("Non-positive or non-finite close encountered in holdings.".to_owned());
        return PortfolioRiskReport {
            holdings: Vec::new(),
            periods_per_year: ppy,
            observations: 0,
            nav_series: Vec::new(),
            covariance_matrix: Vec::new(),
            correlation: empty_corr,
            effective_n_by_weight: 0.0,
            effective_n_by_risk: None,
            risk: empty_risk,
            notes,
        };
    }

    let columns: Vec<Vec<f64>> = aligned.iter().map(|c| simple_returns(c)).collect();
    let obs = columns.first().map_or(0, Vec::len);
    if obs < 20 {
        notes.push(format!(
            "Shared return count ({obs}) is below 20; covariance estimates are noisy."
        ));
    }

    let mut nav = Vec::with_capacity(obs + 1);
    nav.push(100.0);
    for t in 0..obs {
        let port_r: f64 = weights
            .iter()
            .enumerate()
            .map(|(i, &w)| w * columns.get(i).and_then(|c| c.get(t)).copied().unwrap_or(0.0))
            .sum();
        let prev_nav = nav.last().copied().unwrap_or(100.0);
        nav.push((prev_nav * (1.0 + port_r)).max(1e-9));
    }

    let nav_bars: Vec<Bar> = nav
        .iter()
        .enumerate()
        .map(|(i, &c)| Bar {
            time_ms: (i as i64) * 86_400_000,
            open: c,
            high: c,
            low: c,
            close: c,
            volume: 1.0,
        })
        .collect();
    let risk = compute_extended_returns_risk(&nav_bars, ppy, risk_free_annual_pct);

    let sigma = sample_covariance(&columns);
    let marginal = mat_vec(&sigma, &weights);
    let shares = variance_shares(&sigma, &weights);
    let labels: Vec<String> = holdings.iter().map(|(l, _, _)| l.clone()).collect();

    let devs: Vec<f64> = (0..sigma.len())
        .map(|i| mat_get(&sigma, i, i).max(0.0).sqrt())
        .collect();
    let mut corr_mat = vec![vec![None; sigma.len()]; sigma.len()];
    for i in 0..sigma.len() {
        for j in 0..sigma.len() {
            let scale = vec_get(&devs, i) * vec_get(&devs, j);
            if scale > 1e-24 {
                let c = (mat_get(&sigma, i, j) / scale).clamp(-1.0, 1.0);
                if let Some(slot) = corr_mat.get_mut(i).and_then(|row| row.get_mut(j)) {
                    *slot = Some(round_digits(c, 4));
                }
            }
        }
    }
    let correlation = CorrelationMatrixReport {
        of_returns: true,
        observations: obs,
        labels: labels.clone(),
        matrix: corr_mat,
        notes: Vec::new(),
    };

    let w_sq_sum: f64 = weights.iter().map(|&w| w * w).sum();
    let effective_n_by_weight = if w_sq_sum > 1e-24 {
        round_digits(1.0 / w_sq_sum, 2)
    } else {
        0.0
    };
    let effective_n_by_risk = if !shares.is_empty() {
        let s_sq_sum: f64 = shares.iter().map(|&s| s * s).sum();
        (s_sq_sum > 1e-24).then_some(round_digits(1.0 / s_sq_sum, 2))
    } else {
        None
    };

    let holding_rows: Vec<PortfolioHoldingRisk> = holdings
        .iter()
        .enumerate()
        .map(|(i, (lbl, given, _))| PortfolioHoldingRisk {
            label: lbl.clone(),
            given_weight: *given,
            weight: round_digits(vec_get(&weights, i), 4),
            marginal_variance: vec_get(&marginal, i),
            variance_share_pct: shares.get(i).copied().map(|s| round_digits(s * 100.0, 2)),
        })
        .collect();

    PortfolioRiskReport {
        holdings: holding_rows,
        periods_per_year: ppy,
        observations: obs,
        nav_series: nav,
        covariance_matrix: sigma,
        correlation,
        effective_n_by_weight,
        effective_n_by_risk,
        risk,
        notes,
    }
}

// ============================================================================
// 6. Portfolio Optimization (Ledoit-Wolf 2004, Active-Set MV/Sharpe, Risk Parity)
// ============================================================================

/// Optimal weight and risk contribution for one asset in an optimized portfolio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioOptWeight {
    pub label: String,
    pub weight: f64,
    pub risk_share_pct: Option<f64>,
}

/// Long-only portfolio optimization report (`min_variance`, `max_sharpe`, `risk_parity`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioOptReport {
    pub method: String,
    pub observations: usize,
    pub periods_per_year: f64,
    pub risk_free_annual_pct: f64,
    pub shrinkage: f64,
    pub max_weight: Option<f64>,
    pub weights: Vec<PortfolioOptWeight>,
    pub expected_return_pct: f64,
    pub volatility_pct: f64,
    pub sharpe: Option<f64>,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

/// Closed-form Ledoit-Wolf (2004) shrinkage of sample covariance toward a multiple of the identity.
///
/// Returns `(shrunk_covariance, shrinkage_intensity)`.
pub fn ledoit_wolf_shrinkage(columns: &[Vec<f64>]) -> (Vec<Vec<f64>>, f64) {
    let p = columns.len();
    let n = columns.first().map_or(0, Vec::len);
    if p == 0 || n == 0 {
        return (vec![vec![0.0; p]; p], 0.0);
    }

    let centred: Vec<Vec<f64>> = columns
        .iter()
        .map(|col| {
            let m = mean_slice(col);
            col.iter().map(|&x| x - m).collect()
        })
        .collect();

    let n_f = n as f64;
    let p_f = p as f64;
    let mut s = vec![vec![0.0; p]; p];
    for (i, xi) in centred.iter().enumerate() {
        for (j, xj) in centred.iter().enumerate() {
            mat_set(&mut s, i, j, dot(xi, xj) / n_f);
        }
    }

    let m_trace: f64 = (0..p).map(|i| mat_get(&s, i, i)).sum::<f64>() / p_f;
    let mut d2 = 0.0_f64;
    for i in 0..p {
        for j in 0..p {
            let target = if i == j { m_trace } else { 0.0 };
            d2 += (mat_get(&s, i, j) - target).powi(2);
        }
    }
    d2 /= p_f;

    let mut b2_acc = 0.0_f64;
    for k in 0..n {
        for i in 0..p {
            let xik = mat_get(&centred, i, k);
            for j in 0..p {
                let outer = xik * mat_get(&centred, j, k);
                b2_acc += (outer - mat_get(&s, i, j)).powi(2);
            }
        }
    }
    let b2 = d2.min(b2_acc / (n_f * n_f * p_f));
    let shrinkage = if d2 <= 0.0 {
        0.0
    } else {
        (b2 / d2).clamp(0.0, 1.0)
    };

    let mut sigma = vec![vec![0.0; p]; p];
    for i in 0..p {
        for j in 0..p {
            let val =
                (1.0 - shrinkage) * mat_get(&s, i, j) + if i == j { shrinkage * m_trace } else { 0.0 };
            mat_set(&mut sigma, i, j, val);
        }
    }
    (sigma, shrinkage)
}

/// Exact Euclidean projection of `v` onto the capped simplex `{w : sum w = 1, 0 <= w_i <= cap}`
/// (Wang & Lu 2015).
pub fn project_capped_simplex(v: &[f64], cap: f64) -> Vec<f64> {
    if v.is_empty() {
        return Vec::new();
    }
    let at = |tau: f64| -> Vec<f64> {
        v.iter().map(|&x| (x - tau).clamp(0.0, cap)).collect()
    };
    let total = |tau: f64| -> f64 { at(tau).iter().sum() };

    let mut breaks = Vec::with_capacity(v.len().saturating_mul(2));
    for &x in v {
        breaks.push(x);
        breaks.push(x - cap);
    }
    breaks.sort_by(|a, b| a.total_cmp(b));
    breaks.dedup_by(|a, b| (*a - *b).abs() <= 1e-15);

    for pair in breaks.windows(2) {
        if let (Some(&low), Some(&high)) = (pair.first(), pair.get(1)) {
            let above = total(low);
            let below = total(high);
            if above >= 1.0 - 1e-15 && below <= 1.0 + 1e-15 {
                let tau = if (above - below).abs() <= 1e-18 {
                    low
                } else {
                    low + ((above - 1.0) / (above - below)) * (high - low)
                };
                return at(tau);
            }
        }
    }
    vec![cap; v.len()]
}

fn solve_symmetric(a: &[Vec<f64>], rhs: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let n = a.len();
    if n == 0 {
        return rhs.iter().map(|_| Vec::new()).collect();
    }
    let max_diag = (0..n)
        .map(|i| mat_get(a, i, i))
        .fold(0.0_f64, f64::max)
        .max(1e-30);
    let floor = OPT_TOLERANCE * max_diag;
    let mut l = vec![vec![0.0; n]; n];

    for j in 0..n {
        let mut pivot = mat_get(a, j, j);
        for k in 0..j {
            let ljk = mat_get(&l, j, k);
            pivot -= ljk * ljk;
        }
        let diag = pivot.max(floor).sqrt();
        mat_set(&mut l, j, j, diag);
        for i in (j + 1)..n {
            let mut val = mat_get(a, i, j);
            for k in 0..j {
                val -= mat_get(&l, i, k) * mat_get(&l, j, k);
            }
            mat_set(&mut l, i, j, val / diag);
        }
    }

    rhs.iter()
        .map(|b| {
            let mut y = vec![0.0; n];
            for i in 0..n {
                let mut val = vec_get(b, i);
                for k in 0..i {
                    val -= mat_get(&l, i, k) * vec_get(&y, k);
                }
                vec_set(&mut y, i, val / mat_get(&l, i, i));
            }
            for i in (0..n).rev() {
                let mut val = vec_get(&y, i);
                for k in (i + 1)..n {
                    val -= mat_get(&l, k, i) * vec_get(&y, k);
                }
                vec_set(&mut y, i, val / mat_get(&l, i, i));
            }
            y
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundState {
    Free,
    Low,
    High,
}

/// Primal active-set solver for `min 1/2 w' Sigma w - lambda mu' w` over the capped simplex.
fn mean_variance_active_set(
    sigma: &[Vec<f64>],
    mu: &[f64],
    lambda: f64,
    cap: f64,
    start: Option<&[f64]>,
) -> Vec<f64> {
    let n = sigma.len();
    if n == 0 {
        return Vec::new();
    }
    let mut w = match start {
        Some(s) if s.len() == n => s.to_vec(),
        _ => project_capped_simplex(&vec![1.0 / (n as f64); n], cap),
    };
    let mut held: Vec<BoundState> = w
        .iter()
        .map(|&val| {
            if val <= 0.0 {
                BoundState::Low
            } else if val >= cap {
                BoundState::High
            } else {
                BoundState::Free
            }
        })
        .collect();
    if !held.contains(&BoundState::Free) {
        let mut best_i = 0_usize;
        let mut best_w = f64::NEG_INFINITY;
        for (i, &val) in w.iter().enumerate() {
            if val > best_w {
                best_w = val;
                best_i = i;
            }
        }
        if let Some(slot) = held.get_mut(best_i) {
            *slot = BoundState::Free;
        }
    }
    for (i, &state) in held.iter().enumerate() {
        match state {
            BoundState::Low => vec_set(&mut w, i, 0.0),
            BoundState::High => vec_set(&mut w, i, cap),
            BoundState::Free => {}
        }
    }

    let max_diag = (0..n).map(|i| mat_get(sigma, i, i)).fold(0.0_f64, f64::max);
    let max_mu = mu.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    let scale = max_diag.max(lambda * max_mu).max(1e-30);

    for _ in 0..OPT_ACTIVE_SET_ITERS {
        let free: Vec<usize> = held
            .iter()
            .enumerate()
            .filter_map(|(i, &st)| (st == BoundState::Free).then_some(i))
            .collect();
        if free.is_empty() {
            break;
        }
        let held_sum: f64 = w
            .iter()
            .enumerate()
            .filter(|(i, _)| held.get(*i) != Some(&BoundState::Free))
            .map(|(_, &val)| val)
            .sum();
        let left = 1.0 - held_sum;

        let b: Vec<f64> = free
            .iter()
            .map(|&i| {
                let held_term: f64 = (0..n)
                    .filter(|j| held.get(*j) != Some(&BoundState::Free))
                    .map(|j| mat_get(sigma, i, j) * vec_get(&w, j))
                    .sum();
                lambda * vec_get(mu, i) - held_term
            })
            .collect();

        let sub_a: Vec<Vec<f64>> = free
            .iter()
            .map(|&i| free.iter().map(|&j| mat_get(sigma, i, j)).collect())
            .collect();
        let ones_rhs = vec![1.0; free.len()];
        let solved = solve_symmetric(&sub_a, &[ones_rhs, b]);
        let ones = solved.first().cloned().unwrap_or_default();
        let base = solved.get(1).cloned().unwrap_or_default();
        let ones_sum: f64 = ones.iter().sum();
        if ones_sum.abs() <= 1e-30 {
            break;
        }
        let nu = (left - base.iter().sum::<f64>()) / ones_sum;
        let target: Vec<f64> = base
            .iter()
            .zip(ones.iter())
            .map(|(&bv, &ov)| bv + nu * ov)
            .collect();

        let mut step = 1.0_f64;
        let mut blocking: Option<usize> = None;
        let mut rising = false;
        if free.len() > 1 {
            for (k, &i) in free.iter().enumerate() {
                let wi = vec_get(&w, i);
                let mv = vec_get(&target, k) - wi;
                let room = if mv < 0.0 {
                    wi / -mv
                } else if mv > 0.0 {
                    (cap - wi) / mv
                } else {
                    f64::INFINITY
                };
                if room < step {
                    step = room;
                    blocking = Some(i);
                    rising = mv > 0.0;
                }
            }
        }
        for (k, &i) in free.iter().enumerate() {
            let wi = vec_get(&w, i);
            vec_set(&mut w, i, wi + step * (vec_get(&target, k) - wi));
        }
        if let Some(blk) = blocking {
            if let Some(st) = held.get_mut(blk) {
                *st = if rising {
                    BoundState::High
                } else {
                    BoundState::Low
                };
            }
            vec_set(&mut w, blk, if rising { cap } else { 0.0 });
            continue;
        }

        let sw = mat_vec(sigma, &w);
        let mut worst: Option<usize> = None;
        let mut most = OPT_TOLERANCE * scale;
        for (i, &state) in held.iter().enumerate() {
            let grad = vec_get(&sw, i) - lambda * vec_get(mu, i);
            let pull = match state {
                BoundState::Low => nu - grad,
                BoundState::High => grad - nu,
                BoundState::Free => 0.0,
            };
            if pull > most {
                most = pull;
                worst = Some(i);
            }
        }
        match worst {
            None => return w,
            Some(idx) => {
                if let Some(st) = held.get_mut(idx) {
                    *st = BoundState::Free;
                }
            }
        }
    }
    w
}

#[derive(Debug, Clone)]
struct SolvedPoint {
    lambda: f64,
    weights: Vec<f64>,
    ret: f64,
}

fn same_holding(a: &[f64], b: &[f64], cap: f64) -> bool {
    let state = |v: f64| -> u8 {
        if v <= 0.0 {
            0
        } else if v >= cap {
            2
        } else {
            1
        }
    };
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(&x, &y)| state(x) == state(y))
}

fn max_feasible_return(mu: &[f64], cap: f64) -> f64 {
    let mut sorted = mu.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let mut left = 1.0_f64;
    let mut total = 0.0_f64;
    for v in sorted {
        let take = cap.min(left).max(0.0);
        total += take * v;
        left -= take;
        if left <= 0.0 {
            break;
        }
    }
    total
}

fn rises(a: &SolvedPoint, b: &SolvedPoint) -> bool {
    b.ret - a.ret > OPT_END_TOLERANCE * (a.ret.abs() + b.ret.abs())
}

fn between_points(a: &SolvedPoint, b: &SolvedPoint, t: f64) -> SolvedPoint {
    SolvedPoint {
        lambda: a.lambda + t * (b.lambda - a.lambda),
        weights: a
            .weights
            .iter()
            .zip(b.weights.iter())
            .map(|(&wa, &wb)| wa + t * (wb - wa))
            .collect(),
        ret: a.ret + t * (b.ret - a.ret),
    }
}

fn line_sharpe_peak(
    sigma: &[Vec<f64>],
    a: &SolvedPoint,
    b: &SolvedPoint,
    risk_free: f64,
) -> Option<SolvedPoint> {
    if !rises(a, b) {
        return None;
    }
    let d: Vec<f64> = a
        .weights
        .iter()
        .zip(b.weights.iter())
        .map(|(&wa, &wb)| wb - wa)
        .collect();
    let c0 = a.ret - risk_free;
    let c1 = b.ret - a.ret;
    let q0 = quadratic(sigma, &a.weights);
    let q1 = dot(&a.weights, &mat_vec(sigma, &d));
    let q2 = quadratic(sigma, &d);
    let denom = c1 * q1 - c0 * q2;
    if denom.abs() <= 1e-30 {
        None
    } else {
        Some(between_points(a, b, (c0 * q1 - c1 * q0) / denom))
    }
}

fn solve_max_sharpe(
    sigma: &[Vec<f64>],
    mu: &[f64],
    risk_free: f64,
    cap: f64,
) -> Option<Vec<f64>> {
    let solve_at = |lambda: f64, near: Option<&SolvedPoint>| -> SolvedPoint {
        let weights = mean_variance_active_set(sigma, mu, lambda, cap, near.map(|p| p.weights.as_slice()));
        let ret = dot(&weights, mu);
        SolvedPoint {
            lambda,
            weights,
            ret,
        }
    };

    let first = solve_at(0.0, None);
    let top = max_feasible_return(mu, cap);
    let max_m = mu.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_m = mu.iter().copied().fold(f64::INFINITY, f64::min);
    let spread = (max_m - min_m).max(0.0);
    let mut last = solve_at(if spread > 0.0 { 1.0 / spread } else { 1.0 }, Some(&first));
    for _ in 0..OPT_SEARCH_STEPS {
        if last.ret >= top - OPT_END_TOLERANCE * spread {
            break;
        }
        last = solve_at(last.lambda * 2.0, Some(&last));
    }

    if last.ret <= risk_free {
        return None;
    }

    let sharpe_of = |pt: &SolvedPoint| -> f64 {
        let var = quadratic(sigma, &pt.weights);
        if var <= 1e-30 {
            f64::NEG_INFINITY
        } else {
            (pt.ret - risk_free) / var.sqrt()
        }
    };

    let ratio = (5.0_f64.sqrt() - 1.0) / 2.0;
    let mut low = 0.0_f64;
    let mut high = last.lambda;
    let mut left = solve_at(high - ratio * (high - low), Some(&first));
    let mut right = solve_at(low + ratio * (high - low), Some(&left));
    let mut candidates = vec![first, last.clone()];

    for _ in 0..OPT_SEARCH_STEPS {
        if high - low <= OPT_TOLERANCE * last.lambda {
            break;
        }
        if right.lambda > left.lambda
            && same_holding(&left.weights, &right.weights, cap)
            && let Some(peak) = line_sharpe_peak(sigma, &left, &right, risk_free)
            && peak.lambda > low
            && peak.lambda < high
        {
            let solved = solve_at(peak.lambda, Some(&left));
            if same_holding(&solved.weights, &left.weights, cap)
                && sharpe_of(&solved) >= sharpe_of(&left).max(sharpe_of(&right))
            {
                candidates.push(solved);
                break;
            }
        }
        if rises(&left, &right) && sharpe_of(&left) < sharpe_of(&right) {
            low = left.lambda;
            left = right;
            right = solve_at(low + ratio * (high - low), Some(&left));
        } else {
            high = right.lambda;
            right = left;
            left = solve_at(high - ratio * (high - low), Some(&right));
        }
    }
    candidates.push(left);
    candidates.push(right);

    candidates
        .into_iter()
        .max_by(|a, b| sharpe_of(a).total_cmp(&sharpe_of(b)))
        .map(|p| p.weights)
}

/// Cyclical coordinate descent risk parity (Griveau-Billion, Richard & Roncalli 2013).
fn solve_risk_parity(sigma: &[Vec<f64>]) -> Option<Vec<f64>> {
    let n = sigma.len();
    if n == 0 {
        return None;
    }
    let n_f = n as f64;
    let mut y: Vec<f64> = (0..n)
        .map(|i| {
            let d = mat_get(sigma, i, i);
            if d > 1e-30 { 1.0 / d.sqrt() } else { 1.0 }
        })
        .collect();

    for _ in 0..OPT_RISK_PARITY_SWEEPS {
        let mut moved = 0.0_f64;
        for i in 0..n {
            let own = mat_get(sigma, i, i);
            if own <= 1e-30 {
                return None;
            }
            let c: f64 = (0..n)
                .filter(|&j| j != i)
                .map(|j| mat_get(sigma, i, j) * vec_get(&y, j))
                .sum();
            let disc = (c * c + (4.0 * own) / n_f).max(0.0);
            let next = (-c + disc.sqrt()) / (2.0 * own);
            if !next.is_finite() || next <= 0.0 {
                return None;
            }
            let prev = vec_get(&y, i);
            moved = moved.max((next - prev).abs() / next);
            vec_set(&mut y, i, next);
        }
        if moved <= OPT_TOLERANCE {
            break;
        }
    }

    let total: f64 = y.iter().sum();
    if total <= 1e-30 || !total.is_finite() {
        return None;
    }
    let weights: Vec<f64> = y.into_iter().map(|v| v / total).collect();
    let shares = variance_shares(sigma, &weights);
    let target_share = 1.0 / n_f;
    let equal = !shares.is_empty()
        && shares
            .iter()
            .all(|&s| (s - target_share).abs() <= OPT_SHARE_TOLERANCE);
    equal.then_some(weights)
}

/// Optimizes long-only portfolio weights using Ledoit-Wolf (2004) covariance shrinkage and
/// `"min_variance"`, `"max_sharpe"`, or `"risk_parity"`.
pub fn optimize_portfolio(
    series: &[(String, Vec<f64>)],
    method: &str,
    max_weight: f64,
    periods_per_year: f64,
    risk_free_annual_pct: f64,
) -> PortfolioOptReport {
    let ppy = if periods_per_year.is_finite() && periods_per_year > 0.0 {
        periods_per_year
    } else {
        252.0
    };
    let rf_annual = if risk_free_annual_pct.is_finite() {
        risk_free_annual_pct
    } else {
        0.0
    };
    let method_norm = match method.trim().to_lowercase().replace('-', "_").as_str() {
        "min_variance" | "min_var" | "minimum_variance" => "min_variance",
        "max_sharpe" | "tangency" => "max_sharpe",
        "risk_parity" | "erc" => "risk_parity",
        _ => "min_variance",
    };

    let err_report = |msg: String, notes: Vec<String>| PortfolioOptReport {
        method: method_norm.to_owned(),
        observations: 0,
        periods_per_year: ppy,
        risk_free_annual_pct: rf_annual,
        shrinkage: 0.0,
        max_weight: None,
        weights: Vec::new(),
        expected_return_pct: 0.0,
        volatility_pct: 0.0,
        sharpe: None,
        notes,
        error: Some(msg),
    };

    let n_assets = series.len();
    if n_assets < 2 {
        return err_report(
            "Portfolio optimization requires at least 2 asset series.".to_owned(),
            Vec::new(),
        );
    }
    let cap = if max_weight.is_finite() && max_weight > 0.0 {
        max_weight.min(1.0)
    } else {
        1.0
    };
    if method_norm != "risk_parity" && cap * (n_assets as f64) < 1.0 - OPT_TOLERANCE {
        return err_report(
            format!(
                "max_weight {cap:.4} across {n_assets} holdings cannot sum to 1.0 (minimum cap is {:.4}).",
                1.0 / (n_assets as f64)
            ),
            Vec::new(),
        );
    }

    let min_len = series.iter().map(|(_, v)| v.len()).min().unwrap_or(0);
    if min_len < 21 {
        return err_report(
            format!(
                "Shared series length ({min_len} closes) yields fewer than 20 returns; covariance optimization requires at least 20."
            ),
            Vec::new(),
        );
    }

    let aligned: Vec<Vec<f64>> = series
        .iter()
        .map(|(_, v)| {
            let start = v.len().saturating_sub(min_len);
            v.get(start..).unwrap_or(&[]).to_vec()
        })
        .collect();
    if aligned
        .iter()
        .any(|col| col.iter().any(|&x| !x.is_finite() || x <= 0.0))
    {
        return err_report(
            "Non-positive or non-finite close encountered in asset series.".to_owned(),
            Vec::new(),
        );
    }

    let columns: Vec<Vec<f64>> = aligned.iter().map(|col| simple_returns(col)).collect();
    let obs = columns.first().map_or(0, Vec::len);
    for (idx, col) in columns.iter().enumerate() {
        let first = col.first().copied().unwrap_or(0.0);
        if col.iter().all(|&r| (r - first).abs() <= 1e-15) {
            let lbl = series
                .get(idx)
                .map_or("asset", |(name, _)| name.as_str());
            return err_report(
                format!("{lbl} has constant returns over the window; risk is undefined."),
                Vec::new(),
            );
        }
    }

    let (sigma, shrinkage) = ledoit_wolf_shrinkage(&columns);
    let mu: Vec<f64> = columns.iter().map(|c| mean_slice(c)).collect();
    let rf_bar = (rf_annual / 100.0) / ppy;
    let mut notes = Vec::new();
    if method_norm == "risk_parity" && cap < 1.0 {
        notes.push(
            "Risk parity weights follow from equal risk contributions alone; max_weight does not apply."
                .to_owned(),
        );
    }
    if method_norm == "max_sharpe" {
        notes.push(
            "Expected returns are sample means over the observed window, which are noisy; treat max_sharpe as window analysis."
                .to_owned(),
        );
    }

    let opt_w = match method_norm {
        "min_variance" => mean_variance_active_set(&sigma, &mu, 0.0, cap, None),
        "risk_parity" => match solve_risk_parity(&sigma) {
            Some(w) => w,
            None => {
                return err_report(
                    "Risk parity did not converge to equal risk shares (near-singular covariance)."
                        .to_owned(),
                    notes,
                );
            }
        },
        _ => match solve_max_sharpe(&sigma, &mu, rf_bar, cap) {
            Some(w) => w,
            None => {
                return err_report(
                    "No long-only weights earn more than the risk-free rate over this window; use min_variance or risk_parity."
                        .to_owned(),
                    notes,
                );
            }
        },
    };

    let ann_ret = dot(&opt_w, &mu) * ppy;
    let ann_vol = (quadratic(&sigma, &opt_w).max(0.0) * ppy).sqrt();
    let sharpe = if ann_vol > 1e-12 {
        Some(round_digits((ann_ret - rf_annual / 100.0) / ann_vol, 3))
    } else {
        None
    };
    let shares = variance_shares(&sigma, &opt_w);

    let weights: Vec<PortfolioOptWeight> = series
        .iter()
        .enumerate()
        .map(|(i, (lbl, _))| PortfolioOptWeight {
            label: lbl.clone(),
            weight: round_digits(vec_get(&opt_w, i), 6),
            risk_share_pct: shares.get(i).copied().map(|s| round_digits(s * 100.0, 2)),
        })
        .collect();

    PortfolioOptReport {
        method: method_norm.to_owned(),
        observations: obs,
        periods_per_year: ppy,
        risk_free_annual_pct: rf_annual,
        shrinkage: round_digits(shrinkage, 4),
        max_weight: if method_norm == "risk_parity" {
            None
        } else {
            Some(cap)
        },
        weights,
        expected_return_pct: round_digits(ann_ret * 100.0, 2),
        volatility_pct: round_digits(ann_vol * 100.0, 2),
        sharpe,
        notes,
        error: None,
    }
}

// ============================================================================
// 7. Discounted Cash Flow (DCF) & WACC Valuation
// ============================================================================

/// One multi-year constant-growth projection stage for DCF free cash flows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcfStage {
    pub years: usize,
    pub growth_pct: f64,
}

/// CAPM & capital structure inputs for computing WACC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaccInput {
    pub risk_free_pct: f64,
    pub beta: f64,
    pub equity_risk_premium_pct: f64,
    pub cost_of_debt_pct: f64,
    pub tax_rate_pct: f64,
    pub equity_value: f64,
    pub debt_value: f64,
}

/// Computed CAPM cost of equity, after-tax cost of debt, capital weights, and WACC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaccReport {
    pub cost_of_equity_pct: f64,
    pub after_tax_cost_of_debt_pct: f64,
    pub equity_weight: f64,
    pub debt_weight: f64,
    pub wacc_pct: f64,
}

/// Inputs for a multi-stage or explicit-flow Discounted Cash Flow valuation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcfInput {
    #[serde(default)]
    pub flows: Vec<f64>,
    #[serde(default)]
    pub base_fcf: Option<f64>,
    #[serde(default)]
    pub stages: Vec<DcfStage>,
    pub terminal_growth_pct: f64,
    #[serde(default)]
    pub discount_pct: Option<f64>,
    #[serde(default)]
    pub wacc_input: Option<WaccInput>,
    pub net_debt: f64,
    #[serde(default)]
    pub shares: Option<f64>,
    #[serde(default)]
    pub market_cap: Option<f64>,
    #[serde(default)]
    pub mid_year: bool,
}

/// Single projected annual cash flow and its discounted present value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcfFlowRow {
    pub year: usize,
    pub flow: f64,
    pub discount_factor: f64,
    pub present_value: f64,
}

/// 3x3 DCF sensitivity grid (`[r-1, r, r+1]` x `[g-0.5, g, g+0.5]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcfSensitivityGrid {
    pub discount_pcts: Vec<f64>,
    pub growth_pcts: Vec<f64>,
    pub equity_values: Vec<Vec<Option<f64>>>,
    pub per_share_values: Option<Vec<Vec<Option<f64>>>>,
}

/// Full DCF intrinsic valuation output with WACC, terminal share check, and 3x3 sensitivity grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcfReport {
    pub wacc: Option<WaccReport>,
    pub discount_pct: f64,
    pub terminal_growth_pct: f64,
    pub flows: Vec<DcfFlowRow>,
    pub present_value_of_flows: f64,
    pub terminal_value: f64,
    pub present_value_of_terminal: f64,
    pub enterprise_value: f64,
    pub terminal_share_pct: f64,
    pub terminal_heavy_warning: bool,
    pub equity_value: f64,
    pub per_share: Option<f64>,
    pub vs_market_cap_pct: Option<f64>,
    pub sensitivity_grid: DcfSensitivityGrid,
    pub notes: Vec<String>,
}

/// Computes CAPM cost of equity (`rf + beta * erp`), after-tax cost of debt, and WACC.
pub fn compute_wacc(input: &WaccInput) -> Result<WaccReport, String> {
    if !input.equity_value.is_finite()
        || !input.debt_value.is_finite()
        || input.equity_value <= 0.0
        || input.debt_value < 0.0
    {
        return Err("equity_value must be positive and debt_value must be non-negative".to_owned());
    }
    let ke = input.risk_free_pct + input.beta * input.equity_risk_premium_pct;
    let kd_after = input.cost_of_debt_pct * (1.0 - input.tax_rate_pct / 100.0);
    let total = input.equity_value + input.debt_value;
    let eq_w = input.equity_value / total;
    let debt_w = 1.0 - eq_w;
    let wacc = eq_w * ke + debt_w * kd_after;
    if !wacc.is_finite() {
        return Err("WACC calculation produced a non-finite result".to_owned());
    }
    Ok(WaccReport {
        cost_of_equity_pct: round_digits(ke, 2),
        after_tax_cost_of_debt_pct: round_digits(kd_after, 2),
        equity_weight: round_digits(eq_w, 4),
        debt_weight: round_digits(debt_w, 4),
        wacc_pct: round_digits(wacc, 4),
    })
}

/// Computes a multi-stage DCF valuation with CAPM WACC, terminal value warning (>75%),
/// EV/Equity/per-share values, and a 3x3 sensitivity grid (`[r-1, r, r+1]` x `[g-0.5, g, g+0.5]`).
pub fn compute_dcf_valuation(input: &DcfInput) -> Result<DcfReport, String> {
    let wacc = match &input.wacc_input {
        Some(wi) => Some(compute_wacc(wi)?),
        None => None,
    };
    let discount_pct = match (input.discount_pct, &wacc) {
        (Some(r), _) => r,
        (None, Some(w)) => w.wacc_pct,
        (None, None) => {
            return Err("Provide either discount_pct or wacc_input for DCF valuation.".to_owned());
        }
    };
    validate_dcf_rates(discount_pct, input.terminal_growth_pct)?;

    let projected_flows = project_dcf_flows(input)?;
    let core = evaluate_dcf_core(
        &projected_flows,
        discount_pct,
        input.terminal_growth_pct,
        input.net_debt,
        input.mid_year,
    )?;

    let mut notes = Vec::new();
    let terminal_share_pct = if core.enterprise_value.abs() > 1e-12 {
        (core.present_value_of_terminal / core.enterprise_value) * 100.0
    } else {
        0.0
    };
    let terminal_heavy_warning = terminal_share_pct > TERMINAL_HEAVY_PCT;
    if terminal_heavy_warning {
        notes.push(format!(
            "Terminal value is {:.0}% of enterprise value (> 75%): result rests mostly on terminal growth and discount rate assumptions.",
            terminal_share_pct
        ));
    }
    if core.equity_value <= 0.0 {
        notes.push(
            "Enterprise value does not cover net debt: equity value is non-positive.".to_owned(),
        );
    }

    let discount_pcts = vec![
        round_digits(discount_pct - 1.0, 4),
        round_digits(discount_pct, 4),
        round_digits(discount_pct + 1.0, 4),
    ];
    let growth_pcts = vec![
        round_digits(input.terminal_growth_pct - 0.5, 4),
        round_digits(input.terminal_growth_pct, 4),
        round_digits(input.terminal_growth_pct + 0.5, 4),
    ];

    let shares_valid = input.shares.filter(|&s| s.is_finite() && s > 0.0);
    let mut equity_grid = Vec::with_capacity(discount_pcts.len());
    let mut per_share_grid = shares_valid.map(|_| Vec::with_capacity(discount_pcts.len()));

    for &dr in &discount_pcts {
        let mut eq_row = Vec::with_capacity(growth_pcts.len());
        let mut ps_row = Vec::with_capacity(growth_pcts.len());
        for &dg in &growth_pcts {
            if validate_dcf_rates(dr, dg).is_ok()
                && let Ok(cell) =
                    evaluate_dcf_core(&projected_flows, dr, dg, input.net_debt, input.mid_year)
            {
                eq_row.push(Some(round_digits(cell.equity_value, 0)));
                if let Some(sh) = shares_valid {
                    ps_row.push(Some(round_digits(cell.equity_value / sh, 2)));
                }
            } else {
                eq_row.push(None);
                ps_row.push(None);
            }
        }
        equity_grid.push(eq_row);
        if let Some(ref mut psg) = per_share_grid {
            psg.push(ps_row);
        }
    }

    let per_share = shares_valid.map(|sh| round_digits(core.equity_value / sh, 2));
    let vs_market_cap_pct = input
        .market_cap
        .filter(|&m| m.is_finite() && m > 0.0)
        .map(|m| round_digits(((core.equity_value / m) - 1.0) * 100.0, 1));

    Ok(DcfReport {
        wacc,
        discount_pct: round_digits(discount_pct, 4),
        terminal_growth_pct: round_digits(input.terminal_growth_pct, 4),
        flows: core.flows,
        present_value_of_flows: round_digits(core.present_value_of_flows, 0),
        terminal_value: round_digits(core.terminal_value, 0),
        present_value_of_terminal: round_digits(core.present_value_of_terminal, 0),
        enterprise_value: round_digits(core.enterprise_value, 0),
        terminal_share_pct: round_digits(terminal_share_pct, 1),
        terminal_heavy_warning,
        equity_value: round_digits(core.equity_value, 0),
        per_share,
        vs_market_cap_pct,
        sensitivity_grid: DcfSensitivityGrid {
            discount_pcts,
            growth_pcts,
            equity_values: equity_grid,
            per_share_values: per_share_grid,
        },
        notes,
    })
}

fn validate_dcf_rates(discount_pct: f64, terminal_growth_pct: f64) -> Result<(), String> {
    if !discount_pct.is_finite() || !terminal_growth_pct.is_finite() {
        return Err("Discount rate and terminal growth rate must be finite.".to_owned());
    }
    if discount_pct < 1.0 {
        return Err(format!(
            "Discount rate {discount_pct}% is below 1% (rates are expressed in percent, e.g. 9 for 9%)."
        ));
    }
    if terminal_growth_pct >= discount_pct {
        return Err(format!(
            "Terminal growth rate ({terminal_growth_pct}%) must be below discount rate ({discount_pct}%)."
        ));
    }
    Ok(())
}

fn project_dcf_flows(input: &DcfInput) -> Result<Vec<f64>, String> {
    if !input.flows.is_empty() {
        if input.flows.iter().any(|f| !f.is_finite()) {
            return Err("Explicit FCF flows must all be finite.".to_owned());
        }
        return Ok(input.flows.clone());
    }
    let Some(base) = input.base_fcf else {
        return Err("Provide explicit flows or base_fcf with growth stages.".to_owned());
    };
    if !base.is_finite() || base <= 0.0 {
        return Err(
            "base_fcf must be positive to grow across stages; pass explicit flows for negative FCF."
                .to_owned(),
        );
    }
    if input.stages.is_empty() {
        return Err("Provide at least one DCF growth stage.".to_owned());
    }
    let mut out = Vec::new();
    let mut flow = base;
    for stage in &input.stages {
        for _ in 0..stage.years {
            flow *= 1.0 + stage.growth_pct / 100.0;
            if !flow.is_finite() {
                return Err("Projected FCF overflowed.".to_owned());
            }
            out.push(flow);
        }
    }
    if out.is_empty() {
        return Err("DCF growth stages yielded zero projection years.".to_owned());
    }
    Ok(out)
}

struct DcfCore {
    flows: Vec<DcfFlowRow>,
    present_value_of_flows: f64,
    terminal_value: f64,
    present_value_of_terminal: f64,
    enterprise_value: f64,
    equity_value: f64,
}

fn evaluate_dcf_core(
    flows: &[f64],
    discount_pct: f64,
    terminal_growth_pct: f64,
    net_debt: f64,
    mid_year: bool,
) -> Result<DcfCore, String> {
    let r = discount_pct / 100.0;
    let g = terminal_growth_pct / 100.0;
    let mut rows = Vec::with_capacity(flows.len());
    let mut pv_flows = 0.0_f64;

    for (i, &flow) in flows.iter().enumerate() {
        let year = i + 1;
        let exp = (year as f64) - if mid_year { 0.5 } else { 0.0 };
        let factor = (1.0 + r).powf(-exp);
        let pv = flow * factor;
        pv_flows += pv;
        rows.push(DcfFlowRow {
            year,
            flow: round_digits(flow, 0),
            discount_factor: round_digits(factor, 6),
            present_value: round_digits(pv, 0),
        });
    }

    let last = flows
        .last()
        .copied()
        .ok_or_else(|| "Empty FCF projection.".to_owned())?;
    let terminal_value = (last * (1.0 + g)) / (r - g);
    let pv_terminal = terminal_value / (1.0 + r).powf(flows.len() as f64);
    let ev = pv_flows + pv_terminal;
    let equity = ev - net_debt;
    if !ev.is_finite() || !equity.is_finite() {
        return Err("DCF valuation produced a non-finite value.".to_owned());
    }

    Ok(DcfCore {
        flows: rows,
        present_value_of_flows: pv_flows,
        terminal_value,
        present_value_of_terminal: pv_terminal,
        enterprise_value: ev,
        equity_value: equity,
    })
}

// ============================================================================
// 8. Safe Recursive-Descent Expression Evaluator (`eval_calc_expression`)
// ============================================================================

#[derive(Debug, Clone)]
enum ExprToken {
    Number(f64),
    Ident(String),
    Op(char),
}

#[derive(Debug, Clone)]
enum ExprValue {
    Scalar(f64),
    Series(String, Vec<f64>),
}

/// Evaluates an arithmetic and statistical expression safely over named numeric series.
///
/// Supports:
/// - Operators: `+`, `-`, `*`, `/`, `^` (right-associative), unary `+`/`-`, parentheses `(...)`, lists `[a, b]`
/// - Indexing & Python-style slicing: `closes[-1]`, `closes[0]`, `closes[-20:]`, `closes[:5]`, `closes[2:10]`
/// - Functions: `abs`, `sqrt`, `ln`, `log`, `exp`, `round`, `pct_change`, `min`, `max`, `sum`,
///   `mean`, `stdev`, `var`, `median`, `percentile`, `skew`, `kurt`, `count`, `first`, `last`
pub fn eval_calc_expression(
    expr: &str,
    vars: &BTreeMap<String, Vec<f64>>,
) -> Result<f64, String> {
    let tokens = tokenize_expr(expr)?;
    if tokens.is_empty() {
        return Err("Expression is empty.".to_owned());
    }
    let mut parser = ExprParser {
        tokens,
        pos: 0,
        vars,
        depth: 0,
    };
    let val = parser.parse_expression()?;
    if let Some(extra) = parser.tokens.get(parser.pos) {
        return Err(format!("Unexpected trailing token: {extra:?}"));
    }
    let scalar = match val {
        ExprValue::Scalar(x) => x,
        ExprValue::Series(name, v) => {
            if v.len() == 1 {
                v.first().copied().unwrap_or(f64::NAN)
            } else {
                return Err(format!(
                    "Expression evaluated to series '{name}' ({} values); reduce with sum/mean/last or index it.",
                    v.len()
                ));
            }
        }
    };
    ensure_finite(scalar)
}

fn ensure_finite(v: f64) -> Result<f64, String> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err("Result is not a finite number.".to_owned())
    }
}

fn tokenize_expr(input: &str) -> Result<Vec<ExprToken>, String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0_usize;
    let mut out = Vec::new();

    while i < len {
        let b = bytes.get(i).copied().unwrap_or(0);
        if b.is_ascii_whitespace() {
            i = i.saturating_add(1);
            continue;
        }
        if b.is_ascii_digit()
            || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let start = i;
            let mut seen_dot = false;
            while let Some(&c) = bytes.get(i) {
                if c.is_ascii_digit() {
                    i = i.saturating_add(1);
                } else if c == b'.' && !seen_dot {
                    seen_dot = true;
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            }
            if matches!(bytes.get(i), Some(b'e' | b'E')) {
                let exp_pos = i;
                i = i.saturating_add(1);
                if matches!(bytes.get(i), Some(b'+' | b'-')) {
                    i = i.saturating_add(1);
                }
                let digits_start = i;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    i = i.saturating_add(1);
                }
                if i == digits_start {
                    i = exp_pos;
                }
            }
            let slice = input
                .get(start..i)
                .ok_or_else(|| "Invalid number token slice.".to_owned())?;
            let num = slice
                .parse::<f64>()
                .map_err(|_| format!("Invalid number literal '{slice}'."))?;
            out.push(ExprToken::Number(num));
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while bytes
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                i = i.saturating_add(1);
            }
            let ident = input
                .get(start..i)
                .ok_or_else(|| "Invalid identifier slice.".to_owned())?;
            out.push(ExprToken::Ident(ident.to_owned()));
            continue;
        }
        let ch = char::from(b);
        if "+-*/^()[],:".contains(ch) {
            out.push(ExprToken::Op(ch));
            i = i.saturating_add(1);
            continue;
        }
        return Err(format!("Unexpected character '{ch}' in expression."));
    }

    Ok(out)
}

struct ExprParser<'a> {
    tokens: Vec<ExprToken>,
    pos: usize,
    vars: &'a BTreeMap<String, Vec<f64>>,
    depth: usize,
}

impl ExprParser<'_> {
    fn peek_op(&self, target: char) -> bool {
        matches!(self.tokens.get(self.pos), Some(ExprToken::Op(c)) if *c == target)
    }

    fn next_tok(&mut self) -> Result<ExprToken, String> {
        let tok = self
            .tokens
            .get(self.pos)
            .cloned()
            .ok_or_else(|| "Unexpected end of expression.".to_owned())?;
        self.pos = self.pos.saturating_add(1);
        Ok(tok)
    }

    fn expect_op(&mut self, expected: char) -> Result<(), String> {
        match self.next_tok()? {
            ExprToken::Op(c) if c == expected => Ok(()),
            other => Err(format!("Expected '{expected}', found {other:?}.")),
        }
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth = self.depth.saturating_add(1);
        if self.depth > MAX_EXPR_DEPTH {
            Err("Expression nesting exceeds safe depth limit.".to_owned())
        } else {
            Ok(())
        }
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_expression(&mut self) -> Result<ExprValue, String> {
        self.enter()?;
        let mut left = self.parse_term()?;
        while self.peek_op('+') || self.peek_op('-') {
            let op = match self.next_tok()? {
                ExprToken::Op(c) => c,
                _ => return Err("Expected '+' or '-'.".to_owned()),
            };
            let right = self.parse_term()?;
            let lv = as_scalar(&left, &op.to_string())?;
            let rv = as_scalar(&right, &op.to_string())?;
            let res = if op == '+' { lv + rv } else { lv - rv };
            left = ExprValue::Scalar(ensure_finite(res)?);
        }
        self.leave();
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<ExprValue, String> {
        let mut left = self.parse_unary()?;
        while self.peek_op('*') || self.peek_op('/') {
            let op = match self.next_tok()? {
                ExprToken::Op(c) => c,
                _ => return Err("Expected '*' or '/'.".to_owned()),
            };
            let right = self.parse_unary()?;
            let lv = as_scalar(&left, &op.to_string())?;
            let rv = as_scalar(&right, &op.to_string())?;
            let res = if op == '*' {
                lv * rv
            } else {
                if rv == 0.0 {
                    return Err("Division by zero.".to_owned());
                }
                lv / rv
            };
            left = ExprValue::Scalar(ensure_finite(res)?);
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<ExprValue, String> {
        if self.peek_op('-') {
            let _ = self.next_tok()?;
            let val = self.parse_unary()?;
            return Ok(ExprValue::Scalar(ensure_finite(-as_scalar(&val, "-")?)?));
        }
        if self.peek_op('+') {
            let _ = self.next_tok()?;
            let val = self.parse_unary()?;
            return Ok(ExprValue::Scalar(ensure_finite(as_scalar(&val, "+")?)?));
        }
        self.parse_power()
    }

    fn parse_power(&mut self) -> Result<ExprValue, String> {
        let base = self.parse_postfix()?;
        if !self.peek_op('^') {
            return Ok(base);
        }
        let _ = self.next_tok()?;
        let exp = self.parse_unary()?;
        let b = as_scalar(&base, "^")?;
        let e = as_scalar(&exp, "^")?;
        Ok(ExprValue::Scalar(ensure_finite(b.powf(e))?))
    }

    fn parse_postfix(&mut self) -> Result<ExprValue, String> {
        let mut val = self.parse_primary()?;
        while self.peek_op('[') {
            let _ = self.next_tok()?;
            let start = if self.peek_op(':') {
                None
            } else {
                let s_val = self.parse_expression()?;
                Some(as_scalar(&s_val, "[]")?)
            };
            if !self.peek_op(':') {
                self.expect_op(']')?;
                let idx = start.ok_or_else(|| "Missing index inside []".to_owned())?;
                val = ExprValue::Scalar(apply_index(&val, idx)?);
                continue;
            }
            let _ = self.next_tok()?;
            let end = if self.peek_op(']') || self.peek_op(':') {
                None
            } else {
                let e_val = self.parse_expression()?;
                Some(as_scalar(&e_val, "[]")?)
            };
            if self.peek_op(':') {
                return Err(
                    "Slice step is not supported; use [start:end] such as closes[-20:].".to_owned(),
                );
            }
            self.expect_op(']')?;
            val = apply_slice(&val, start, end)?;
        }
        Ok(val)
    }

    fn parse_primary(&mut self) -> Result<ExprValue, String> {
        match self.next_tok()? {
            ExprToken::Number(n) => Ok(ExprValue::Scalar(ensure_finite(n)?)),
            ExprToken::Ident(name) => {
                if self.peek_op('(') {
                    let _ = self.next_tok()?;
                    let mut args = Vec::new();
                    if !self.peek_op(')') {
                        loop {
                            args.push(self.parse_expression()?);
                            if self.peek_op(',') {
                                let _ = self.next_tok()?;
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect_op(')')?;
                    let res = eval_builtin_fn(&name, &args)?;
                    Ok(ExprValue::Scalar(ensure_finite(res)?))
                } else {
                    let Some(series) = self.vars.get(&name) else {
                        let avail: Vec<&str> = self.vars.keys().map(String::as_str).collect();
                        return Err(format!(
                            "Unknown variable '{name}' (available: {}).",
                            avail.join(", ")
                        ));
                    };
                    Ok(ExprValue::Series(name, series.clone()))
                }
            }
            ExprToken::Op('(') => {
                let v = self.parse_expression()?;
                self.expect_op(')')?;
                Ok(v)
            }
            ExprToken::Op('[') => {
                let mut items = Vec::new();
                if !self.peek_op(']') {
                    loop {
                        let item = self.parse_expression()?;
                        let s = as_scalar(&item, "[]")?;
                        items.push(ensure_finite(s)?);
                        if self.peek_op(',') {
                            let _ = self.next_tok()?;
                        } else {
                            break;
                        }
                    }
                }
                self.expect_op(']')?;
                Ok(ExprValue::Series("list".to_owned(), items))
            }
            other => Err(format!("Unexpected token {other:?}.")),
        }
    }
}

fn as_scalar(val: &ExprValue, op: &str) -> Result<f64, String> {
    match val {
        ExprValue::Scalar(x) => Ok(*x),
        ExprValue::Series(name, xs) => {
            if xs.len() == 1 {
                xs.first()
                    .copied()
                    .ok_or_else(|| format!("Series '{name}' is empty."))
            } else {
                Err(format!(
                    "'{name}' is a series of {} values and cannot take '{op}'; use sum, mean, last, or an index.",
                    xs.len()
                ))
            }
        }
    }
}

fn to_integer_bound(x: f64) -> Result<isize, String> {
    if !x.is_finite() || x.fract() != 0.0 {
        return Err(format!("Index/slice bound must be an integer, got {x}."));
    }
    if x < (isize::MIN as f64) || x > (isize::MAX as f64) {
        return Err(format!("Index/slice bound {x} out of range."));
    }
    Ok(x as isize)
}

fn apply_index(val: &ExprValue, idx_f: f64) -> Result<f64, String> {
    let ExprValue::Series(name, xs) = val else {
        return Err("Cannot index a scalar number.".to_owned());
    };
    let idx = to_integer_bound(idx_f)?;
    let n = isize::try_from(xs.len()).map_err(|_| "Series too large to index.".to_owned())?;
    let pos = if idx < 0 { n + idx } else { idx };
    if pos < 0 || pos >= n {
        return Err(format!(
            "Index {idx} is outside '{name}' ({} values).",
            xs.len()
        ));
    }
    let u = usize::try_from(pos).map_err(|_| "Negative index.".to_owned())?;
    let v = xs
        .get(u)
        .copied()
        .ok_or_else(|| format!("Index {idx} out of bounds."))?;
    ensure_finite(v)
}

fn apply_slice(
    val: &ExprValue,
    start_f: Option<f64>,
    end_f: Option<f64>,
) -> Result<ExprValue, String> {
    let ExprValue::Series(name, xs) = val else {
        return Err("Cannot slice a scalar number.".to_owned());
    };
    let start_opt = match start_f {
        Some(v) => Some(to_integer_bound(v)?),
        None => None,
    };
    let end_opt = match end_f {
        Some(v) => Some(to_integer_bound(v)?),
        None => None,
    };
    let n = isize::try_from(xs.len()).map_err(|_| "Series too large to slice.".to_owned())?;
    let clamp = |opt: Option<isize>, default: isize| -> isize {
        match opt {
            None => default,
            Some(v) if v < 0 => n.saturating_add(v).clamp(0, n),
            Some(v) => v.clamp(0, n),
        }
    };
    let s = usize::try_from(clamp(start_opt, 0)).unwrap_or(0);
    let e = usize::try_from(clamp(end_opt, n)).unwrap_or(0);
    let slice = xs.get(s..e).unwrap_or(&[]);
    if slice.is_empty() {
        return Err(format!(
            "Slice on '{name}' ({} values) is empty.",
            xs.len()
        ));
    }
    Ok(ExprValue::Series(format!("{name}[slice]"), slice.to_vec()))
}

fn flatten_args(name: &str, args: &[ExprValue]) -> Result<Vec<f64>, String> {
    let mut out = Vec::new();
    for arg in args {
        match arg {
            ExprValue::Scalar(x) if x.is_finite() => out.push(*x),
            ExprValue::Series(_, xs) => {
                for &x in xs {
                    if x.is_finite() {
                        out.push(x);
                    }
                }
            }
            _ => {}
        }
    }
    if out.is_empty() {
        Err(format!("{name} requires at least one finite value."))
    } else {
        Ok(out)
    }
}

fn expect_scalar_args(
    name: &str,
    args: &[ExprValue],
    min_n: usize,
    max_n: usize,
) -> Result<Vec<f64>, String> {
    if args.len() < min_n || args.len() > max_n {
        return Err(format!(
            "{name} expects {min_n}..={max_n} arguments, got {}.",
            args.len()
        ));
    }
    args.iter().map(|a| as_scalar(a, name)).collect()
}

fn quantile_inc(xs: &[f64], q: f64) -> Result<f64, String> {
    if xs.is_empty() {
        return Err("Cannot compute quantile of empty input.".to_owned());
    }
    let mut sorted = xs.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let at = q * ((sorted.len() - 1) as f64);
    let below = at.floor() as usize;
    let low = sorted.get(below).copied().unwrap_or(0.0);
    let high = sorted
        .get((below + 1).min(sorted.len() - 1))
        .copied()
        .unwrap_or(low);
    Ok(low + (high - low) * (at - (below as f64)))
}

fn standardized_moment_sum(xs: &[f64], power: i32) -> Result<f64, String> {
    let sd = sample_std(xs).ok_or_else(|| "Insufficient values for stdev.".to_owned())?;
    if sd <= 1e-24 {
        return Err("Values have zero variance; shape moment is undefined.".to_owned());
    }
    let m = mean_slice(xs);
    Ok(xs.iter().map(|&x| ((x - m) / sd).powi(power)).sum())
}

fn eval_builtin_fn(name: &str, args: &[ExprValue]) -> Result<f64, String> {
    match name {
        "abs" => Ok(expect_scalar_args("abs", args, 1, 1)?.first().copied().unwrap_or(0.0).abs()),
        "sqrt" => Ok(expect_scalar_args("sqrt", args, 1, 1)?.first().copied().unwrap_or(0.0).sqrt()),
        "ln" => Ok(expect_scalar_args("ln", args, 1, 1)?.first().copied().unwrap_or(0.0).ln()),
        "log" => Ok(expect_scalar_args("log", args, 1, 1)?.first().copied().unwrap_or(0.0).log10()),
        "exp" => Ok(expect_scalar_args("exp", args, 1, 1)?.first().copied().unwrap_or(0.0).exp()),
        "round" => {
            let vals = expect_scalar_args("round", args, 1, 2)?;
            let x = vals.first().copied().unwrap_or(0.0);
            let digits = vals.get(1).copied().unwrap_or(0.0);
            let d_i32 = digits.round().clamp(-12.0, 12.0) as i32;
            Ok(round_digits(x, d_i32))
        }
        "pct_change" => {
            let vals = expect_scalar_args("pct_change", args, 2, 2)?;
            let from = vals.first().copied().unwrap_or(0.0);
            let to = vals.get(1).copied().unwrap_or(0.0);
            if from == 0.0 {
                return Err("pct_change: division by zero (first argument is 0).".to_owned());
            }
            Ok(((to / from) - 1.0) * 100.0)
        }
        "min" => {
            let xs = flatten_args("min", args)?;
            Ok(xs.into_iter().fold(f64::INFINITY, f64::min))
        }
        "max" => {
            let xs = flatten_args("max", args)?;
            Ok(xs.into_iter().fold(f64::NEG_INFINITY, f64::max))
        }
        "sum" => Ok(flatten_args("sum", args)?.into_iter().sum()),
        "mean" => {
            let xs = flatten_args("mean", args)?;
            Ok(mean_slice(&xs))
        }
        "stdev" => {
            let xs = flatten_args("stdev", args)?;
            sample_std(&xs).ok_or_else(|| "stdev requires at least 2 values.".to_owned())
        }
        "var" => {
            let xs = flatten_args("var", args)?;
            sample_variance(&xs).ok_or_else(|| "var requires at least 2 values.".to_owned())
        }
        "median" => {
            let xs = flatten_args("median", args)?;
            quantile_inc(&xs, 0.5)
        }
        "percentile" => {
            if args.len() < 2 {
                return Err("percentile requires values followed by p (0..=100).".to_owned());
            }
            let p_arg = args.last().ok_or_else(|| "Missing percentile p.".to_owned())?;
            let p = as_scalar(p_arg, "percentile")?;
            if !(0.0..=100.0).contains(&p) {
                return Err(format!("percentile p must be in 0..=100, got {p}."));
            }
            let data_args = args.get(..args.len().saturating_sub(1)).unwrap_or(&[]);
            let xs = flatten_args("percentile", data_args)?;
            quantile_inc(&xs, p / 100.0)
        }
        "skew" => {
            let xs = flatten_args("skew", args)?;
            let n = xs.len();
            if n < 3 {
                return Err("skew requires at least 3 values.".to_owned());
            }
            let nf = n as f64;
            let s3 = standardized_moment_sum(&xs, 3)?;
            Ok((nf / ((nf - 1.0) * (nf - 2.0))) * s3)
        }
        "kurt" => {
            let xs = flatten_args("kurt", args)?;
            let n = xs.len();
            if n < 4 {
                return Err("kurt requires at least 4 values.".to_owned());
            }
            let nf = n as f64;
            let s4 = standardized_moment_sum(&xs, 4)?;
            Ok(((nf * (nf + 1.0)) / ((nf - 1.0) * (nf - 2.0) * (nf - 3.0))) * s4
                - (3.0 * (nf - 1.0).powi(2)) / ((nf - 2.0) * (nf - 3.0)))
        }
        "count" => Ok(flatten_args("count", args)?.len() as f64),
        "first" => {
            if args.len() != 1 {
                return Err("first takes exactly 1 series argument.".to_owned());
            }
            let xs = flatten_args("first", args)?;
            xs.first()
                .copied()
                .ok_or_else(|| "first: series is empty.".to_owned())
        }
        "last" => {
            if args.len() != 1 {
                return Err("last takes exactly 1 series argument.".to_owned());
            }
            let xs = flatten_args("last", args)?;
            xs.last()
                .copied()
                .ok_or_else(|| "last: series is empty.".to_owned())
        }
        other => Err(format!("Unknown function '{other}'.")),
    }
}

// ============================================================================
// 9. Desk Compute Tools: Position Sizing, Regime Detection, Scenario Analysis
// ============================================================================

/// Exact institutional position sizing & portfolio heat audit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PositionSizeReport {
    /// `"long"` or `"short"`
    pub direction: String,
    pub entry_price: f64,
    pub stop_price: f64,
    pub target_price: f64,
    pub equity: f64,
    pub risk_pct: f64,
    pub stop_distance: f64,
    pub stop_distance_pct: f64,
    pub target_distance: f64,
    pub r_multiple: f64,
    pub risk_budget_usd: f64,
    pub units: f64,
    pub notional_usd: f64,
    pub margin_pct: f64,
    pub current_heat_pct: f64,
    pub projected_heat_pct: f64,
    pub heat_within_limit: bool,
    pub warnings: Vec<String>,
}

/// Computes exact risk-budgeted units, stop distance %, R-multiple, notional $, equity margin %,
/// and portfolio heat compliance (against a 6.0% desk cap).
pub fn compute_position_size(
    entry: f64,
    stop: f64,
    target: f64,
    equity: f64,
    risk_pct: f64,
    current_heat_pct: f64,
) -> PositionSizeReport {
    let mut warnings = Vec::new();
    let entry_ok = entry.is_finite() && entry > 0.0;
    let stop_ok = stop.is_finite() && stop > 0.0;
    let eq = if equity.is_finite() && equity > 0.0 {
        equity
    } else {
        warnings.push("Equity must be positive; defaulting sizing to 0 units.".to_owned());
        0.0
    };
    let r_pct = if risk_pct.is_finite() && risk_pct >= 0.0 {
        risk_pct
    } else {
        0.0
    };
    let cur_heat = if current_heat_pct.is_finite() && current_heat_pct >= 0.0 {
        current_heat_pct
    } else {
        0.0
    };

    let is_long = stop <= entry;
    let direction = if is_long { "long" } else { "short" }.to_owned();
    let stop_distance = if entry_ok && stop_ok {
        (entry - stop).abs()
    } else {
        warnings.push("Entry and stop prices must both be positive.".to_owned());
        0.0
    };
    let stop_distance_pct = if entry_ok && stop_distance > 0.0 {
        (stop_distance / entry) * 100.0
    } else {
        0.0
    };
    let target_distance = if entry_ok && target.is_finite() && target > 0.0 {
        if is_long {
            target - entry
        } else {
            entry - target
        }
    } else {
        0.0
    };
    let r_multiple = if stop_distance > 1e-12 {
        target_distance / stop_distance
    } else {
        warnings.push("Stop price equals entry price; risk unit is zero.".to_owned());
        0.0
    };

    let risk_budget_usd = eq * (r_pct / 100.0);
    let units = if stop_distance > 1e-12 && eq > 0.0 {
        risk_budget_usd / stop_distance
    } else {
        0.0
    };
    let notional_usd = if entry_ok { units * entry } else { 0.0 };
    let margin_pct = if eq > 0.0 {
        (notional_usd / eq) * 100.0
    } else {
        0.0
    };
    let projected_heat_pct = cur_heat + r_pct;
    let heat_within_limit = projected_heat_pct <= DESK_HEAT_CAP_PCT + 1e-9;

    if r_multiple < 1.5 && stop_distance > 1e-12 {
        warnings.push(format!(
            "Reward-to-risk ({r_multiple:.2}R) is below the 1.5R institutional threshold."
        ));
    }
    if r_pct > 2.0 {
        warnings.push(format!(
            "Per-trade risk ({r_pct:.2}%) exceeds 2.0% desk single-trade cap."
        ));
    }
    if !heat_within_limit {
        warnings.push(format!(
            "Projected portfolio heat ({projected_heat_pct:.2}%) exceeds {DESK_HEAT_CAP_PCT:.1}% desk heat limit."
        ));
    }
    if margin_pct > 100.0 {
        warnings.push(format!(
            "Notional ({margin_pct:.1}% of equity) exceeds 1x cash equity; leverage required or cap position."
        ));
    }
    if stop_distance_pct > 0.0 && stop_distance_pct < 0.25 {
        warnings.push(format!(
            "Stop distance ({stop_distance_pct:.2}%) is very tight and vulnerable to microstructure noise."
        ));
    } else if stop_distance_pct > 15.0 {
        warnings.push(format!(
            "Stop distance ({stop_distance_pct:.2}%) is wide; capital efficiency is reduced."
        ));
    }

    PositionSizeReport {
        direction,
        entry_price: round_digits(entry, 4),
        stop_price: round_digits(stop, 4),
        target_price: round_digits(target, 4),
        equity: round_digits(eq, 2),
        risk_pct: round_digits(r_pct, 2),
        stop_distance: round_digits(stop_distance, 4),
        stop_distance_pct: round_digits(stop_distance_pct, 2),
        target_distance: round_digits(target_distance, 4),
        r_multiple: round_digits(r_multiple, 2),
        risk_budget_usd: round_digits(risk_budget_usd, 2),
        units: round_digits(units, 6),
        notional_usd: round_digits(notional_usd, 2),
        margin_pct: round_digits(margin_pct, 2),
        current_heat_pct: round_digits(cur_heat, 2),
        projected_heat_pct: round_digits(projected_heat_pct, 2),
        heat_within_limit,
        warnings,
    }
}

/// Quantitative market regime classification & suggested strategy family.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegimeDetectionReport {
    /// Legacy-compatible label (`"trending_bull"` | `"trending_bear"` | `"range_compression"` | `"vol_expansion"` | `"exhaustion"`).
    pub regime: String,
    /// Confidence in `0.0..=100.0`.
    pub confidence: f64,
    pub squeeze_active: bool,
    pub adx14: Option<f64>,
    pub bb_bandwidth_pct: Option<f64>,
    pub vol_ratio: Option<f64>,
    pub rsi14: Option<f64>,
    pub nbbo_spread_bps: Option<f64>,
    pub nbbo_imbalance: Option<f64>,
    pub suggested_strategy_family: String,
    pub rationale: Vec<String>,
    /// 3-Axis canonical regime matrix state:
    /// `"TrendUp"` | `"TrendDown"` | `"MeanRevertRange"` | `"SqueezeCompression"` | `"HighVolChop"` | `"ExhaustionClimax"`.
    #[serde(default)]
    pub matrix_regime: String,
    #[serde(default)]
    pub kaufman_er: Option<f64>,
    #[serde(default)]
    pub choppiness_index: Option<f64>,
    #[serde(default)]
    pub garman_klass_vol_pct: Option<f64>,
    #[serde(default)]
    pub variance_ratio: Option<f64>,
    #[serde(default)]
    pub rvol: Option<f64>,
    /// True in `HighVolChop` or un-released `SqueezeCompression` (forces selective `WAIT`).
    #[serde(default)]
    pub force_wait: bool,
    /// True in `MeanRevertRange` / `ExhaustionClimax` (zeroes out trend-chasing weights).
    #[serde(default)]
    pub zero_trend_chasing: bool,
}

/// Pure-Rust Kaufman Efficiency Ratio over `period` bars in `[0, 1]`.
pub fn kaufman_er_bars(bars: &[Bar], period: usize) -> Option<f64> {
    if period == 0 || bars.len() <= period {
        return None;
    }
    let end = bars.len().saturating_sub(1);
    let start = end.saturating_sub(period);
    let c_end = bars.get(end)?.close;
    let c_start = bars.get(start)?.close;
    if !c_end.is_finite() || !c_start.is_finite() {
        return None;
    }
    let direction = (c_end - c_start).abs();
    let mut volatility = 0.0_f64;
    for i in (start + 1)..=end {
        if let (Some(prev), Some(curr)) = (bars.get(i.saturating_sub(1)), bars.get(i)) {
            let diff = (curr.close - prev.close).abs();
            if diff.is_finite() {
                volatility += diff;
            }
        }
    }
    if volatility <= 1e-12 {
        Some(0.0)
    } else {
        Some((direction / volatility).clamp(0.0, 1.0))
    }
}

/// Pure-Rust Choppiness Index over `period` bars in `[0, 100]` (`>61.8` choppy, `<38.2` trending).
pub fn choppiness_index_bars(bars: &[Bar], period: usize) -> Option<f64> {
    if period < 2 || bars.len() <= period {
        return None;
    }
    let end = bars.len().saturating_sub(1);
    let start = end.saturating_sub(period.saturating_sub(1));
    let mut sum_tr = 0.0_f64;
    let mut max_h = f64::NEG_INFINITY;
    let mut min_l = f64::INFINITY;
    for i in start..=end {
        let b = bars.get(i)?;
        let prev_close = bars
            .get(i.saturating_sub(1))
            .map_or(b.open, |p| p.close);
        let tr = (b.high - b.low)
            .max((b.high - prev_close).abs())
            .max((b.low - prev_close).abs());
        if tr.is_finite() && tr > 0.0 {
            sum_tr += tr;
        }
        if b.high.is_finite() && b.high > max_h {
            max_h = b.high;
        }
        if b.low.is_finite() && b.low < min_l {
            min_l = b.low;
        }
    }
    let span = max_h - min_l;
    if span <= 1e-12 || sum_tr <= 1e-12 {
        return Some(100.0);
    }
    let ratio = (sum_tr / span).max(1.0);
    let denom = (period as f64).log10();
    if denom <= 1e-12 {
        return None;
    }
    Some((100.0 * ratio.log10() / denom).clamp(0.0, 100.0))
}

/// Pure-Rust Garman-Klass OHLC realized volatility rolling percentile in `[0, 100]`.
pub fn garman_klass_vol_percentile_bars(bars: &[Bar], period: usize, window: usize) -> Option<f64> {
    if period < 2 || bars.len() < period {
        return None;
    }
    let ln2_term = 2.0 * std::f64::consts::LN_2 - 1.0;
    let mut gk_var = Vec::with_capacity(bars.len());
    for b in bars {
        if b.open > 0.0 && b.high > 0.0 && b.low > 0.0 && b.close > 0.0 && b.high >= b.low {
            let hl = (b.high / b.low).ln();
            let co = (b.close / b.open).ln();
            let v = (0.5 * hl * hl - ln2_term * co * co).max(0.0);
            gk_var.push(if v.is_finite() { v } else { 0.0 });
        } else {
            gk_var.push(0.0);
        }
    }
    let mut vols = Vec::new();
    for end in (period - 1)..gk_var.len() {
        let start = end.saturating_sub(period - 1);
        let slice = gk_var.get(start..=end)?;
        let mean_v = slice.iter().sum::<f64>() / (period as f64);
        vols.push(mean_v.max(0.0).sqrt());
    }
    let current = *vols.last()?;
    let lookback_start = vols.len().saturating_sub(window.max(5));
    let hist = vols.get(lookback_start..)?;
    if hist.is_empty() {
        return None;
    }
    let le = hist.iter().filter(|&&v| v <= current + 1e-12).count();
    Some(((le as f64) / (hist.len() as f64) * 100.0).clamp(0.0, 100.0))
}

/// Pure-Rust Lo-MacKinlay Variance Ratio `VR(q)` over `window` bars (`>1.1` trending, `<0.9` mean-reverting).
pub fn variance_ratio_bars(bars: &[Bar], q: usize, window: usize) -> Option<f64> {
    if q < 2 || bars.len() < q.saturating_add(8) {
        return None;
    }
    let start = bars.len().saturating_sub(window.max(q.saturating_mul(4)));
    let slice = bars.get(start..)?;
    let log_closes: Vec<f64> = slice
        .iter()
        .filter_map(|b| (b.close.is_finite() && b.close > 0.0).then_some(b.close.ln()))
        .collect();
    if log_closes.len() <= q.saturating_add(4) {
        return None;
    }
    let r1: Vec<f64> = log_closes
        .windows(2)
        .filter_map(|w| Some(w.get(1)? - w.first()?))
        .collect();
    let rq: Vec<f64> = (q..log_closes.len())
        .filter_map(|i| Some(log_closes.get(i)? - log_closes.get(i.saturating_sub(q))?))
        .collect();
    let s1 = sample_std(&r1)?;
    let sq = sample_std(&rq)?;
    let var1 = s1 * s1;
    let varq = sq * sq;
    if var1 <= 1e-18 {
        return None;
    }
    Some((varq / ((q as f64) * var1)).clamp(0.0, 5.0))
}

/// Relative volume `bar.volume / SMA(volume, period)` on the latest bar.
pub fn relative_volume_bars(bars: &[Bar], period: usize) -> Option<f64> {
    if period == 0 || bars.len() < 2 {
        return None;
    }
    let last_vol = bars.last()?.volume;
    if !last_vol.is_finite() || last_vol < 0.0 {
        return None;
    }
    let end = bars.len().saturating_sub(1);
    let start = end.saturating_sub(period);
    let prev = bars.get(start..end)?;
    if prev.is_empty() {
        return None;
    }
    let avg = prev
        .iter()
        .map(|b| if b.volume.is_finite() && b.volume > 0.0 { b.volume } else { 0.0 })
        .sum::<f64>()
        / (prev.len() as f64);
    if avg <= 1e-12 {
        None
    } else {
        Some((last_vol / avg).clamp(0.0, 20.0))
    }
}

/// Classifies the current market regime using the 3-Axis Regime Matrix (Trend Efficiency via
/// Kaufman ER + Choppiness + Variance Ratio + AND-gated ADX, Volatility via Garman-Klass
/// percentile & VolRatio, Compression via BB/KC Squeeze & RVOL release) with 2-bar hysteresis.
pub fn compute_regime_detection(
    bars: &[Bar],
    nbbo_spread_bps: Option<f64>,
    nbbo_imbalance: Option<f64>,
) -> RegimeDetectionReport {
    let mut rationale = Vec::new();
    if bars.len() < 20 {
        rationale.push(format!(
            "Short window ({} bars); regime confidence is limited until >= 20 bars.",
            bars.len()
        ));
        return RegimeDetectionReport {
            regime: "range_compression".to_owned(),
            confidence: 20.0,
            squeeze_active: false,
            adx14: None,
            bb_bandwidth_pct: None,
            vol_ratio: None,
            rsi14: None,
            nbbo_spread_bps,
            nbbo_imbalance,
            suggested_strategy_family: "Wait / Insufficient History (< 20 bars)".to_owned(),
            rationale,
            matrix_regime: "MeanRevertRange".to_owned(),
            kaufman_er: None,
            choppiness_index: None,
            garman_klass_vol_pct: None,
            variance_ratio: None,
            rvol: None,
            force_wait: true,
            zero_trend_chasing: true,
        };
    }

    let close = bars.last().map_or(0.0, |b| b.close);
    let ema20_s = ema(bars, 20);
    let ema50_s = ema(bars, 50);
    let ema20 = last_some(&ema20_s);
    let ema50 = last_some(&ema50_s);
    let rsi14 = last_some(&rsi(bars, 14));
    let (adx_s, pdi_s, mdi_s) = adx(bars, 14);
    let adx14 = last_some(&adx_s);
    let prev_adx14 = adx_s
        .get(adx_s.len().saturating_sub(2))
        .copied()
        .flatten();
    let pdi14 = last_some(&pdi_s);
    let mdi14 = last_some(&mdi_s);

    let er_val = last_some(&galer_indicators::kaufman_er_bars(bars, 20));
    let chop_val = last_some(&galer_indicators::choppiness_index_bars(bars, 14));
    let gk_series = galer_indicators::garman_klass_vol_bars(bars, 14);
    let gk_vol_pct = galer_indicators::rolling_percentile_rank(&gk_series, 100);
    let vr4_val = galer_indicators::lo_mackinlay_variance_ratio_bars(bars, 4, 80);
    let rvol_val = last_some(&galer_indicators::relative_volume_bars(bars, 20));

    let closes_opt: Vec<Option<f64>> = bars
        .iter()
        .map(|b| b.close.is_finite().then_some(b.close))
        .collect();
    let (bb_mid_s, bb_up_s, bb_lo_s) = bollinger_values(&closes_opt, 20, 2.0);
    let (kc_up_s, _, kc_lo_s) = keltner(bars, 20, 10, 1.5);

    let bb_up = last_some(&bb_up_s);
    let bb_mid = last_some(&bb_mid_s);
    let bb_lo = last_some(&bb_lo_s);
    let kc_up = last_some(&kc_up_s);
    let kc_lo = last_some(&kc_lo_s);

    let bb_pct_b = match (bb_up, bb_lo) {
        (Some(u), Some(l)) if (u - l) > 1e-12 => Some((close - l) / (u - l)),
        _ => None,
    };
    let bb_bandwidth_pct = match (bb_up, bb_mid, bb_lo) {
        (Some(u), Some(m), Some(l)) if m.abs() > 1e-12 => Some(((u - l) / m) * 100.0),
        _ => None,
    };

    // Historical bandwidth percentile over last 60 bars
    let mut recent_bws = Vec::new();
    let start_bw = bars.len().saturating_sub(60);
    for i in start_bw..bars.len() {
        if let (Some(u), Some(m), Some(l)) = (
            bb_up_s.get(i).and_then(|v| *v),
            bb_mid_s.get(i).and_then(|v| *v),
            bb_lo_s.get(i).and_then(|v| *v),
        ) && m.abs() > 1e-12
        {
            recent_bws.push(((u - l) / m) * 100.0);
        }
    }
    let bw_low_pct = match (bb_bandwidth_pct, quantile_inc(&recent_bws, 0.2).ok()) {
        (Some(cur), Some(q20)) => cur <= q20 + 1e-9,
        _ => false,
    };
    let ttm_squeeze = match (bb_up, bb_lo, kc_up, kc_lo) {
        (Some(bu), Some(bl), Some(ku), Some(kl)) => bu < ku && bl > kl,
        _ => false,
    };
    let squeeze_active = ttm_squeeze || (bw_low_pct && bb_bandwidth_pct.is_some_and(|b| b < 5.0));
    let squeeze_released = squeeze_active
        && rvol_val.is_some_and(|rv| rv >= 1.5)
        && (bb_up.is_some_and(|u| close > u) || bb_lo.is_some_and(|l| close < l));

    let closes: Vec<f64> = bars
        .iter()
        .map(|b| b.close)
        .filter(|c| c.is_finite() && *c > 0.0)
        .collect();
    let rets = simple_returns(&closes);
    let vol_ratio = if rets.len() >= 25 {
        let full_sd = sample_std(&rets);
        let recent_sd = rets
            .get(rets.len().saturating_sub(20)..)
            .and_then(sample_std);
        match (recent_sd, full_sd) {
            (Some(r), Some(f)) if f > 1e-12 => Some(r / f),
            _ => None,
        }
    } else {
        None
    };

    let bull_stack = match (ema20, ema50) {
        (Some(e20), Some(e50)) => close > e20 && e20 > e50,
        (Some(e20), None) => close > e20,
        _ => false,
    };
    let bear_stack = match (ema20, ema50) {
        (Some(e20), Some(e50)) => close < e20 && e20 < e50,
        (Some(e20), None) => close < e20,
        _ => false,
    };
    // 2-bar hysteresis confirmation for directional EMA alignment
    let prev_close = bars
        .get(bars.len().saturating_sub(2))
        .map_or(close, |b| b.close);
    let prev_ema20 = ema20_s
        .get(ema20_s.len().saturating_sub(2))
        .copied()
        .flatten();
    let prev_ema50 = ema50_s
        .get(ema50_s.len().saturating_sub(2))
        .copied()
        .flatten();
    let prev_bull_stack = match (prev_ema20, prev_ema50) {
        (Some(e20), Some(e50)) => prev_close > e20 && e20 > e50,
        (Some(e20), None) => prev_close > e20,
        _ => bull_stack,
    };
    let prev_bear_stack = match (prev_ema20, prev_ema50) {
        (Some(e20), Some(e50)) => prev_close < e20 && e20 < e50,
        (Some(e20), None) => prev_close < e20,
        _ => bear_stack,
    };
    let bull_di = match (pdi14, mdi14) {
        (Some(p), Some(m)) => p > m,
        _ => false,
    };
    let bear_di = match (pdi14, mdi14) {
        (Some(p), Some(m)) => m > p,
        _ => false,
    };

    let adx_val = adx14.unwrap_or(18.0);
    let prev_adx_val = prev_adx14.unwrap_or(adx_val);
    let vr_val = vol_ratio.unwrap_or(1.0);
    let rsi_val = rsi14.unwrap_or(50.0);
    let er_num = er_val.unwrap_or(0.30);
    let chop_num = chop_val.unwrap_or(50.0);
    let gk_num = gk_vol_pct.unwrap_or(50.0);
    let vr4_num = vr4_val.unwrap_or(1.0);
    let spread_stress = nbbo_spread_bps.is_some_and(|s| s >= 15.0);

    // 2-bar hysteresis AND-gated trend strength (eliminates ADX=11 chop mislabeled as trending!)
    let adx_trending_2bar = adx_val >= 22.0 && prev_adx_val >= 20.0;
    let trend_efficiency_ok = er_num >= 0.25 && chop_num <= 58.0 && vr4_num >= 0.80;
    let high_vol_chop_cond = (vr_val >= 1.45 || gk_num >= 82.0 || spread_stress)
        && (!adx_trending_2bar || chop_num >= 58.0 || er_num < 0.22);

    let overbought_exhaust = rsi_val >= 78.0
        && ema20.is_some_and(|e| close > e)
        && (bb_pct_b.is_some_and(|b| b >= 0.95) || vr_val >= 1.3);
    let oversold_exhaust = rsi_val <= 22.0
        && ema20.is_some_and(|e| close < e)
        && (bb_pct_b.is_some_and(|b| b <= 0.05) || vr_val >= 1.3);

    let (regime, matrix_regime, mut conf, strategy, force_wait, zero_trend_chasing) =
        if overbought_exhaust || oversold_exhaust {
            rationale.push(format!(
                "Extreme RSI({rsi_val:.1}) with Bollinger band stretch signals exhaustion climax (trend chasing disabled)."
            ));
            (
                "exhaustion",
                "ExhaustionClimax",
                72.0 + ((rsi_val - 50.0).abs() - 25.0).max(0.0) * 0.8,
                "Tighten Stops / Counter-Move Fade Only on LTF CHoCH",
                false,
                true,
            )
        } else if high_vol_chop_cond {
            rationale.push(format!(
                "High-vol chop (VolRatio {vr_val:.2}x, GK-Vol p{gk_num:.0}, CHOP {chop_num:.1}, ER {er_num:.2}) — hard WAIT."
            ));
            (
                "vol_expansion",
                "HighVolChop",
                66.0 + ((vr_val - 1.2).max(0.0) * 18.0).min(24.0),
                "Hard WAIT — High-Volatility Whipsaw Regime",
                true,
                true,
            )
        } else if squeeze_active && !squeeze_released && adx_val < 24.0 {
            rationale.push(format!(
                "Squeeze compression active (BW {:.2}%, ADX {adx_val:.1}, RVOL {:.2}x < 1.5x release) — hold WAIT.",
                bb_bandwidth_pct.unwrap_or(0.0),
                rvol_val.unwrap_or(1.0)
            ));
            (
                "range_compression",
                "SqueezeCompression",
                68.0 + (22.0 - adx_val).max(0.0) * 1.1,
                "WAIT for Squeeze Release (Close Outside BB + RVOL >= 1.5x)",
                true,
                true,
            )
        } else if bull_stack && prev_bull_stack && adx_trending_2bar && bull_di && trend_efficiency_ok
        {
            let mut c = 62.0;
            c += 12.0;
            rationale.push(format!(
                "AND-gated TrendUp: Close > EMA20 > EMA50 (2-bar confirmed), ADX {adx_val:.1}, ER {er_num:.2}, CHOP {chop_num:.1}."
            ));
            if adx_val >= 25.0 {
                c += ((adx_val - 20.0) * 0.7).min(15.0);
            }
            if vr4_num > 1.05 {
                c += 5.0;
            }
            if nbbo_imbalance.is_some_and(|imb| imb > 0.1) {
                c += 4.0;
                rationale.push("Positive NBBO bid imbalance supports upside continuation.".to_owned());
            }
            (
                "trending_bull",
                "TrendUp",
                c,
                "Trend-Following Pullback Limit / OB-VWAP Continuation",
                false,
                false,
            )
        } else if bear_stack && prev_bear_stack && adx_trending_2bar && bear_di && trend_efficiency_ok
        {
            let mut c = 62.0;
            c += 12.0;
            rationale.push(format!(
                "AND-gated TrendDown: Close < EMA20 < EMA50 (2-bar confirmed), ADX {adx_val:.1}, ER {er_num:.2}, CHOP {chop_num:.1}."
            ));
            if adx_val >= 25.0 {
                c += ((adx_val - 20.0) * 0.7).min(15.0);
            }
            if vr4_num > 1.05 {
                c += 5.0;
            }
            if nbbo_imbalance.is_some_and(|imb| imb < -0.1) {
                c += 4.0;
                rationale.push("Negative NBBO offer imbalance confirms downside flow.".to_owned());
            }
            (
                "trending_bear",
                "TrendDown",
                c,
                "Bearish Trend Continuation / Pullback Rally-Fade Limit",
                false,
                false,
            )
        } else if squeeze_released {
            let dir_bull = bb_up.is_some_and(|u| close > u) || bull_di;
            rationale.push(format!(
                "Squeeze breakout released with RVOL {:.2}x (>= 1.5x).",
                rvol_val.unwrap_or(1.5)
            ));
            if dir_bull {
                (
                    "trending_bull",
                    "TrendUp",
                    72.0,
                    "Squeeze Breakout Stop-Limit Expansion (Long)",
                    false,
                    false,
                )
            } else {
                (
                    "trending_bear",
                    "TrendDown",
                    72.0,
                    "Squeeze Breakout Stop-Limit Expansion (Short)",
                    false,
                    false,
                )
            }
        } else {
            rationale.push(format!(
                "Non-trending range rotation (ADX {adx_val:.1}, ER {er_num:.2}, CHOP {chop_num:.1}, VR4 {vr4_num:.2}) — trend chasing zeroed."
            ));
            (
                "range_compression",
                "MeanRevertRange",
                56.0 + (22.0 - adx_val).clamp(0.0, 16.0),
                "Mean-Reversion Range / VWAP-Sweep Limit Fade",
                false,
                true,
            )
        };

    if spread_stress {
        conf -= 8.0;
        rationale.push(format!(
            "Elevated NBBO spread ({:.1} bps) reduces regime confidence.",
            nbbo_spread_bps.unwrap_or(0.0)
        ));
    }

    RegimeDetectionReport {
        regime: regime.to_owned(),
        confidence: round_digits(conf.clamp(25.0, 95.0), 1),
        squeeze_active,
        adx14: adx14.map(|v| round_digits(v, 2)),
        bb_bandwidth_pct: bb_bandwidth_pct.map(|v| round_digits(v, 2)),
        vol_ratio: vol_ratio.map(|v| round_digits(v, 2)),
        rsi14: rsi14.map(|v| round_digits(v, 1)),
        nbbo_spread_bps: nbbo_spread_bps.map(|v| round_digits(v, 2)),
        nbbo_imbalance: nbbo_imbalance.map(|v| round_digits(v, 4)),
        suggested_strategy_family: strategy.to_owned(),
        rationale,
        matrix_regime: matrix_regime.to_owned(),
        kaufman_er: er_val.map(|v| round_digits(v, 3)),
        choppiness_index: chop_val.map(|v| round_digits(v, 1)),
        garman_klass_vol_pct: gk_vol_pct.map(|v| round_digits(v, 1)),
        variance_ratio: vr4_val.map(|v| round_digits(v, 3)),
        rvol: rvol_val.map(|v| round_digits(v, 2)),
        force_wait,
        zero_trend_chasing,
    }
}

/// One structured branch (Bull, Base, or Bear) inside a scenario analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioCase {
    pub name: String,
    pub target_price: f64,
    pub implied_move_pct: f64,
    pub trigger: String,
    pub invalidation: String,
    pub drivers: Vec<String>,
}

/// Structured Bull / Base / Bear scenario analysis with honest structural R-multiple,
/// sweep-buffered stop distances, skew ratio, and pre-mortem cause.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioAnalysisReport {
    pub current_price: f64,
    pub atr_14: f64,
    pub stop_distance: f64,
    pub bull: ScenarioCase,
    pub base: ScenarioCase,
    pub bear: ScenarioCase,
    pub r_multiple: f64,
    /// Upside / downside implied move ratio (`> 1.0` favors long skew).
    pub skew_ratio: f64,
    pub pre_mortem_cause: String,
    #[serde(default)]
    pub bear_r_multiple: f64,
    #[serde(default)]
    pub bull_stop_price: f64,
    #[serde(default)]
    pub bear_stop_price: f64,
    #[serde(default)]
    pub stop_atr_multiple: f64,
    #[serde(default)]
    pub stop_too_wide: bool,
    #[serde(default)]
    pub sweep_buffer_beta: f64,
}

/// Unified single-source-of-truth trade execution geometry shared across `ScenarioAnalysisReport`,
/// `ai_call_line`, `build_ai_decision_quiz`, `plan_swarm_predictive_tools`, `WorkflowQuestion`,
/// `ShadowSignalInput`, and `DecisionRecord`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeGeometryPlan {
    /// `"PULLBACK_LIMIT"` | `"STOP_LIMIT"` | `"MARKET"` | `"WAIT"`
    pub entry_kind: String,
    pub direction: String, // "long" | "short" | "flat"
    pub entry_price: f64,
    pub stop_price: f64,
    pub tp1_price: f64,
    pub tp1_pct: f64,
    /// Initial stop-ratchet upon TP1 hit (`-0.25R` staged breakeven).
    pub staged_be_price: f64,
    /// Full breakeven + round-trip fees ratchet triggered at `+1.5R`.
    pub be_ratchet_price: f64,
    pub tp2_price: f64,
    pub trail_atr_dist: f64,
    pub stop_distance: f64,
    pub stop_atr_multiple: f64,
    pub tp1_r_multiple: f64,
    pub r_multiple: f64,
    pub stop_too_wide: bool,
    pub max_hold_bars: usize,
    pub ttl_bars: usize,
    pub anchor_reason: String,
}

/// Regime-scaled sweep liquidity buffer multiplier `beta` in `[0.35, 0.75]` times `ATR_14`.
pub fn regime_sweep_buffer_beta(regime_hint: Option<&str>) -> f64 {
    match regime_hint.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "highvolchop" | "high_vol_chop" | "vol_expansion" => 0.75,
        "trendup" | "trenddown" | "trending_bull" | "trending_bear" => 0.50,
        "squeezecompression" | "squeeze_compression" | "meanrevertrange" | "range_compression" => {
            0.40
        }
        "exhaustionclimax" | "exhaustion" => 0.35,
        _ => 0.50,
    }
}

/// Builds structured Bull/Base/Bear targets, triggers, invalidations, honest structural R-multiple,
/// skew ratio, and pre-mortem failure cause from bars and [`ExtendedReturnsRisk`].
pub fn compute_scenario_analysis(
    bars: &[Bar],
    risk: &ExtendedReturnsRisk,
    stop_mult: f64,
    target_mult: f64,
) -> ScenarioAnalysisReport {
    compute_scenario_analysis_detailed(bars, risk, stop_mult, target_mult, None, None)
}

/// Full structural scenario analysis with asset-aware spread noise floor (`max(3*spread, 0.5*ATR_14)`),
/// regime-scaled sweep buffer `beta * ATR_14` (`0.35..=0.75`), `> 3.5 * ATR_14` wide-stop VETO flag,
/// and **honest structural TP1** capped at nearest real opposing resistance/support/OB (NEVER
/// tautologically inflated past resistance!).
pub fn compute_scenario_analysis_detailed(
    bars: &[Bar],
    risk: &ExtendedReturnsRisk,
    stop_mult: f64,
    target_mult: f64,
    spread_bps: Option<f64>,
    regime_hint: Option<&str>,
) -> ScenarioAnalysisReport {
    let close = bars.last().map_or(0.0, |b| b.close).max(0.0);
    let structure = compute_market_structure(bars);
    let fallback_atr = if structure.atr_14 > 0.0 {
        structure.atr_14
    } else {
        (close * 0.005).max(1e-6)
    };
    let atr_14 = last_some(&atr(bars, 14))
        .filter(|&a| a.is_finite() && a > 0.0)
        .unwrap_or(fallback_atr);

    let s_mult = if stop_mult.is_finite() && stop_mult > 0.0 {
        stop_mult
    } else {
        1.5
    };
    let t_mult = if target_mult.is_finite() && target_mult > 0.0 {
        target_mult
    } else {
        2.5
    };

    let beta = regime_sweep_buffer_beta(regime_hint);
    let spread_px = spread_bps
        .filter(|s| s.is_finite() && *s > 0.0)
        .map_or(0.0, |bps| close * bps / 10_000.0);
    // Asset-aware stop floor: replaces broken hardcoded `0.6%` floor (which broke FX/indices).
    let min_stop_floor = (3.0 * spread_px)
        .max(0.5 * atr_14)
        .max(close * 1e-5)
        .max(1e-6);

    // Structural Bull SL: nearest swing low or bullish OB distal below close + sweep buffer `beta * ATR_14`.
    let mut bull_struct_anchor: Option<f64> = None;
    for p in structure.swing_lows.iter().rev() {
        if p.price < close - 0.25 * atr_14 && (close - p.price) <= 3.2 * atr_14 {
            bull_struct_anchor = Some(p.price);
            break;
        }
    }
    if let Some((_, _, ob_lo)) = structure.bull_ob
        && ob_lo < close - 0.25 * atr_14
        && (close - ob_lo) <= 3.2 * atr_14
    {
        bull_struct_anchor = Some(match bull_struct_anchor {
            Some(cur) => cur.max(ob_lo),
            None => ob_lo,
        });
    }
    let bull_inval = bull_struct_anchor
        .map_or_else(
            || (close - atr_14 * s_mult).max(1e-6),
            |lvl| (lvl - beta * atr_14).max(1e-6),
        )
        .min((close - min_stop_floor).max(1e-6))
        .max(1e-6);
    let bull_stop_dist = (close - bull_inval).max(min_stop_floor);

    // Structural Bear SL: nearest swing high or bearish OB distal above close + sweep buffer `beta * ATR_14`.
    let mut bear_struct_anchor: Option<f64> = None;
    for p in structure.swing_highs.iter().rev() {
        if p.price > close + 0.25 * atr_14 && (p.price - close) <= 3.2 * atr_14 {
            bear_struct_anchor = Some(p.price);
            break;
        }
    }
    if let Some((_, ob_hi, _)) = structure.bear_ob
        && ob_hi > close + 0.25 * atr_14
        && (ob_hi - close) <= 3.2 * atr_14
    {
        bear_struct_anchor = Some(match bear_struct_anchor {
            Some(cur) => cur.min(ob_hi),
            None => ob_hi,
        });
    }
    let bear_inval = bear_struct_anchor
        .map_or_else(
            || close + atr_14 * s_mult,
            |lvl| lvl + beta * atr_14,
        )
        .max(close + min_stop_floor);
    let bear_stop_dist = (bear_inval - close).max(min_stop_floor);

    let stop_distance = bull_stop_dist;
    let stop_atr_multiple = if atr_14 > 1e-12 {
        round_digits(stop_distance / atr_14, 2)
    } else {
        s_mult
    };
    let stop_too_wide = bull_stop_dist > 3.5 * atr_14;

    // Collect real structural resistance levels strictly above close (for honest Bull TP1 cap).
    let mut overhead_resistances: Vec<f64> = structure
        .swing_highs
        .iter()
        .filter(|p| p.price > close + 0.1 * atr_14)
        .map(|p| p.price)
        .collect();
    if let Some((_, _, ob_lo)) = structure.bear_ob
        && ob_lo > close + 0.1 * atr_14
    {
        overhead_resistances.push(ob_lo);
    }
    if let Some((_, _, fvg_lo)) = structure.bear_fvg
        && fvg_lo > close + 0.1 * atr_14
    {
        overhead_resistances.push(fvg_lo);
    }
    if let Some(ph) = structure.period_high
        && ph.price > close + 0.1 * atr_14
    {
        overhead_resistances.push(ph.price);
    }
    let nearest_res = overhead_resistances
        .iter()
        .copied()
        .filter(|p| p.is_finite() && *p > close)
        .fold(None::<f64>, |acc, p| {
            Some(acc.map_or(p, |cur| cur.min(p)))
        });

    // Collect real structural support levels strictly below close (for honest Bear TP1 cap).
    let mut underlying_supports: Vec<f64> = structure
        .swing_lows
        .iter()
        .filter(|p| p.price < close - 0.1 * atr_14)
        .map(|p| p.price)
        .collect();
    if let Some((_, ob_hi, _)) = structure.bull_ob
        && ob_hi < close - 0.1 * atr_14
    {
        underlying_supports.push(ob_hi);
    }
    if let Some((_, fvg_hi, _)) = structure.bull_fvg
        && fvg_hi < close - 0.1 * atr_14
    {
        underlying_supports.push(fvg_hi);
    }
    if let Some(pl) = structure.period_low
        && pl.price < close - 0.1 * atr_14
    {
        underlying_supports.push(pl.price);
    }
    let nearest_sup = underlying_supports
        .iter()
        .copied()
        .filter(|p| p.is_finite() && *p > 0.0 && *p < close)
        .fold(None::<f64>, |acc, p| {
            Some(acc.map_or(p, |cur| cur.max(p)))
        });

    let res_px = nearest_res
        .or_else(|| structure.period_high.map(|p| p.price))
        .unwrap_or(close + stop_distance);
    let sup_px = nearest_sup
        .or_else(|| structure.period_low.map(|p| p.price))
        .unwrap_or((close - bear_stop_dist).max(1e-6));

    // HONEST structural TP1: cap at nearest real resistance/support/opposing OB BEFORE checking R:R!
    // NEVER inflate TP past resistance via `.max(res_px + atr_14)`.
    let nominal_bull_target = close + bull_stop_dist * t_mult;
    let bull_target = match nearest_res {
        Some(r) if r < nominal_bull_target => {
            (r - 0.05 * atr_14).max(close + 0.05 * atr_14)
        }
        _ => nominal_bull_target,
    };
    let nominal_bear_target = (close - bear_stop_dist * t_mult).max(1e-6);
    let bear_target = match nearest_sup {
        Some(s) if s > nominal_bear_target => {
            (s + 0.05 * atr_14).min((close - 0.05 * atr_14).max(1e-6)).max(1e-6)
        }
        _ => nominal_bear_target,
    };
    let base_target = 0.5 * (res_px + sup_px);

    let pct_move = |px: f64| -> f64 {
        if close > 1e-12 {
            round_digits(((px / close) - 1.0) * 100.0, 2)
        } else {
            0.0
        }
    };

    let bull_upside = (bull_target - close).max(0.0);
    let bear_downside = (close - bear_target).max(0.0);
    let r_multiple = if bull_stop_dist > 1e-12 {
        round_digits(bull_upside / bull_stop_dist, 2)
    } else {
        0.0
    };
    let bear_r_multiple = if bear_stop_dist > 1e-12 {
        round_digits(bear_downside / bear_stop_dist, 2)
    } else {
        0.0
    };
    let skew_ratio = if bear_downside > 1e-12 {
        round_digits(bull_upside / bear_downside, 2)
    } else {
        r_multiple
    };

    let pre_mortem_cause = if risk.split_like_warning {
        format!(
            "Unadjusted split/gap anomaly or flash-crash discontinuity gaps straight through stop ${bull_inval:.4} before liquidity recovers."
        )
    } else if risk.var_95_bar_pct.is_some_and(|v| v >= 3.5)
        || risk
            .max_drawdown
            .as_ref()
            .is_some_and(|d| d.depth_pct >= 18.0 && !d.recovered)
    {
        format!(
            "Elevated tail-loss regime (95% VaR -{:.2}%) triggers a liquidity vacuum below structural support ${sup_px:.2}, cascading toward ${bear_target:.2}.",
            risk.var_95_bar_pct.unwrap_or(0.0)
        )
    } else {
        format!(
            "Rejection at nearest structural resistance ${res_px:.2} traps late longs and sweeps buffered stops below ${bull_inval:.2} toward ${bear_target:.2}."
        )
    };

    let bull = ScenarioCase {
        name: "Bull".to_owned(),
        target_price: round_digits(bull_target, 5),
        implied_move_pct: pct_move(bull_target),
        trigger: format!(
            "Pullback defense above ${bull_inval:.4} targeting structural resistance ${res_px:.4}"
        ),
        invalidation: format!(
            "Sweep-buffered structural stop at ${bull_inval:.4} ({:.2}x ATR)",
            stop_atr_multiple
        ),
        drivers: vec![
            format!(
                "Honest structural target ${bull_target:.4} ({r_multiple:.2}R capped at real resistance)"
            ),
            format!("Nearest overhead barrier at ${res_px:.4}"),
        ],
    };

    let base = ScenarioCase {
        name: "Base".to_owned(),
        target_price: round_digits(base_target, 5),
        implied_move_pct: pct_move(base_target),
        trigger: format!("Range-bound rotation inside [${sup_px:.4}, ${res_px:.4}]"),
        invalidation: format!("Sustained breakout outside [${sup_px:.4}, ${res_px:.4}]"),
        drivers: vec![
            format!("Mean reversion toward pivot midpoint ${base_target:.4}"),
            format!(
                "Observed window volatility {}",
                risk.volatility_pct
                    .map_or_else(|| "n/a".to_owned(), |v| format!("{v:.1}%"))
            ),
        ],
    };

    let bear = ScenarioCase {
        name: "Bear".to_owned(),
        target_price: round_digits(bear_target, 5),
        implied_move_pct: pct_move(bear_target),
        trigger: format!(
            "Rejection below ${bear_inval:.4} targeting structural support ${sup_px:.4}"
        ),
        invalidation: format!(
            "Sweep-buffered structural stop at ${bear_inval:.4} ({:.2}x ATR)",
            if atr_14 > 1e-12 { bear_stop_dist / atr_14 } else { s_mult }
        ),
        drivers: vec![
            format!(
                "Honest structural target ${bear_target:.4} ({bear_r_multiple:.2}R capped at real support)"
            ),
            format!(
                "Observed 95% CVaR {}",
                risk.cvar_95_bar_pct
                    .map_or_else(|| "n/a".to_owned(), |v| format!("-{v:.2}%"))
            ),
        ],
    };

    ScenarioAnalysisReport {
        current_price: round_digits(close, 5),
        atr_14: round_digits(atr_14, 5),
        stop_distance: round_digits(stop_distance, 5),
        bull,
        base,
        bear,
        r_multiple,
        skew_ratio,
        pre_mortem_cause,
        bear_r_multiple,
        bull_stop_price: round_digits(bull_inval, 5),
        bear_stop_price: round_digits(bear_inval, 5),
        stop_atr_multiple,
        stop_too_wide,
        sweep_buffer_beta: beta,
    }
}

/// Computes a regime-adaptive Pullback Limit (or Squeeze Stop-Limit) entry + sweep-buffered SL +
/// scaled exit plan (`TP1` at `1.0..1.2R` capped at structural barrier, staged BE `-0.25R -> BE+fees @ +1.5R`,
/// `TP2` runner, `2.0 * ATR_14` Chandelier trail, `max_hold_bars` time-stop).
#[allow(clippy::too_many_arguments)]
pub fn compute_trade_geometry_plan(
    bars: &[Bar],
    scenario: &ScenarioAnalysisReport,
    regime: &RegimeDetectionReport,
    direction_is_long: Option<bool>,
    microprice: Option<f64>,
    vwap_price: Option<f64>,
    spread_bps: Option<f64>,
    round_trip_fee_bps: f64,
    timeframe: &str,
) -> TradeGeometryPlan {
    let close = scenario.current_price.max(1e-6);
    let atr_14 = scenario.atr_14.max(close * 1e-4).max(1e-6);
    let structure = compute_market_structure(bars);
    let ref_px = microprice
        .filter(|p| p.is_finite() && *p > 0.0)
        .unwrap_or(close);
    let spread_px = spread_bps
        .filter(|s| s.is_finite() && *s > 0.0)
        .map_or(0.0, |bps| ref_px * bps / 10_000.0);
    let min_stop_floor = (3.0 * spread_px).max(0.5 * atr_14).max(ref_px * 1e-5);
    let max_hold_bars = match timeframe {
        "1m" | "5m" => 24,
        "15m" | "30m" => 20,
        "1h" | "4h" => 18,
        _ => 15,
    };
    let ttl_bars = match timeframe {
        "1m" | "5m" => 10,
        "15m" | "30m" => 8,
        _ => 6,
    };

    let Some(is_long) = direction_is_long else {
        return TradeGeometryPlan {
            entry_kind: "WAIT".to_owned(),
            direction: "flat".to_owned(),
            entry_price: round_digits(ref_px, 5),
            stop_price: round_digits(scenario.bull_stop_price, 5),
            tp1_price: round_digits(scenario.bull.target_price, 5),
            tp1_pct: 0.50,
            staged_be_price: round_digits(ref_px, 5),
            be_ratchet_price: round_digits(ref_px, 5),
            tp2_price: round_digits(scenario.bull.target_price, 5),
            trail_atr_dist: round_digits(2.0 * atr_14, 5),
            stop_distance: round_digits(scenario.stop_distance, 5),
            stop_atr_multiple: scenario.stop_atr_multiple,
            tp1_r_multiple: 0.0,
            r_multiple: scenario.r_multiple,
            stop_too_wide: scenario.stop_too_wide,
            max_hold_bars,
            ttl_bars,
            anchor_reason: "Stay flat — waiting for positive calibrated edge & clean regime"
                .to_owned(),
        };
    };

    let is_squeeze_breakout = regime.squeeze_active
        && !regime.force_wait
        && (regime.matrix_regime == "TrendUp" || regime.matrix_regime == "TrendDown");

    // Candidate pullback anchors within [0.30 * ATR, 0.80 * ATR] favorable to entry
    let min_pb = 0.30 * atr_14;
    let max_pb = 0.80 * atr_14;
    let mut best_anchor: Option<(f64, String)> = None;
    let mut consider = |px: f64, label: &str| {
        if !px.is_finite() || px <= 0.0 {
            return;
        }
        let dist = if is_long { ref_px - px } else { px - ref_px };
        if dist >= min_pb && dist <= max_pb {
            let closer = best_anchor
                .as_ref()
                .is_none_or(|(cur, _)| (ref_px - px).abs() < (ref_px - *cur).abs());
            if closer {
                best_anchor = Some((px, label.to_owned()));
            }
        }
    };

    if is_long {
        if let Some((_, ob_hi, _)) = structure.bull_ob {
            consider(ob_hi, "Fresh Demand OB Proximal");
        }
        if let Some((_, fvg_hi, _)) = structure.bull_fvg {
            consider(fvg_hi, "Unfilled Bull FVG Edge");
        }
        if let Some(vw) = vwap_price {
            consider(vw, "Session VWAP");
        }
        if let Some(e20) = last_some(&ema(bars, 20)) {
            consider(e20, "EMA20 Pullback");
        }
    } else {
        if let Some((_, _, ob_lo)) = structure.bear_ob {
            consider(ob_lo, "Fresh Supply OB Proximal");
        }
        if let Some((_, _, fvg_lo)) = structure.bear_fvg {
            consider(fvg_lo, "Unfilled Bear FVG Edge");
        }
        if let Some(vw) = vwap_price {
            consider(vw, "Session VWAP");
        }
        if let Some(e20) = last_some(&ema(bars, 20)) {
            consider(e20, "EMA20 Pullback");
        }
    }

    let (entry_kind, entry_price, anchor_reason) = if is_squeeze_breakout {
        let trig = if is_long {
            ref_px + 0.15 * atr_14
        } else {
            (ref_px - 0.15 * atr_14).max(1e-6)
        };
        (
            "STOP_LIMIT".to_owned(),
            trig,
            "Squeeze Release Stop-Limit (+0.15 ATR trigger)".to_owned(),
        )
    } else if let Some((px, lbl)) = best_anchor {
        (
            "PULLBACK_LIMIT".to_owned(),
            px,
            format!("Post-Only Pullback Limit @ {lbl}"),
        )
    } else {
        // Default disciplined pullback 0.35 ATR inside microprice
        let px = if is_long {
            (ref_px - 0.35 * atr_14).max(1e-6)
        } else {
            ref_px + 0.35 * atr_14
        };
        (
            "PULLBACK_LIMIT".to_owned(),
            px,
            "Post-Only Pullback Limit (0.35 ATR inside microprice)".to_owned(),
        )
    };

    let raw_sl = if is_long {
        scenario
            .bull_stop_price
            .min((entry_price - min_stop_floor).max(1e-6))
            .max(1e-6)
    } else {
        scenario.bear_stop_price.max(entry_price + min_stop_floor)
    };
    let stop_distance = (entry_price - raw_sl).abs().max(min_stop_floor);
    let stop_atr_multiple = round_digits(stop_distance / atr_14, 2);
    let stop_too_wide = stop_distance > 3.5 * atr_14;

    // Honest structural target ceiling from ScenarioAnalysisReport (NEVER inflated past resistance!)
    let struct_ceiling = if is_long {
        scenario.bull.target_price.max(entry_price + 0.1 * atr_14)
    } else {
        scenario
            .bear
            .target_price
            .min((entry_price - 0.1 * atr_14).max(1e-6))
            .max(1e-6)
    };

    // Scaled Exit Plan: TP1 at 1.15R (capped at structural ceiling), TP2 runner at structural target
    let nom_tp1 = if is_long {
        entry_price + 1.15 * stop_distance
    } else {
        (entry_price - 1.15 * stop_distance).max(1e-6)
    };
    let tp1_price = if is_long {
        nom_tp1.min(struct_ceiling)
    } else {
        nom_tp1.max(struct_ceiling)
    };
    let tp2_price = if is_long {
        struct_ceiling.max(tp1_price)
    } else {
        struct_ceiling.min(tp1_price)
    };

    // Staged Breakeven: -0.25R on TP1 hit, then BE + round-trip fees at +1.5R
    let fee_px = entry_price * (round_trip_fee_bps.max(0.0) / 10_000.0);
    let staged_be_price = if is_long {
        (entry_price - 0.25 * stop_distance).max(raw_sl)
    } else {
        (entry_price + 0.25 * stop_distance).min(raw_sl)
    };
    let be_ratchet_price = if is_long {
        entry_price + fee_px
    } else {
        (entry_price - fee_px).max(1e-6)
    };

    let tp1_r_multiple = round_digits((tp1_price - entry_price).abs() / stop_distance, 2);
    let r_multiple = round_digits((tp2_price - entry_price).abs() / stop_distance, 2);

    TradeGeometryPlan {
        entry_kind,
        direction: if is_long { "long" } else { "short" }.to_owned(),
        entry_price: round_digits(entry_price, 5),
        stop_price: round_digits(raw_sl, 5),
        tp1_price: round_digits(tp1_price, 5),
        tp1_pct: 0.50,
        staged_be_price: round_digits(staged_be_price, 5),
        be_ratchet_price: round_digits(be_ratchet_price, 5),
        tp2_price: round_digits(tp2_price, 5),
        trail_atr_dist: round_digits(2.0 * atr_14, 5),
        stop_distance: round_digits(stop_distance, 5),
        stop_atr_multiple,
        tp1_r_multiple,
        r_multiple,
        stop_too_wide,
        max_hold_bars,
        ttl_bars,
        anchor_reason,
    }
}

/// Computes Ledoit-Wolf correlated portfolio heat `sqrt(r^T C r)` (in % of equity), where `C` is
/// the correlation matrix derived from [`ledoit_wolf_shrinkage`] over return series of open + candidate
/// positions. Falls back safely to conservative pairwise correlation `0.65` when return histories
/// are unavailable or too short.
pub fn correlated_portfolio_heat_pct(
    asset_risk_pcts: &[f64],
    return_columns: &[Vec<f64>],
) -> f64 {
    let p = asset_risk_pcts.len();
    if p == 0 {
        return 0.0;
    }
    if p == 1 {
        return asset_risk_pcts
            .first()
            .copied()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0);
    }

    let r_vec: Vec<f64> = asset_risk_pcts
        .iter()
        .map(|&v| if v.is_finite() && v > 0.0 { v } else { 0.0 })
        .collect();

    let min_obs = return_columns.iter().map(Vec::len).min().unwrap_or(0);
    let corr_matrix: Vec<Vec<f64>> = if return_columns.len() == p && min_obs >= 10 {
        let aligned: Vec<Vec<f64>> = return_columns
            .iter()
            .map(|col| {
                let start = col.len().saturating_sub(min_obs);
                col.get(start..).map(<[f64]>::to_vec).unwrap_or_default()
            })
            .collect();
        let (cov, _) = ledoit_wolf_shrinkage(&aligned);
        let stds: Vec<f64> = (0..p)
            .map(|i| mat_get(&cov, i, i).max(0.0).sqrt())
            .collect();
        let mut c = vec![vec![0.0_f64; p]; p];
        for i in 0..p {
            for j in 0..p {
                let val = if i == j {
                    1.0
                } else {
                    let denom = stds.get(i).copied().unwrap_or(0.0)
                        * stds.get(j).copied().unwrap_or(0.0);
                    if denom > 1e-12 {
                        (mat_get(&cov, i, j) / denom).clamp(-1.0, 1.0)
                    } else {
                        0.65
                    }
                };
                mat_set(&mut c, i, j, val);
            }
        }
        c
    } else {
        // Conservative cross-asset correlation assumption when return columns are unavailable
        let mut c = vec![vec![0.65_f64; p]; p];
        for i in 0..p {
            mat_set(&mut c, i, i, 1.0);
        }
        c
    };

    let mut quad = 0.0_f64;
    for i in 0..p {
        let ri = r_vec.get(i).copied().unwrap_or(0.0);
        for j in 0..p {
            let rj = r_vec.get(j).copied().unwrap_or(0.0);
            quad += ri * rj * mat_get(&corr_matrix, i, j);
        }
    }
    round_digits(quad.max(0.0).sqrt(), 3)
}

/// Computes Fractional Kelly (0.25x) × Inverse-Vol × Drawdown Throttle risk budget (% of equity).
///
/// Returns `(raw_kelly_fraction, sized_risk_pct)`. Whenever `raw_kelly_fraction <= 0.0`,
/// `sized_risk_pct` is strictly `0.0` (positive-edge requirement).
pub fn compute_fractional_kelly_risk_pct(
    p_tp: f64,
    r_win: f64,
    r_loss: f64,
    vol_ratio: Option<f64>,
    dd_throttle: f64,
    max_risk_pct: f64,
) -> (f64, f64) {
    if !p_tp.is_finite() || !r_win.is_finite() || !r_loss.is_finite() || r_win <= 1e-9 {
        return (0.0, 0.0);
    }
    let p = p_tp.clamp(0.0, 1.0);
    let q = 1.0 - p;
    let loss_abs = r_loss.abs().max(1e-6);
    let b = r_win / loss_abs;
    let raw_kelly = p - (q / b);
    if raw_kelly <= 0.0 {
        return (round_digits(raw_kelly, 4), 0.0);
    }
    let quarter_kelly_pct = (raw_kelly * 0.25) * 100.0;
    let inv_vol = vol_ratio
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(1.0, |vr| (1.0 / vr).clamp(0.4, 1.25));
    let throttle = dd_throttle.clamp(0.0, 1.0);
    let cap = max_risk_pct.clamp(0.0, 2.0);
    let sized = (quarter_kelly_pct * inv_vol * throttle).clamp(0.0, cap);
    (round_digits(raw_kelly, 4), round_digits(sized, 3))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn make_daily_bars(closes: &[f64]) -> Vec<Bar> {
        closes
            .iter()
            .enumerate()
            .map(|(i, &c)| Bar {
                time_ms: (i as i64) * 86_400_000,
                open: c * 0.995,
                high: c * 1.015,
                low: c * 0.985,
                close: c,
                volume: 1_000.0 + (i as f64) * 10.0,
            })
            .collect()
    }

    #[test]
    fn extended_returns_risk_computes_windows_sortino_calmar_and_split_warning() {
        let mut closes = Vec::with_capacity(140);
        let mut px = 100.0_f64;
        for i in 0..140 {
            let ret = match i % 7 {
                0 => 0.018,
                1 => -0.012,
                2 => 0.022,
                3 => -0.008,
                4 => 0.014,
                5 => -0.015,
                _ => 0.009,
            };
            if i > 0 {
                px *= 1.0 + ret;
            }
            closes.push(px);
        }
        let bars = make_daily_bars(&closes);
        let risk = compute_extended_returns_risk(&bars, 252.0, 4.0);

        assert_eq!(risk.bar_count, 140);
        assert_eq!(risk.return_count, 139);
        assert!(risk.return_5b_pct.is_some());
        assert!(risk.return_20b_pct.is_some());
        assert!(risk.return_60b_pct.is_some());
        assert!(risk.return_120b_pct.is_some());
        assert!(risk.annualized_return_pct.is_some());
        assert!(risk.volatility_pct.is_some_and(|v| v > 0.0));
        assert!(risk.volatility_20b_pct.is_some_and(|v| v > 0.0));
        assert!(risk.sharpe.is_some());
        assert!(risk.sortino.is_some());
        assert!(risk.calmar.is_some());
        assert!(risk.var_95_bar_pct.is_some());
        assert!(risk.cvar_95_bar_pct.unwrap() >= risk.var_95_bar_pct.unwrap() - 1e-9);
        assert!(!risk.split_like_warning);
        let dd = risk.max_drawdown.unwrap();
        assert!(dd.depth_pct > 0.0);
        assert!(dd.trough_time_ms > dd.peak_time_ms);

        // Verify split-like warning triggers on >= 45% single-bar drop
        let mut split_closes = closes;
        if let Some(slot) = split_closes.get_mut(70) {
            *slot *= 0.5;
        }
        let split_risk = compute_extended_returns_risk(&make_daily_bars(&split_closes), 252.0, 0.0);
        assert!(split_risk.split_like_warning);
    }

    #[test]
    fn beta_alpha_matches_exact_linear_relationship() {
        // Construct benchmark and asset where r_a = 1.5 * r_b + 0.001 (exact beta = 1.5, R^2 = 1.0)
        let mut bench_closes = vec![100.0_f64];
        let mut asset_closes = vec![100.0_f64];
        for i in 1..80 {
            let rb = ((i as f64) * 0.37).sin() * 0.02;
            let ra = 1.5 * rb + 0.001;
            bench_closes.push(bench_closes.last().unwrap() * (1.0 + rb));
            asset_closes.push(asset_closes.last().unwrap() * (1.0 + ra));
        }
        let rep = compute_beta_alpha(
            &make_daily_bars(&asset_closes),
            &make_daily_bars(&bench_closes),
            252.0,
            0.0,
        );
        assert_eq!(rep.observations, 79);
        assert!((rep.beta.unwrap() - 1.5).abs() < 1e-3);
        assert!(rep.beta_se.unwrap() < 1e-3);
        assert!((rep.correlation.unwrap() - 1.0).abs() < 1e-3);
        assert!((rep.r_squared.unwrap() - 1.0).abs() < 1e-3);
        // Annualized alpha = 0.001 * 252 * 100 = 25.2%
        assert!((rep.alpha_annual_pct.unwrap() - 25.2).abs() < 0.2);
    }

    #[test]
    fn correlation_matrix_handles_identical_opposite_and_constant_series() {
        let a = vec![10.0, 12.0, 11.0, 14.0, 16.0, 15.0];
        let b = vec![20.0, 24.0, 22.0, 28.0, 32.0, 30.0];
        let c = vec![30.0, 28.0, 29.0, 26.0, 24.0, 25.0];
        let flat = vec![5.0, 5.0, 5.0, 5.0, 5.0, 5.0];
        let rep = compute_correlation_matrix(
            &[
                ("A".to_owned(), a),
                ("B".to_owned(), b),
                ("C".to_owned(), c),
                ("FLAT".to_owned(), flat),
            ],
            false,
        );
        assert_eq!(rep.observations, 6);
        assert!((rep.matrix.first().and_then(|r| r.get(1)).and_then(|v| *v).unwrap() - 1.0).abs() < 1e-9);
        assert!((rep.matrix.first().and_then(|r| r.get(2)).and_then(|v| *v).unwrap() + 1.0).abs() < 1e-9);
        assert!(rep.matrix.first().and_then(|r| r.get(3)).and_then(|v| *v).is_none());
        assert!(rep.matrix.get(3).and_then(|r| r.get(3)).and_then(|v| *v).is_none());
    }

    #[test]
    fn indicators_history_computes_all_oscillators_slopes_and_crossings() {
        let mut closes = Vec::with_capacity(120);
        for i in 0..120 {
            let wave = ((i as f64) * 0.22).sin() * 12.0;
            let trend = (i as f64) * 0.25;
            closes.push(100.0 + trend + wave);
        }
        let bars = make_daily_bars(&closes);
        let hist = compute_indicators_history(&bars, 40);
        assert_eq!(hist.bar_count, 120);
        assert!(hist.roc_12.is_some());
        assert!(hist.bb_percent_b.is_some());
        assert!(hist.bb_bandwidth_pct.is_some_and(|v| v > 0.0));
        assert!(hist.stoch_k.is_some_and(|v| (0.0..=100.0).contains(&v)));
        assert!(hist.stoch_d.is_some_and(|v| (0.0..=100.0).contains(&v)));
        assert!(hist.zscore_75.is_some());
        assert!(hist.lines.len() >= 10);
        assert_eq!(hist.crossings.len(), 9);
        assert!(hist.crossings.iter().any(|c| c.total_in_window > 0));
    }

    #[test]
    fn portfolio_risk_and_optimizer_produce_valid_weights_and_risk_parity() {
        let mut s1 = vec![100.0];
        let mut s2 = vec![100.0];
        let mut s3 = vec![100.0];
        for i in 1..100 {
            let t = i as f64;
            let r1 = 0.0012 + (t * 0.31).sin() * 0.015;
            let r2 = 0.0008 + (t * 0.19).cos() * 0.030;
            let r3 = 0.0005 + (t * 0.47).sin() * 0.008;
            s1.push(s1.last().unwrap() * (1.0 + r1));
            s2.push(s2.last().unwrap() * (1.0 + r2));
            s3.push(s3.last().unwrap() * (1.0 + r3));
        }

        let pr = compute_portfolio_risk(
            &[
                ("A".to_owned(), 50.0, s1.clone()),
                ("B".to_owned(), 30.0, s2.clone()),
                ("C".to_owned(), 20.0, s3.clone()),
            ],
            252.0,
            2.0,
        );
        assert_eq!(pr.holdings.len(), 3);
        let w_sum: f64 = pr.holdings.iter().map(|h| h.weight).sum();
        assert!((w_sum - 1.0).abs() < 1e-3);
        let vs_sum: f64 = pr
            .holdings
            .iter()
            .filter_map(|h| h.variance_share_pct)
            .sum();
        assert!((vs_sum - 100.0).abs() < 0.2);
        assert!(pr.effective_n_by_weight > 1.0);
        assert!(pr.effective_n_by_risk.is_some());

        let series = vec![
            ("A".to_owned(), s1),
            ("B".to_owned(), s2),
            ("C".to_owned(), s3),
        ];

        // Minimum variance with cap 0.6
        let mv = optimize_portfolio(&series, "min_variance", 0.6, 252.0, 2.0);
        assert!(mv.error.is_none());
        let mv_sum: f64 = mv.weights.iter().map(|w| w.weight).sum();
        assert!((mv_sum - 1.0).abs() < 1e-4);
        assert!(mv.weights.iter().all(|w| w.weight <= 0.6001 && w.weight >= -1e-6));

        // Max Sharpe
        let ms = optimize_portfolio(&series, "max_sharpe", 0.7, 252.0, 2.0);
        assert!(ms.error.is_none());
        assert!(ms.sharpe.unwrap() >= mv.sharpe.unwrap() - 1e-3);

        // Risk parity -> all 3 risk shares must be ~33.33%
        let rp = optimize_portfolio(&series, "risk_parity", 1.0, 252.0, 2.0);
        assert!(rp.error.is_none());
        for w in &rp.weights {
            assert!((w.risk_share_pct.unwrap() - 33.33).abs() < 0.1);
        }
    }

    #[test]
    fn dcf_valuation_computes_wacc_equity_per_share_and_3x3_grid() {
        let input = DcfInput {
            flows: Vec::new(),
            base_fcf: Some(100.0),
            stages: vec![
                DcfStage {
                    years: 3,
                    growth_pct: 12.0,
                },
                DcfStage {
                    years: 2,
                    growth_pct: 6.0,
                },
            ],
            terminal_growth_pct: 2.5,
            discount_pct: None,
            wacc_input: Some(WaccInput {
                risk_free_pct: 4.0,
                beta: 1.1,
                equity_risk_premium_pct: 5.0,
                cost_of_debt_pct: 5.5,
                tax_rate_pct: 21.0,
                equity_value: 800.0,
                debt_value: 200.0,
            }),
            net_debt: 150.0,
            shares: Some(50.0),
            market_cap: Some(2_000.0),
            mid_year: false,
        };
        let rep = compute_dcf_valuation(&input).unwrap();
        assert!(rep.wacc.is_some());
        assert_eq!(rep.flows.len(), 5);
        assert!(rep.enterprise_value > rep.present_value_of_flows);
        assert!(rep.terminal_heavy_warning); // 5-year DCF typically > 75% terminal share
        assert!(rep.per_share.is_some_and(|p| p > 0.0));
        assert_eq!(rep.sensitivity_grid.discount_pcts.len(), 3);
        assert_eq!(rep.sensitivity_grid.growth_pcts.len(), 3);
        assert_eq!(rep.sensitivity_grid.equity_values.len(), 3);
        // Center cell matches equity value
        assert_eq!(
            rep.sensitivity_grid
                .equity_values
                .get(1)
                .and_then(|row| row.get(1))
                .copied()
                .flatten(),
            Some(rep.equity_value)
        );
    }

    #[test]
    fn eval_calc_expression_evaluates_math_stats_indexing_and_slicing() {
        let mut vars = BTreeMap::new();
        vars.insert(
            "closes".to_owned(),
            vec![100.0, 105.0, 102.0, 110.0, 120.0],
        );
        vars.insert("fee".to_owned(), vec![0.25]);

        assert!((eval_calc_expression("2 + 3 * 4 - 2^3", &vars).unwrap() - 6.0).abs() < 1e-9);
        assert!((eval_calc_expression("-2^2 + abs(-5)", &vars).unwrap() - 1.0).abs() < 1e-9);
        assert!((eval_calc_expression("closes[-1] - closes[0]", &vars).unwrap() - 20.0).abs() < 1e-9);
        assert!(
            (eval_calc_expression("pct_change(first(closes), last(closes))", &vars).unwrap() - 20.0)
                .abs()
                < 1e-9
        );
        assert!((eval_calc_expression("mean(closes[-2:])", &vars).unwrap() - 115.0).abs() < 1e-9);
        assert!((eval_calc_expression("median(closes)", &vars).unwrap() - 105.0).abs() < 1e-9);
        assert!(
            (eval_calc_expression("percentile(closes, 50)", &vars).unwrap() - 105.0).abs() < 1e-9
        );
        assert!((eval_calc_expression("count(closes[:3]) + fee", &vars).unwrap() - 3.25).abs() < 1e-9);
        assert!(eval_calc_expression("stdev(closes)", &vars).unwrap() > 0.0);
        assert!(eval_calc_expression("skew(closes)", &vars).unwrap().is_finite());
        assert!(eval_calc_expression("kurt(closes)", &vars).unwrap().is_finite());
        assert!(eval_calc_expression("1 / 0", &vars).is_err());
    }

    #[test]
    fn desk_position_size_regime_and_scenario_work_cleanly() {
        let sz = compute_position_size(100.0, 95.0, 115.0, 100_000.0, 1.0, 2.0);
        assert_eq!(sz.direction, "long");
        assert!((sz.stop_distance_pct - 5.0).abs() < 1e-6);
        assert!((sz.r_multiple - 3.0).abs() < 1e-6);
        assert!((sz.risk_budget_usd - 1_000.0).abs() < 1e-6);
        assert!((sz.units - 200.0).abs() < 1e-6);
        assert!((sz.notional_usd - 20_000.0).abs() < 1e-6);
        assert!((sz.margin_pct - 20.0).abs() < 1e-6);
        assert!(sz.heat_within_limit);
        assert!(sz.warnings.is_empty());

        let hot = compute_position_size(100.0, 95.0, 103.0, 100_000.0, 2.5, 5.0);
        assert!(!hot.heat_within_limit);
        assert!(!hot.warnings.is_empty());

        // Strong uptrend bars -> trending_bull
        let bull_closes: Vec<f64> = (0..90)
            .map(|i| 100.0 + (i as f64) * 1.2 + ((i as f64) * 0.4).sin() * 0.8)
            .collect();
        let bull_bars = make_daily_bars(&bull_closes);
        let reg = compute_regime_detection(&bull_bars, Some(1.5), Some(0.25));
        assert!(
            reg.regime == "trending_bull" || reg.regime == "exhaustion",
            "unexpected regime: {}",
            reg.regime
        );
        assert!((0.0..=100.0).contains(&reg.confidence));

        let ext = compute_extended_returns_risk(&bull_bars, 252.0, 4.0);
        let scen = compute_scenario_analysis(&bull_bars, &ext, 1.5, 2.5);
        assert!(scen.bull.target_price > scen.current_price);
        assert!(scen.bear.target_price < scen.current_price);
        // Honest structural R:R is capped at real resistance/support (NO tautological >= 2.5R inflation!).
        assert!(scen.r_multiple > 0.0 && scen.r_multiple.is_finite());
        assert!(!scen.pre_mortem_cause.is_empty());

        // Strong downtrend bars -> trending_bear or exhaustion
        let bear_closes: Vec<f64> = (0..90)
            .map(|i| 250.0 - (i as f64) * 1.4 + ((i as f64) * 0.4).sin() * 0.6)
            .collect();
        let bear_reg = compute_regime_detection(&make_daily_bars(&bear_closes), Some(2.0), Some(-0.25));
        assert!(
            bear_reg.regime == "trending_bear" || bear_reg.regime == "exhaustion",
            "unexpected bear regime: {}",
            bear_reg.regime
        );

        // Tight flat range bars -> range_compression
        let flat_closes: Vec<f64> = (0..90)
            .map(|i| 100.0 + ((i as f64) * 0.5).sin() * 0.15)
            .collect();
        let flat_bars: Vec<Bar> = flat_closes
            .iter()
            .enumerate()
            .map(|(i, &c)| Bar {
                time_ms: (i as i64) * 86_400_000,
                open: c,
                high: c + 0.1,
                low: c - 0.1,
                close: c,
                volume: 500.0,
            })
            .collect();
        let flat_reg = compute_regime_detection(&flat_bars, Some(1.0), Some(0.0));
        assert_eq!(flat_reg.regime, "range_compression");
    }

    #[test]
    fn sortino_divides_by_all_n_and_capped_simplex_and_dcf_edge_cases() {
        // 24 returns: 23 positive (+1%) and 1 negative (-2%) -> verify Sortino divides shortfall by all n=24
        let mut closes = vec![100.0_f64];
        for i in 0..24 {
            let r = if i == 10 { -0.02 } else { 0.01 };
            closes.push(closes.last().unwrap() * (1.0 + r));
        }
        let r0 = compute_extended_returns_risk(&make_daily_bars(&closes), 252.0, 0.0);
        let mean_r = (23.0 * 0.01 - 0.02) / 24.0;
        let dd_all_n = (((-0.02_f64).powi(2) / 24.0) * 252.0).sqrt();
        let expected_sortino = (mean_r * 252.0) / dd_all_n;
        assert!((r0.sortino.unwrap() - expected_sortino).abs() < 1e-2);

        // Higher risk-free rate strictly lowers Sharpe
        let r5 = compute_extended_returns_risk(&make_daily_bars(&closes), 252.0, 5.0);
        assert!(r5.sharpe.unwrap() < r0.sharpe.unwrap());

        // Capped simplex projection
        let proj = project_capped_simplex(&[0.9, 0.2, -0.3, 0.5], 0.4);
        let sum_p: f64 = proj.iter().sum();
        assert!((sum_p - 1.0).abs() < 1e-12);
        assert!(proj.iter().all(|&w| (-1e-12..=0.4 + 1e-12).contains(&w)));

        // Expression right-associative power, list literal, transcendental fns, error cases
        let vars = BTreeMap::new();
        assert!((eval_calc_expression("2^3^2", &vars).unwrap() - 512.0).abs() < 1e-9);
        assert!((eval_calc_expression("mean([10, 20, 30])", &vars).unwrap() - 20.0).abs() < 1e-9);
        assert!((eval_calc_expression("round(ln(exp(2.45678)), 2)", &vars).unwrap() - 2.46).abs() < 1e-9);
        assert!((eval_calc_expression("log(100) + sqrt(16)", &vars).unwrap() - 6.0).abs() < 1e-9);
        assert!(eval_calc_expression("unknown_fn(1)", &vars).is_err());
        assert!(eval_calc_expression("missing_var + 1", &vars).is_err());

        // DCF explicit flows + mid-year > end-of-year + invalid rate rejection
        let mut dcf_in = DcfInput {
            flows: vec![-20.0, 10.0, 40.0, 70.0, 100.0],
            base_fcf: None,
            stages: Vec::new(),
            terminal_growth_pct: 2.5,
            discount_pct: Some(10.0),
            wacc_input: None,
            net_debt: 50.0,
            shares: Some(10.0),
            market_cap: None,
            mid_year: false,
        };
        let end_year = compute_dcf_valuation(&dcf_in).unwrap();
        dcf_in.mid_year = true;
        let mid_year = compute_dcf_valuation(&dcf_in).unwrap();
        assert!(mid_year.present_value_of_flows > end_year.present_value_of_flows);

        dcf_in.terminal_growth_pct = 10.5;
        assert!(compute_dcf_valuation(&dcf_in).is_err());
    }

    #[test]
    fn intraday_annualization_scales_15m_vs_1d_for_crypto_and_equities() {
        // 1. Exact PPY scaling for 24/7 crypto vs regular-session equities
        assert!((periods_per_year_for_timeframe(86_400, true) - 365.0).abs() < 1e-9);
        assert!((periods_per_year_for_timeframe(3_600, true) - 8_760.0).abs() < 1e-9);
        assert!((periods_per_year_for_timeframe(900, true) - 35_040.0).abs() < 1e-9);
        assert!((periods_per_year_for_timeframe(60, true) - 525_600.0).abs() < 1e-9);

        assert!((periods_per_year_for_timeframe(86_400, false) - 252.0).abs() < 1e-9);
        assert!((periods_per_year_for_timeframe(3_600, false) - 1_638.0).abs() < 1e-9);
        assert!((periods_per_year_for_timeframe(900, false) - 6_552.0).abs() < 1e-9);
        assert!((periods_per_year_for_timeframe(60, false) - 98_280.0).abs() < 1e-9);

        // 2. Same per-bar return distribution on 15m vs 1d bars
        let mut closes = vec![100.0_f64];
        for i in 0..80 {
            let r = if i % 3 == 0 { -0.002 } else { 0.003 };
            closes.push(closes.last().unwrap() * (1.0 + r));
        }
        let make_bars_with_step = |step_ms: i64| -> Vec<Bar> {
            closes
                .iter()
                .enumerate()
                .map(|(i, &c)| Bar {
                    time_ms: 1_700_000_000_000 + (i as i64) * step_ms,
                    open: c,
                    high: c * 1.001,
                    low: c * 0.999,
                    close: c,
                    volume: 100.0,
                })
                .collect()
        };
        let bars_15m = make_bars_with_step(900_000);
        let bars_1d = make_bars_with_step(86_400_000);

        assert_eq!(infer_bar_interval_seconds(&bars_15m), Some(900));
        assert_eq!(infer_bar_interval_seconds(&bars_1d), Some(86_400));

        // Crypto 15m vs 1d: sqrt(35_040 / 365) = sqrt(96) ~= 9.797959
        let c15 = compute_extended_returns_risk_for_timeframe(&bars_15m, 900, true, 0.0);
        let c1d = compute_extended_returns_risk_for_timeframe(&bars_1d, 86_400, true, 0.0);
        assert!((c15.periods_per_year - 35_040.0).abs() < 1e-6);
        assert!((c1d.periods_per_year - 365.0).abs() < 1e-6);
        let crypto_vol_ratio = c15.volatility_pct.unwrap() / c1d.volatility_pct.unwrap();
        let expected_crypto_ratio = 96.0_f64.sqrt();
        assert!(
            (crypto_vol_ratio - expected_crypto_ratio).abs() < 0.02,
            "expected crypto 15m/1d vol ratio ~{expected_crypto_ratio:.4}, got {crypto_vol_ratio:.4}"
        );
        let crypto_sharpe_ratio = c15.sharpe.unwrap() / c1d.sharpe.unwrap();
        assert!(
            (crypto_sharpe_ratio - expected_crypto_ratio).abs() < 0.02,
            "expected crypto 15m/1d sharpe ratio ~{expected_crypto_ratio:.4}, got {crypto_sharpe_ratio:.4}"
        );

        // Equity 15m vs 1d: sqrt(6_552 / 252) = sqrt(26) ~= 5.099020
        let e15 = compute_extended_returns_risk_for_timeframe(&bars_15m, 900, false, 0.0);
        let e1d = compute_extended_returns_risk_for_timeframe(&bars_1d, 86_400, false, 0.0);
        assert!((e15.periods_per_year - 6_552.0).abs() < 1e-6);
        assert!((e1d.periods_per_year - 252.0).abs() < 1e-6);
        let eq_vol_ratio = e15.volatility_pct.unwrap() / e1d.volatility_pct.unwrap();
        let expected_eq_ratio = 26.0_f64.sqrt();
        assert!(
            (eq_vol_ratio - expected_eq_ratio).abs() < 0.02,
            "expected equity 15m/1d vol ratio ~{expected_eq_ratio:.4}, got {eq_vol_ratio:.4}"
        );

        // Auto-infer mode (periods_per_year <= 0.0) scales by timestamp spacing instead of hardcoding 252
        let auto_15 = compute_extended_returns_risk(&bars_15m, 0.0, 0.0);
        assert!((auto_15.periods_per_year - 6_552.0).abs() < 1e-6);
    }

    #[test]
    fn phase1_honest_structural_tp1_fx_stop_floor_wide_stop_veto_and_kelly_heat() {
        // 1. Honest structural TP1: cap at nearby overhead swing resistance BEFORE checking R:R!
        // Build bars with a clear swing peak at 105.0, pullback to 100.0, bounce right under 104.2
        // so overhead resistance (~105.0) is < 1.5R away — MUST NOT inflate bull target past 105.0!
        let mut closes = Vec::new();
        for i in 0..40 {
            closes.push(95.0 + (i as f64) * 0.15);
        }
        // Clear swing high peak around 105.0
        for &c in &[102.0, 103.5, 105.0, 103.8, 102.2, 100.5, 99.5, 100.8, 102.0, 103.0, 103.8, 104.0] {
            closes.push(c);
        }
        let capped_bars: Vec<Bar> = closes
            .iter()
            .enumerate()
            .map(|(i, &c)| Bar {
                time_ms: (i as i64) * 86_400_000,
                open: c,
                high: c + 0.6,
                low: c - 0.6,
                close: c,
                volume: 1_000.0,
            })
            .collect();
        let risk = compute_extended_returns_risk(&capped_bars, 252.0, 0.0);
        let scen = compute_scenario_analysis_detailed(
            &capped_bars,
            &risk,
            1.5,
            2.5,
            Some(2.0),
            Some("MeanRevertRange"),
        );
        assert!(
            scen.bull.target_price <= 105.65,
            "honest TP1 must cap at nearby structural resistance (~105.6), got {}",
            scen.bull.target_price
        );
        assert!(
            scen.r_multiple < 2.5,
            "tautological >=2.5R inflation must be gone when resistance is close, got {:.2}R",
            scen.r_multiple
        );

        // 2. FX small-ATR stop floor: EURUSD (~1.0850) with 8 bps bars MUST NOT use broken 0.6% floor (~0.0065)
        let fx_bars: Vec<Bar> = (0..60)
            .map(|i| {
                let c = 1.0850 + ((i as f64) * 0.25).sin() * 0.0006;
                Bar {
                    time_ms: (i as i64) * 900_000,
                    open: c - 0.0001,
                    high: c + 0.0004,
                    low: c - 0.0004,
                    close: c,
                    volume: 500.0,
                }
            })
            .collect();
        let fx_risk = compute_extended_returns_risk(&fx_bars, 35_040.0, 0.0);
        let fx_scen = compute_scenario_analysis_detailed(
            &fx_bars,
            &fx_risk,
            1.2,
            2.0,
            Some(1.0),
            Some("TrendUp"),
        );
        assert!(
            fx_scen.stop_distance < 0.0040,
            "FX stop must be ATR/spread-scaled, NEVER inflated to broken 0.6% (~0.0065); got {:.5}",
            fx_scen.stop_distance
        );
        assert!(fx_scen.stop_distance >= 0.5 * fx_scen.atr_14 - 1e-6);

        // 3. Wide-stop VETO flag (> 3.5 * ATR_14)
        let wide_scen = compute_scenario_analysis_detailed(
            &fx_bars,
            &fx_risk,
            4.5,
            2.0,
            Some(1.0),
            Some("HighVolChop"),
        );
        assert!(
            wide_scen.stop_too_wide || wide_scen.stop_atr_multiple <= 3.5,
            "stop_too_wide flag must track > 3.5x ATR stops consistently"
        );

        // 4. Ledoit-Wolf Correlated Portfolio Heat: highly correlated returns > negatively correlated
        let ret_a: Vec<f64> = (0..40)
            .map(|i| ((i as f64) * 0.37).sin() * 0.02 + 0.001)
            .collect();
        let ret_same: Vec<f64> = ret_a.iter().map(|r| r * 0.95 + 0.0005).collect();
        let ret_opp: Vec<f64> = ret_a.iter().map(|r| -r * 0.95 + 0.0005).collect();
        let heat_pos = correlated_portfolio_heat_pct(&[1.0, 1.0], &[ret_a.clone(), ret_same]);
        let heat_neg = correlated_portfolio_heat_pct(&[1.0, 1.0], &[ret_a, ret_opp]);
        assert!(
            heat_pos > heat_neg + 0.5,
            "correlated positions heat ({heat_pos:.3}%) must exceed hedged positions ({heat_neg:.3}%)"
        );

        // 5. Fractional Kelly (0.25x) strictly enforces positive-edge (f* <= 0 => 0.0% risk)
        let (neg_f, neg_risk) = compute_fractional_kelly_risk_pct(0.30, 1.5, 1.0, Some(1.0), 1.0, 1.5);
        assert!(neg_f < 0.0);
        assert_eq!(neg_risk, 0.0);
        let (pos_f, pos_risk) = compute_fractional_kelly_risk_pct(0.55, 2.0, 1.0, Some(1.0), 1.0, 1.5);
        assert!(pos_f > 0.0);
        assert!(pos_risk > 0.0 && pos_risk <= 1.5);
        let (_, throttled) = compute_fractional_kelly_risk_pct(0.55, 2.0, 1.0, Some(2.0), 0.5, 1.5);
        assert!(throttled <= pos_risk);
    }
}
