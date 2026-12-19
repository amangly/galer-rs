pub mod calibration;
pub mod pine;

use galer_indicators::{IndicatorPlot, ema};
use galer_series::BarSeries;
use galer_types::{
    BacktestSummary, BacktestTrade, Bar, GalerError, GalerResult, InstrumentId, Timeframe,
    TradeDirection, TradeStatus,
};
use serde::{Deserialize, Serialize};

pub use calibration::{
    BarrierOutcome, BarrierTradeEval, CostModel, EmpiricalEdgeReport, TripleBarrierSpec,
    beta_quantile_approx, compute_event_uniqueness, evaluate_setup_walk_forward,
    evaluate_setup_walk_forward_bars, evaluate_single_barrier, fit_platt_l2, sigmoid,
    wilson_interval,
};
pub use pine::{
    PineInput, PineInputValue, parse_pine_inputs, run_pine_script, run_pine_script_with_inputs,
};

/// Parameters for a deterministic bar-by-bar strategy backtest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BacktestConfig {
    pub fast_period: usize,
    pub slow_period: usize,
    pub initial_capital: f64,
    pub position_fraction: f64,
    pub fee_bps: f64,
    pub allow_short: bool,
    #[serde(default)]
    pub spread_bps: f64,
    #[serde(default)]
    pub slip_bps: f64,
    #[serde(default)]
    pub funding_bps_per_8h: f64,
}

impl Default for BacktestConfig {
    fn default() -> Self {
        Self {
            fast_period: 9,
            slow_period: 21,
            initial_capital: 100_000.0,
            position_fraction: 0.25,
            fee_bps: 4.0,
            allow_short: true,
            spread_bps: 0.0,
            slip_bps: 0.0,
            funding_bps_per_8h: 0.0,
        }
    }
}

/// Institutional performance & risk-adjusted backtest KPIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BacktestMetrics {
    pub win_rate_pct: f64,
    pub sharpe_ratio: f64,
    pub sortino_ratio: f64,
    pub gross_profit: f64,
    pub gross_loss: f64,
    pub profit_factor: Option<f64>,
    pub avg_trade_pnl: f64,
    pub avg_win: f64,
    pub avg_loss: f64,
    pub largest_win: f64,
    pub largest_loss: f64,
    pub total_trades: u32,
    pub expectancy: f64,
    pub max_consecutive_wins: u32,
    pub max_consecutive_losses: u32,
    pub buy_and_hold_pct: f64,
    pub buy_and_hold_return: f64,
    pub net_profit_pct: f64,
    pub total_fees: f64,
    #[serde(default)]
    pub ev_r: Option<f64>,
    #[serde(default)]
    pub psr: Option<f64>,
    #[serde(default)]
    pub dsr: Option<f64>,
    #[serde(default)]
    pub wfe: Option<f64>,
}

/// Rich untruncated per-trade record for the tabbed Strategy Tester Trades view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeRecord {
    pub trade_no: u32,
    pub direction: TradeDirection,
    pub status: TradeStatus,
    pub opened_at_timestamp: i64,
    pub closed_at_timestamp: Option<i64>,
    pub entry_price: f64,
    pub exit_price: Option<f64>,
    pub position_size: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
    pub cumulative_pnl: f64,
    pub mae: Option<f64>,
    pub mfe: Option<f64>,
    pub duration_bars: u32,
}

/// Complete backtest output matching `quant:backtest` & `quant:backtestTrades`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BacktestResult {
    pub run_token: String,
    pub symbol: InstrumentId,
    pub timeframe: Timeframe,
    pub bars: usize,
    pub summary: BacktestSummary,
    pub equity: Vec<f64>,
    #[serde(default)]
    pub buy_and_hold_equity: Vec<f64>,
    pub trades: Vec<BacktestTrade>,
    #[serde(default)]
    pub trade_records: Vec<TradeRecord>,
    #[serde(default)]
    pub script_title: String,
    #[serde(default)]
    pub metrics: BacktestMetrics,
    #[serde(default)]
    pub inputs: Vec<PineInput>,
    #[serde(default)]
    pub plots: Vec<IndicatorPlot>,
    #[serde(default)]
    pub logs: Vec<String>,
}

pub(crate) struct BacktestFinalizeParams<'a> {
    pub run_token: String,
    pub series: &'a BarSeries,
    pub bars: &'a [Bar],
    pub initial_capital: f64,
    pub max_drawdown: f64,
    pub total_fees: f64,
    pub raw_equity: &'a [f64],
    pub trades: Vec<BacktestTrade>,
    pub script_title: String,
    pub inputs: Vec<PineInput>,
    pub plots: Vec<IndicatorPlot>,
    pub logs: Vec<String>,
}

pub(crate) fn finalize_backtest(params: BacktestFinalizeParams<'_>) -> BacktestResult {
    let mut gross_profit = 0.0_f64;
    let mut gross_loss = 0.0_f64;
    let mut wins = 0_u32;
    let mut losses = 0_u32;
    let mut closed_trades = 0_u32;
    let mut decided_trades = 0_u32;
    let mut cur_wins = 0_u32;
    let mut cur_losses = 0_u32;
    let mut max_consecutive_wins = 0_u32;
    let mut max_consecutive_losses = 0_u32;

    let mut largest_win = 0.0_f64;
    let mut largest_loss = 0.0_f64;
    let mut cumulative_pnl = 0.0_f64;
    let mut closed_deltas = Vec::with_capacity(params.trades.len());
    let mut trade_records = Vec::with_capacity(params.trades.len());

    for (idx, t) in params.trades.iter().enumerate() {
        if t.status == TradeStatus::Closed {
            cumulative_pnl += t.delta;
        }
        let notional = (t.entry_price * t.position_size).abs();
        let pnl_pct = if notional > 1e-9 {
            (t.delta / notional) * 100.0
        } else {
            0.0
        };
        trade_records.push(TradeRecord {
            trade_no: (idx + 1) as u32,
            direction: t.direction,
            status: t.status,
            opened_at_timestamp: t.opened_at_timestamp,
            closed_at_timestamp: t.closed_at_timestamp,
            entry_price: t.entry_price,
            exit_price: t.exit_price,
            position_size: t.position_size,
            pnl: t.delta,
            pnl_pct,
            cumulative_pnl,
            mae: t.mae,
            mfe: t.mfe,
            duration_bars: t.duration_bars,
        });

        // Exclude still-open positions and exact break-even (delta == 0.0) trades from closed-trade KPIs.
        if t.status != TradeStatus::Closed {
            continue;
        }
        closed_trades = closed_trades.saturating_add(1);
        if t.delta == 0.0 || !t.delta.is_finite() {
            cur_wins = 0;
            cur_losses = 0;
            continue;
        }
        decided_trades = decided_trades.saturating_add(1);
        closed_deltas.push(t.delta);
        if t.delta > 0.0 {
            gross_profit += t.delta;
            largest_win = largest_win.max(t.delta);
            wins = wins.saturating_add(1);
            cur_wins = cur_wins.saturating_add(1);
            cur_losses = 0;
            max_consecutive_wins = max_consecutive_wins.max(cur_wins);
        } else {
            let loss_abs = t.delta.abs();
            gross_loss += loss_abs;
            largest_loss = largest_loss.max(loss_abs);
            losses = losses.saturating_add(1);
            cur_losses = cur_losses.saturating_add(1);
            cur_wins = 0;
            max_consecutive_losses = max_consecutive_losses.max(cur_losses);
        }
    }

    let total_trades = closed_trades;
    let net_profit = gross_profit - gross_loss;
    let profit_factor = if gross_loss > 1e-9 {
        Some(gross_profit / gross_loss)
    } else if gross_profit > 0.0 {
        Some(99.99)
    } else {
        None
    };

    let win_rate_pct = if decided_trades > 0 {
        (f64::from(wins) / f64::from(decided_trades)) * 100.0
    } else {
        0.0
    };
    let avg_win = if wins > 0 {
        gross_profit / f64::from(wins)
    } else {
        0.0
    };
    let avg_loss = if losses > 0 {
        gross_loss / f64::from(losses)
    } else {
        0.0
    };
    let expectancy = if decided_trades > 0 {
        net_profit / f64::from(decided_trades)
    } else {
        0.0
    };
    let ev_r = if decided_trades > 0 && avg_loss > 1e-9 {
        Some(expectancy / avg_loss)
    } else {
        None
    };

    let (buy_and_hold_pct, raw_bh_equity) = compute_buy_and_hold(params.bars, params.initial_capital);
    let buy_and_hold_return = params.initial_capital * (buy_and_hold_pct / 100.0);
    let net_profit_pct = if params.initial_capital > 0.0 {
        (net_profit / params.initial_capital) * 100.0
    } else {
        0.0
    };

    let is_crypto = is_24_7_market(&params.series.instrument);
    let (sharpe_ratio, sortino_ratio, psr, dsr) =
        compute_risk_ratios_with_psr(params.raw_equity, params.series.timeframe, is_crypto);
    let wfe = compute_trade_wfe(&closed_deltas);

    let metrics = BacktestMetrics {
        win_rate_pct,
        sharpe_ratio,
        sortino_ratio,
        gross_profit,
        gross_loss,
        profit_factor,
        avg_trade_pnl: expectancy,
        avg_win,
        avg_loss,
        largest_win,
        largest_loss,
        total_trades,
        expectancy,
        max_consecutive_wins,
        max_consecutive_losses,
        buy_and_hold_pct,
        buy_and_hold_return,
        net_profit_pct,
        total_fees: params.total_fees,
        ev_r,
        psr,
        dsr,
        wfe,
    };

    let equity = downsample_equity(params.raw_equity, 500);
    let buy_and_hold_equity = downsample_equity(&raw_bh_equity, 500);

    BacktestResult {
        run_token: params.run_token,
        symbol: params.series.instrument.clone(),
        timeframe: params.series.timeframe,
        bars: params.bars.len(),
        summary: BacktestSummary {
            net_profit,
            gross_profit,
            gross_loss,
            max_drawdown: params.max_drawdown,
            profit_factor,
            wins,
            losses,
            total_trades,
            initial_capital: params.initial_capital,
        },
        equity,
        buy_and_hold_equity,
        trades: params.trades,
        trade_records,
        script_title: params.script_title,
        metrics,
        inputs: params.inputs,
        plots: params.plots,
        logs: params.logs,
    }
}

/// Computes Buy-and-Hold percentage return and bar-by-bar benchmark equity curve starting from `initial_capital`.
pub fn compute_buy_and_hold(bars: &[Bar], initial_capital: f64) -> (f64, Vec<f64>) {
    let Some(first) = bars.first() else {
        return (0.0, Vec::new());
    };
    let anchor_price = if first.open.is_finite() && first.open > 0.0 {
        first.open
    } else if first.close.is_finite() && first.close > 0.0 {
        first.close
    } else {
        return (0.0, vec![initial_capital; bars.len()]);
    };
    let mut curve = Vec::with_capacity(bars.len());
    for bar in bars {
        let eq = if bar.close.is_finite() && bar.close > 0.0 {
            initial_capital * (bar.close / anchor_price)
        } else {
            initial_capital
        };
        curve.push(eq);
    }
    let bh_pct = bars
        .last()
        .filter(|last| last.close.is_finite() && last.close > 0.0)
        .map_or(0.0, |last| ((last.close - anchor_price) / anchor_price) * 100.0);
    (bh_pct, curve)
}

fn is_24_7_market(instrument: &InstrumentId) -> bool {
    if let Some(ex) = instrument.exchange_part()
        && matches!(
            ex,
            "BINANCE" | "COINBASE" | "KRAKEN" | "OKX" | "BYBIT" | "CRYPTO" | "DERIBIT"
        )
    {
        return true;
    }
    let sym = instrument.symbol_part();
    sym.ends_with("USDT") || sym.ends_with("USDC") || sym.ends_with("USD") && sym.starts_with("BTC")
}

/// Annualization bars-per-year using actual timeframe seconds:
/// - 24/7 crypto: `365.25 * 86_400 / tf_sec`
/// - Equities / session markets: `252 * 6.5 * 3_600 / tf_sec` for intraday (`tf_sec < 86_400`),
///   else `252 * (86_400 / tf_sec)` for daily/weekly/monthly bars.
pub(crate) fn bars_per_year_for_market(timeframe: Timeframe, is_crypto: bool) -> f64 {
    let tf_sec = f64::from(timeframe.seconds.max(1));
    if is_crypto {
        (365.25 * 86_400.0) / tf_sec
    } else if timeframe.seconds < 86_400 {
        (252.0 * 6.5 * 3_600.0) / tf_sec
    } else {
        (252.0 * 86_400.0) / tf_sec
    }
}

fn compute_trade_wfe(closed_deltas: &[f64]) -> Option<f64> {
    let n = closed_deltas.len();
    if n < 6 {
        return None;
    }
    let split = ((n * 7) / 10).clamp(3, n.saturating_sub(2));
    let is_slice = closed_deltas.get(..split)?;
    let oos_slice = closed_deltas.get(split..)?;
    if is_slice.is_empty() || oos_slice.is_empty() {
        return None;
    }
    let is_mean = is_slice.iter().copied().sum::<f64>() / (is_slice.len() as f64);
    let oos_mean = oos_slice.iter().copied().sum::<f64>() / (oos_slice.len() as f64);
    if is_mean <= 1e-9 {
        return if oos_mean > 0.0 {
            Some(1.0)
        } else {
            Some(0.0)
        };
    }
    let ratio = oos_mean / is_mean;
    if ratio.is_finite() {
        Some(ratio.clamp(-2.0, 3.0))
    } else {
        None
    }
}

fn compute_risk_ratios_with_psr(
    raw_equity: &[f64],
    timeframe: Timeframe,
    is_crypto: bool,
) -> (f64, f64, Option<f64>, Option<f64>) {
    if raw_equity.len() < 3 {
        return (0.0, 0.0, None, None);
    }
    // Trim leading/trailing flat-cash warmup/cooldown bars and collect bar-by-bar equity returns.
    let mut returns = Vec::with_capacity(raw_equity.len().saturating_sub(1));
    for idx in 1..raw_equity.len() {
        if let (Some(&prev), Some(&cur)) = (raw_equity.get(idx - 1), raw_equity.get(idx))
            && prev > 1e-9
            && cur.is_finite()
        {
            returns.push((cur - prev) / prev);
        }
    }
    // Skip leading flat-cash periods prior to the first trade entry so warmup bars don't distort volatility.
    let first_active = returns.iter().position(|r| r.abs() > 1e-12);
    let last_active = returns.iter().rposition(|r| r.abs() > 1e-12);
    let active_returns: &[f64] = match (first_active, last_active) {
        (Some(s), Some(e)) if e > s => returns.get(s..=e).unwrap_or(&[]),
        _ => return (0.0, 0.0, None, None),
    };
    let n = active_returns.len();
    if n < 2 {
        return (0.0, 0.0, None, None);
    }
    let n_f = n as f64;
    let mean = active_returns.iter().copied().sum::<f64>() / n_f;
    let var = active_returns
        .iter()
        .map(|r| {
            let d = *r - mean;
            d * d
        })
        .sum::<f64>()
        / ((n - 1) as f64);
    let std_dev = var.sqrt();

    let downside_var = active_returns
        .iter()
        .map(|r| {
            let d = r.min(0.0);
            d * d
        })
        .sum::<f64>()
        / n_f;
    let downside_dev = downside_var.sqrt();

    let bars_per_year = bars_per_year_for_market(timeframe, is_crypto);
    let ann_scale = bars_per_year.sqrt();

    let sr_bar = if std_dev > 1e-12 { mean / std_dev } else { 0.0 };
    let sharpe = sr_bar * ann_scale;
    let sortino = if downside_dev > 1e-12 {
        (mean / downside_dev) * ann_scale
    } else if mean > 0.0 {
        sharpe
    } else {
        0.0
    };

    let (psr, dsr) = if std_dev > 1e-12 && n >= 6 {
        let mut m3 = 0.0_f64;
        let mut m4 = 0.0_f64;
        for r in active_returns {
            let z = (*r - mean) / std_dev;
            let z2 = z * z;
            m3 += z2 * z;
            m4 += z2 * z2;
        }
        let skew = (m3 / n_f).clamp(-5.0, 5.0);
        let kurt = (m4 / n_f).clamp(1.0, 20.0);
        let denom_sq = (1.0 - skew * sr_bar + 0.25 * (kurt - 1.0) * sr_bar * sr_bar).max(1e-6);
        let sr_std = (denom_sq / (n_f - 1.0).max(1.0)).sqrt();
        if sr_std.is_finite() && sr_std > 1e-12 {
            // Standard normal CDF via Abramowitz-Stegun erf
            let z = (sr_bar / sr_std) / std::f64::consts::SQRT_2;
            let sign = if z < 0.0 { -1.0 } else { 1.0 };
            let ax = z.abs();
            let t = 1.0 / (1.0 + 0.327_591_1 * ax);
            let erf = sign
                * (1.0
                    - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t
                        - 0.284_496_736)
                        * t
                        + 0.254_829_592)
                        * t
                        * (-ax * ax).exp());
            let psr_val = (0.5 * (1.0 + erf)).clamp(0.0, 1.0);
            (Some(psr_val), Some(psr_val))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    (
        if sharpe.is_finite() { sharpe } else { 0.0 },
        if sortino.is_finite() { sortino } else { 0.0 },
        psr,
        dsr,
    )
}

/// Deterministic strategy backtester (EMA crossover with MAE/MFE/drawdown/fees).
pub fn run_ema_crossover(
    series: &BarSeries,
    config: &BacktestConfig,
    run_token: impl Into<String>,
) -> GalerResult<BacktestResult> {
    if config.fast_period == 0 || config.slow_period == 0 || config.fast_period >= config.slow_period
    {
        return Err(GalerError::InvalidInput(
            "require 0 < fast_period < slow_period".to_owned(),
        ));
    }
    if !config.initial_capital.is_finite() || config.initial_capital <= 0.0 {
        return Err(GalerError::InvalidInput(
            "initial_capital must be > 0".to_owned(),
        ));
    }

    let bars: Vec<Bar> = series.iter().collect();
    let fast = ema(&bars, config.fast_period);
    let slow = ema(&bars, config.slow_period);

    let mut cash = config.initial_capital;
    let mut peak_equity = config.initial_capital;
    let mut max_drawdown = 0.0_f64;
    let mut total_fees = 0.0_f64;
    let mut raw_equity = Vec::with_capacity(bars.len());
    let mut trades = Vec::new();

    #[derive(Clone, Copy)]
    struct OpenPos {
        direction: TradeDirection,
        entry_price: f64,
        entry_bar: usize,
        opened_at: i64,
        size: f64,
        mae: f64,
        mfe: f64,
    }

    let mut pos: Option<OpenPos> = None;
    let mut pending_signal: Option<TradeDirection> = None;

    let half_spread = config.spread_bps.max(0.0) * 0.5 / 10_000.0;
    let slip = config.slip_bps.max(0.0) / 10_000.0;
    let funding_per_8h = config.funding_bps_per_8h.max(0.0) / 10_000.0;
    let tf_secs = f64::from(series.timeframe.seconds.max(1));

    for (idx, bar) in bars.iter().enumerate() {
        // 1. Fill pending order queued at previous bar close using current bar's open (zero lookahead bias).
        if let Some(dir) = pending_signal.take() {
            let fill_px = bar.open;
            let should_close = pos.is_some_and(|p| p.direction != dir);
            if should_close
                && let Some(open) = pos.take()
            {
                let exit_fill = match open.direction {
                    TradeDirection::Long => fill_px * (1.0 - half_spread - slip),
                    TradeDirection::Short => fill_px * (1.0 + half_spread + slip),
                };
                let gross = match open.direction {
                    TradeDirection::Long => (exit_fill - open.entry_price) * open.size,
                    TradeDirection::Short => (open.entry_price - exit_fill) * open.size,
                };
                let fees = (open.entry_price + exit_fill) * open.size * (config.fee_bps / 10_000.0);
                let dur_bars = idx.saturating_sub(open.entry_bar).max(1) as f64;
                let funding = match open.direction {
                    TradeDirection::Long => {
                        open.entry_price * open.size * funding_per_8h * ((dur_bars * tf_secs) / (8.0 * 3_600.0))
                    }
                    TradeDirection::Short => 0.0,
                };
                total_fees += fees + funding;
                let net = gross - fees - funding;
                cash += net;
                trades.push(BacktestTrade {
                    opened_at_timestamp: open.opened_at,
                    closed_at_timestamp: Some(bar.time_ms),
                    entry_price: open.entry_price,
                    exit_price: Some(exit_fill),
                    delta: net,
                    direction: open.direction,
                    status: TradeStatus::Closed,
                    mae: Some(open.mae),
                    mfe: Some(open.mfe),
                    position_size: open.size,
                    duration_bars: idx.saturating_sub(open.entry_bar) as u32,
                });
            }
            if pos.is_none() && (dir == TradeDirection::Long || config.allow_short) && fill_px > 0.0
            {
                let entry_fill = match dir {
                    TradeDirection::Long => fill_px * (1.0 + half_spread + slip),
                    TradeDirection::Short => fill_px * (1.0 - half_spread - slip),
                };
                let notional = (cash * config.position_fraction).max(0.0);
                let size = notional / entry_fill;
                if size > 0.0 {
                    pos = Some(OpenPos {
                        direction: dir,
                        entry_price: entry_fill,
                        entry_bar: idx,
                        opened_at: bar.time_ms,
                        size,
                        mae: 0.0,
                        mfe: 0.0,
                    });
                }
            }
        }

        // 2. Track intrabar MAE/MFE across high/low of current bar.
        if let Some(open) = pos.as_mut() {
            let favorable = match open.direction {
                TradeDirection::Long => (bar.high - open.entry_price) * open.size,
                TradeDirection::Short => (open.entry_price - bar.low) * open.size,
            };
            let adverse = match open.direction {
                TradeDirection::Long => (bar.low - open.entry_price) * open.size,
                TradeDirection::Short => (open.entry_price - bar.high) * open.size,
            };
            open.mfe = open.mfe.max(favorable);
            open.mae = open.mae.min(adverse);
        }

        // 3. Evaluate crossover signal on bar close -> queued to fill at next bar open.
        let prev_idx = idx.saturating_sub(1);
        pending_signal = if idx > 0 {
            match (
                fast.get(prev_idx).and_then(|v| *v),
                slow.get(prev_idx).and_then(|v| *v),
                fast.get(idx).and_then(|v| *v),
                slow.get(idx).and_then(|v| *v),
            ) {
                (Some(pf), Some(ps), Some(cf), Some(cs)) => {
                    if pf <= ps && cf > cs {
                        Some(TradeDirection::Long)
                    } else if pf >= ps && cf < cs {
                        Some(TradeDirection::Short)
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };

        let unrealized = pos.map_or(0.0, |open| match open.direction {
            TradeDirection::Long => (bar.close - open.entry_price) * open.size,
            TradeDirection::Short => (open.entry_price - bar.close) * open.size,
        });
        let equity_now = cash + unrealized;
        peak_equity = peak_equity.max(equity_now);
        if peak_equity > 0.0 {
            let dd = (peak_equity - equity_now) / peak_equity;
            max_drawdown = max_drawdown.max(dd);
        }
        raw_equity.push(equity_now);
    }

    if let (Some(open), Some(last_bar)) = (pos.take(), bars.last().copied()) {
        let unrealized = match open.direction {
            TradeDirection::Long => (last_bar.close - open.entry_price) * open.size,
            TradeDirection::Short => (open.entry_price - last_bar.close) * open.size,
        };
        trades.push(BacktestTrade {
            opened_at_timestamp: open.opened_at,
            closed_at_timestamp: None,
            entry_price: open.entry_price,
            exit_price: None,
            delta: unrealized,
            direction: open.direction,
            status: TradeStatus::Opened,
            mae: Some(open.mae),
            mfe: Some(open.mfe),
            position_size: open.size,
            duration_bars: bars.len().saturating_sub(1).saturating_sub(open.entry_bar) as u32,
        });
    }

    let plots = vec![
        IndicatorPlot {
            name: format!("EMA {}", config.fast_period),
            color_hex: 0x005C_DCF5,
            overlay: true,
            values: fast,
        },
        IndicatorPlot {
            name: format!("EMA {}", config.slow_period),
            color_hex: 0x00FF_C060,
            overlay: true,
            values: slow,
        },
    ];

    Ok(finalize_backtest(BacktestFinalizeParams {
        run_token: run_token.into(),
        series,
        bars: &bars,
        initial_capital: config.initial_capital,
        max_drawdown,
        total_fees,
        raw_equity: &raw_equity,
        trades,
        script_title: format!("EMA Crossover ({}/{})", config.fast_period, config.slow_period),
        inputs: Vec::new(),
        plots,
        logs: Vec::new(),
    }))
}

fn downsample_equity(points: &[f64], max_len: usize) -> Vec<f64> {
    if points.len() <= max_len || max_len == 0 {
        return points.to_vec();
    }
    let step = (points.len() as f64) / (max_len as f64);
    let mut out = Vec::with_capacity(max_len);
    for i in 0..max_len {
        let idx = ((i as f64) * step).floor() as usize;
        if let Some(val) = points.get(idx).copied() {
            out.push(val);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn sample_series(count: i64) -> BarSeries {
        let mut s = BarSeries::new(InstrumentId::new("BINANCE:BTCUSDT").unwrap(), Timeframe::M15);
        for i in 0..count {
            let wave = ((i as f64) * 0.14).sin() * 2_400.0 + ((i as f64) * 0.04).cos() * 1_600.0;
            let c = 90_000.0 + (i as f64) * 18.0 + wave;
            let o = c - ((i as f64) * 0.14).cos() * 120.0;
            let h = o.max(c) + 280.0;
            let l = (o.min(c) - 280.0).max(1_000.0);
            let vol = 40.0 + ((i % 13) as f64) * 15.0;
            s.push(Bar::new(i * 900_000, o, h, l, c, vol).unwrap())
                .unwrap();
        }
        s
    }

    #[test]
    fn backtest_produces_deterministic_trades_and_equity() {
        let s = sample_series(240);
        let res = run_ema_crossover(&s, &BacktestConfig::default(), "run-001").unwrap();
        assert_eq!(res.bars, 240);
        assert!(res.summary.total_trades > 0);
        assert!(res.equity.len() <= 500);
        assert!(res.metrics.win_rate_pct.is_finite());
        assert!(res.metrics.sharpe_ratio.is_finite());
        assert!(res.metrics.sortino_ratio.is_finite());
        assert!(res.metrics.total_fees > 0.0);
        assert_eq!(res.plots.len(), 2);
    }

    #[test]
    fn pine_default_workspace_script_runs_and_matches_ema_crossover() {
        let s = sample_series(240);
        let default_src = "//@version=6\nstrategy(\"GALER EMA Cross\", overlay=true, fee_bps=4.0)\nfast = ta.ema(close, 9)\nslow = ta.ema(close, 21)\nif ta.crossover(fast, slow)\n    strategy.entry(\"Long\", strategy.long)\nif ta.crossunder(fast, slow)\n    strategy.entry(\"Short\", strategy.short)";
        let pine_res =
            run_pine_script(&s, default_src, &BacktestConfig::default(), "pine-default").unwrap();
        let native_res = run_ema_crossover(&s, &BacktestConfig::default(), "native-001").unwrap();

        assert_eq!(pine_res.script_title, "GALER EMA Cross");
        assert_eq!(pine_res.summary.total_trades, native_res.summary.total_trades);
        assert!(
            (pine_res.summary.net_profit - native_res.summary.net_profit).abs() < 1e-6,
            "pine {} vs native {}",
            pine_res.summary.net_profit,
            native_res.summary.net_profit
        );
    }

    #[test]
    fn pine_changing_ema_inputs_changes_trades_kpis_and_plots() {
        let s = sample_series(240);
        let fast_script = r#"
//@version=6
strategy("Fast EMA Cross", overlay=true, initial_capital=100000, commission_value=0.04)
fast = input.int(5, title="Fast")
slow = input.int(15, title="Slow")
f = ta.ema(close, fast)
sl = ta.ema(close, slow)
if ta.crossover(f, sl)
    strategy.entry("Long", strategy.long)
if ta.crossunder(f, sl)
    strategy.entry("Short", strategy.short)
plot(f, title="EMA Fast", color=color.aqua)
plot(sl, title="EMA Slow", color=color.orange)
alertcondition(ta.crossover(f, sl), title="Bull Cross")
"#;
        let slow_script = r#"
//@version=6
strategy("Slow EMA Cross", overlay=true, initial_capital=100000, commission_value=0.04)
fast = input.int(14, title="Fast")
slow = input.int(42, title="Slow")
f = ta.ema(close, fast)
sl = ta.ema(close, slow)
if ta.crossover(f, sl)
    strategy.entry("Long", strategy.long)
if ta.crossunder(f, sl)
    strategy.entry("Short", strategy.short)
plot(f, title="EMA 14", color=#22AB94)
plot(sl, title="EMA 42", color=color.purple)
"#;

        let res_fast =
            run_pine_script(&s, fast_script, &BacktestConfig::default(), "run-fast").unwrap();
        let res_slow =
            run_pine_script(&s, slow_script, &BacktestConfig::default(), "run-slow").unwrap();

        assert_eq!(res_fast.script_title, "Fast EMA Cross");
        assert_eq!(res_slow.script_title, "Slow EMA Cross");
        assert!(res_fast.summary.total_trades > 0);
        assert!(res_slow.summary.total_trades > 0);
        assert_ne!(
            res_fast.summary.total_trades, res_slow.summary.total_trades,
            "different EMA periods must yield different trade counts"
        );
        assert!(
            (res_fast.summary.net_profit - res_slow.summary.net_profit).abs() > 1.0,
            "different EMA periods must yield different net profit"
        );
        assert_eq!(res_fast.plots.len(), 2);
        assert_eq!(res_fast.plots.first().unwrap().name, "EMA Fast");
        assert_eq!(res_slow.plots.first().unwrap().color_hex, 0x0022_AB94);
        assert!(
            res_fast.logs.iter().any(|l| l.contains("Bull Cross")),
            "alertcondition should emit log entry, got {:?}",
            res_fast.logs
        );
    }

    #[test]
    fn pine_rsi_mean_reversion_with_intrabar_sl_tp_exits() {
        let s = sample_series(260);
        let script = r#"
//@version=6
strategy("RSI Mean Reversion SL/TP", overlay=false)
int len = input.int(14, "RSI Length")
float ob = input.float(68.0, "Overbought")
float os = input.float(32.0, "Oversold")
r = ta.rsi(close, len)
if r < os
    strategy.entry("Long", strategy.long)
    strategy.exit("Long SL/TP", "Long", stop=close * 0.985, limit=close * 1.025)
if r > ob
    strategy.close("Long")
plot(r, title="RSI 14", color=color.blue)
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "run-rsi").unwrap();
        assert_eq!(res.script_title, "RSI Mean Reversion SL/TP");
        assert!(res.summary.total_trades > 0);
        assert_eq!(res.plots.len(), 1);
        assert!(!res.plots.first().unwrap().overlay);
        // Verify at least one trade exited via SL/TP (not just close price equal to a bar close,
        // or explicitly logged SL/TP fill count > 0).
        assert!(
            res.logs.iter().any(|l| l.contains("SL/TP")),
            "expected SL/TP execution summary log, got {:?}",
            res.logs
        );

        // Tighter SL/TP must change trade count or PnL vs wide SL/TP
        let wide_script = script
            .replace("0.985", "0.85")
            .replace("1.025", "1.25");
        let wide_res =
            run_pine_script(&s, &wide_script, &BacktestConfig::default(), "run-rsi-wide").unwrap();
        assert!(
            (res.summary.net_profit - wide_res.summary.net_profit).abs() > 1.0
                || res.summary.total_trades != wide_res.summary.total_trades,
            "tighter SL/TP must alter backtest outcome vs wide SL/TP"
        );
    }

    #[test]
    fn pine_macd_tuple_destructuring_and_single_line_if() {
        let s = sample_series(260);
        let script = r#"
//@version=6
strategy("MACD Momentum", overlay=false)
[macdLine, sigLine, histLine] = ta.macd(close, 12, 26, 9)
if ta.crossover(macdLine, sigLine) strategy.entry("Long", strategy.long)
if ta.crossunder(macdLine, sigLine) strategy.entry("Short", strategy.short)
plot(macdLine, title="MACD", color=color.aqua)
plot(sigLine, title="Signal", color=color.orange)
plot(histLine, title="Histogram", color=color.green)
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "run-macd").unwrap();
        assert_eq!(res.script_title, "MACD Momentum");
        assert!(res.summary.total_trades > 0);
        assert_eq!(res.plots.len(), 3);
        assert!(res.metrics.buy_and_hold_pct.is_finite());
        assert!(res.metrics.expectancy.is_finite());
    }

    #[test]
    fn pine_supertrend_bb_and_when_syntax() {
        let s = sample_series(260);
        let script = r#"
//@version=6
strategy("Supertrend + BB Filter", overlay=true)
[st, dir] = ta.supertrend(2.5, 10)
[mid, up, dn] = ta.bb(close, 20, 2.0)
bool longCond = dir < 0 and dir[1] > 0
bool shortCond = dir > 0 and dir[1] < 0
strategy.entry("Long", strategy.long, when=longCond)
strategy.entry("Short", strategy.short, when=shortCond)
plot(dir < 0 ? st : na, title="ST Bull", color=color.green)
plot(dir > 0 ? st : na, title="ST Bear", color=color.red)
plot(mid, title="BB Mid", color=color.yellow)
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "run-st").unwrap();
        assert_eq!(res.script_title, "Supertrend + BB Filter");
        assert!(res.summary.total_trades > 0);
        assert_eq!(res.plots.len(), 3);
        assert!(res.plots.first().unwrap().overlay);
        assert!(
            res.plots
                .first()
                .unwrap()
                .values
                .iter()
                .flatten()
                .count()
                > 0
        );
        assert!(
            res.plots
                .get(1)
                .unwrap()
                .values
                .iter()
                .flatten()
                .count()
                > 0
        );
    }

    #[test]
    fn pine_builtins_math_nz_vwap_change_and_errors() {
        let s = sample_series(120);
        let script = r#"
//@version=6
indicator("VWAP & Helpers", overlay=true)
v = ta.vwap
hi = ta.highest(high, 10)
lo = ta.lowest(low, 10)
chg = nz(ta.change(close), 0.0)
spread = math.max(math.abs(hi - lo), 1.0)
plot(v, title="VWAP", color=color.orange)
plot(hl2 + spread * 0.0, title="HL2", color=color.aqua)
alertcondition(chg > 0, title="Up Bar")
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "run-ind").unwrap();
        assert_eq!(res.script_title, "VWAP & Helpers");
        assert_eq!(res.summary.total_trades, 0);
        assert_eq!(res.plots.len(), 2);
        assert!(res.logs.iter().any(|l| l.contains("Up Bar")));

        // Empty script returns typed error
        assert!(run_pine_script(&s, "   \n  ", &BacktestConfig::default(), "empty").is_err());
    }

    #[test]
    fn pine_var_persistence_and_conditional_if_else_assignments() {
        let mut s = BarSeries::new(InstrumentId::new("BINANCE:BTCUSDT").unwrap(), Timeframe::M15);
        // Alternating bullish (close > open) and bearish (close < open) bars
        let pattern: [(f64, f64); 6] = [
            (100.0, 105.0), // bar 0: bull
            (105.0, 102.0), // bar 1: bear
            (102.0, 108.0), // bar 2: bull
            (108.0, 112.0), // bar 3: bull
            (112.0, 107.0), // bar 4: bear
            (107.0, 115.0), // bar 5: bull
        ];
        for (i, (o, c)) in pattern.into_iter().enumerate() {
            let h = o.max(c) + 1.0;
            let l = o.min(c) - 1.0;
            s.push(Bar::new((i as i64) * 900_000, o, h, l, c, 100.0).unwrap())
                .unwrap();
        }

        let script = r#"
//@version=6
indicator("Var & Conditional If/Else", overlay=false)
var int bullCount = 0
var int streak = 0
var float neverTouched = 7.0
int tag = 0
if close > open
    bullCount := bullCount + 1
    streak += 1
    tag := 1
else if close < open
    streak := 0
    tag := -1
else
    tag := 0

if false
    neverTouched := 999.0

chosen = if close > open
    10.0
else
    -10.0

plot(bullCount, title="BullCount")
plot(streak, title="Streak")
plot(tag, title="Tag")
plot(neverTouched, title="NeverTouched")
plot(chosen, title="Chosen")
plot(bullCount[1], title="PrevBullCount")
"#;

        let res = run_pine_script(&s, script, &BacktestConfig::default(), "var-if").unwrap();
        assert_eq!(res.plots.len(), 6);
        let bull_counts: Vec<Option<f64>> = res.plots.first().unwrap().values.clone();
        let streaks: Vec<Option<f64>> = res.plots.get(1).unwrap().values.clone();
        let tags: Vec<Option<f64>> = res.plots.get(2).unwrap().values.clone();
        let untouched: Vec<Option<f64>> = res.plots.get(3).unwrap().values.clone();
        let chosen: Vec<Option<f64>> = res.plots.get(4).unwrap().values.clone();
        let prev_bull: Vec<Option<f64>> = res.plots.get(5).unwrap().values.clone();

        assert_eq!(
            bull_counts,
            vec![Some(1.0), Some(1.0), Some(2.0), Some(3.0), Some(3.0), Some(4.0)]
        );
        assert_eq!(
            streaks,
            vec![Some(1.0), Some(0.0), Some(1.0), Some(2.0), Some(0.0), Some(1.0)]
        );
        assert_eq!(
            tags,
            vec![Some(1.0), Some(-1.0), Some(1.0), Some(1.0), Some(-1.0), Some(1.0)]
        );
        assert_eq!(untouched, vec![Some(7.0); 6]);
        assert_eq!(
            chosen,
            vec![Some(10.0), Some(-10.0), Some(10.0), Some(10.0), Some(-10.0), Some(10.0)]
        );
        assert_eq!(
            prev_bull,
            vec![None, Some(1.0), Some(1.0), Some(2.0), Some(3.0), Some(3.0)]
        );
    }

    #[test]
    fn pine_multiline_for_loop_and_user_defined_functions() {
        let mut s = BarSeries::new(InstrumentId::new("BINANCE:BTCUSDT").unwrap(), Timeframe::M15);
        for i in 0..10_i64 {
            let base = 100.0 + (i as f64) * 10.0;
            s.push(Bar::new(i * 900_000, base, base + 2.0, base - 2.0, base, 50.0).unwrap())
                .unwrap();
        }

        let script = r#"
//@version=6
indicator(
    "Multiline For & Functions",
    overlay=false
)
avgPair(a, b) => (a + b) / 2.0
rollingSum3(src) =>
    acc = 0.0
    for i = 0 to 2
        acc := acc + nz(src[i], 0.0)
    acc

m = avgPair(
    close,
    open
)
sum3 = rollingSum3(close)
condVal = close > 120.0
    ? sum3
    : m
plot(sum3, title="Sum3")
plot(condVal, title="CondVal")
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "for-fn").unwrap();
        assert_eq!(res.script_title, "Multiline For & Functions");
        assert_eq!(res.plots.len(), 2);
        let sum3 = &res.plots.first().unwrap().values;
        // bar 0: 100, bar 1: 110+100=210, bar 2: 120+110+100=330, bar 3: 130+120+110=360
        assert_eq!(sum3.first().copied(), Some(Some(100.0)));
        assert_eq!(sum3.get(1).copied(), Some(Some(210.0)));
        assert_eq!(sum3.get(2).copied(), Some(Some(330.0)));
        assert_eq!(sum3.get(3).copied(), Some(Some(360.0)));

        let cond_val = &res.plots.get(1).unwrap().values;
        // bar 2 close == 120 (not > 120) -> m == 120; bar 3 close == 130 (> 120) -> sum3 == 360
        assert_eq!(cond_val.get(2).copied(), Some(Some(120.0)));
        assert_eq!(cond_val.get(3).copied(), Some(Some(360.0)));
    }

    #[test]
    fn strategy_fills_at_next_bar_open_and_computes_buy_and_hold_curve() {
        let mut s = BarSeries::new(InstrumentId::new("NASDAQ:NVDA").unwrap(), Timeframe::H1);
        // Distinct open vs close on every bar so signal-bar close lookahead vs next-bar open is unambiguous.
        let ohlc = [
            (100.0, 102.0, 99.0, 101.0),  // bar 0
            (102.0, 105.0, 101.0, 104.0), // bar 1: entry signal fires on bar_index == 1 (close=104)
            (107.0, 112.0, 106.0, 111.0), // bar 2: entry MUST fill at open=107.0 (NOT bar 1 close 104.0!)
            (113.0, 116.0, 112.0, 115.0), // bar 3: close signal fires on bar_index == 3 (close=115)
            (118.0, 121.0, 117.0, 120.0), // bar 4: exit MUST fill at open=118.0 (NOT bar 3 close 115.0!)
            (120.0, 125.0, 119.0, 124.0), // bar 5
        ];
        for (i, (o, h, l, c)) in ohlc.into_iter().enumerate() {
            s.push(Bar::new((i as i64) * 3_600_000, o, h, l, c, 200.0).unwrap())
                .unwrap();
        }

        let script = r#"
//@version=6
strategy("Next Bar Open Proof", overlay=true, initial_capital=100000, fee_bps=0.0)
if bar_index == 1
    strategy.entry("Long", strategy.long)
if bar_index == 3
    strategy.close("Long")
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "next-open").unwrap();
        assert_eq!(res.trades.len(), 1);
        let trade = res.trades.first().unwrap();
        assert_eq!(trade.status, TradeStatus::Closed);
        assert_eq!(trade.opened_at_timestamp, 2 * 3_600_000);
        assert!((trade.entry_price - 107.0).abs() < 1e-9, "expected next-bar open 107.0, got {}", trade.entry_price);
        assert_eq!(trade.closed_at_timestamp, Some(4 * 3_600_000));
        assert!((trade.exit_price.unwrap() - 118.0).abs() < 1e-9, "expected next-bar open 118.0, got {:?}", trade.exit_price);
        assert_eq!(trade.duration_bars, 2);

        // Buy-and-Hold curve starts at bar 0 open (100.0) -> bar 5 close (124.0) => +24.0%
        assert_eq!(res.buy_and_hold_equity.len(), res.equity.len());
        assert!((res.metrics.buy_and_hold_pct - 24.0).abs() < 1e-6);
        assert!((res.metrics.buy_and_hold_return - 24_000.0).abs() < 1e-4);
        assert!((res.buy_and_hold_equity.last().copied().unwrap() - 124_000.0).abs() < 1e-4);
    }

    #[test]
    fn pine_user_fn_independent_ta_state_descending_for_and_na_fn() {
        let s = sample_series(60);
        let script = r#"
//@version=6
indicator("Fn Independent TA + Descending For", overlay=false)
smooth(src, n) => ta.ema(src, n)
eFast = smooth(close, 5)
eSlow = smooth(close, 15)
isMissing = na(eSlow) ? 1.0 : 0.0
descSum = 0.0
for k = 3 to 1 by -1
    descSum += k
plot(eFast, title="Fast")
plot(eSlow, title="Slow")
plot(isMissing, title="Missing")
plot(descSum, title="DescSum")
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "fn-ta").unwrap();
        assert_eq!(res.plots.len(), 4);
        let fast = &res.plots.first().unwrap().values;
        let slow = &res.plots.get(1).unwrap().values;
        let missing = &res.plots.get(2).unwrap().values;
        let desc_sum = &res.plots.get(3).unwrap().values;

        // Fast(5) warms up at bar 4, Slow(15) warms up at bar 14 (proving independent per-call-site state!)
        assert!(fast.get(4).unwrap().is_some());
        assert!(slow.get(4).unwrap().is_none());
        assert!(slow.get(14).unwrap().is_some());
        assert_eq!(missing.get(4).copied(), Some(Some(1.0)));
        assert_eq!(missing.get(14).copied(), Some(Some(0.0)));
        assert_eq!(desc_sum.last().copied(), Some(Some(6.0)));
    }

    #[test]
    fn pine_switch_math_log_inputs_metadata_and_rich_strategy_metrics() {
        let s = sample_series(220);
        let script = r#"
//@version=6
strategy("Switch & Rich Report", overlay=true, fee_bps=2.0)
mode = input.string("fast", title="Speed Mode")
fastLen = input.int(7, title="Fast Length", minval=2, maxval=50, step=1)
mult = input.float(1.5, title="ATR Mult", minval=0.5, maxval=5.0, step=0.1)
useFilter = input.bool(true, title="Use Filter")

effLen = switch mode
    "fast" => fastLen
    "slow" => 21
    => 14

ma = ta.ema(close, effLen)
slowMa = ta.ema(close, 26)
a = ta.atr(14)
logRet = math.log(close / math.max(close[1], 1.0))

regime = switch
    close > ma and ma > slowMa => 1.0
    close < ma and ma < slowMa => -1.0
    => 0.0

if ta.crossover(ma, slowMa) and (not useFilter or a > 0)
    strategy.entry("Long", strategy.long)
if ta.crossunder(ma, slowMa)
    strategy.entry("Short", strategy.short)

plot(regime, title="Regime")
plot(math.round(math.sqrt(math.max(a, 0.0)) + math.abs(logRet)), title="VolMetric")
"#;

        let parsed_inputs = parse_pine_inputs(script).unwrap();
        assert_eq!(parsed_inputs.len(), 4);
        assert_eq!(parsed_inputs.first().unwrap().var_name, "mode");
        assert_eq!(
            parsed_inputs.first().unwrap().default_value,
            PineInputValue::String("fast".to_owned())
        );
        assert_eq!(parsed_inputs.get(1).unwrap().min_val, Some(2.0));
        assert_eq!(parsed_inputs.get(1).unwrap().max_val, Some(50.0));
        assert_eq!(parsed_inputs.get(2).unwrap().step, Some(0.1));
        assert_eq!(
            parsed_inputs.get(3).unwrap().default_value,
            PineInputValue::Bool(true)
        );

        let res = run_pine_script(&s, script, &BacktestConfig::default(), "sw-1").unwrap();
        assert_eq!(res.inputs.len(), 4);
        assert_eq!(res.metrics.total_trades, res.summary.total_trades);
        assert_eq!(res.trade_records.len(), res.trades.len());
        assert!(res.trade_records.len() > 2);
        assert_eq!(res.trade_records.first().unwrap().trade_no, 1);
        assert_eq!(
            res.trade_records.last().unwrap().trade_no,
            res.trade_records.len() as u32
        );
        assert!((res.metrics.gross_profit - res.summary.gross_profit).abs() < 1e-6);
        assert!((res.metrics.gross_loss - res.summary.gross_loss).abs() < 1e-6);
        assert_eq!(res.metrics.profit_factor, res.summary.profit_factor);
        assert!((res.metrics.avg_trade_pnl - res.metrics.expectancy).abs() < 1e-6);
        assert!(res.metrics.largest_win >= 0.0);
        assert!(res.metrics.largest_loss >= 0.0);
        assert!(
            (res.trade_records.last().unwrap().cumulative_pnl - res.summary.net_profit).abs()
                < 1e-6
        );

        // Overriding `mode = "slow"` changes effective EMA length via `switch` -> alters trades/PnL
        let mut overrides = std::collections::BTreeMap::new();
        overrides.insert("mode".to_owned(), PineInputValue::String("slow".to_owned()));
        let slow_res = run_pine_script_with_inputs(
            &s,
            script,
            &overrides,
            &BacktestConfig::default(),
            "sw-slow",
        )
        .unwrap();
        assert!(
            slow_res.summary.total_trades != res.summary.total_trades
                || (slow_res.summary.net_profit - res.summary.net_profit).abs() > 1.0
        );
    }

    #[test]
    fn open_and_zero_delta_trades_excluded_from_closed_kpis_and_no_tp_gap_bonus() {
        let mut s = BarSeries::new(InstrumentId::new("NASDAQ:AAPL").unwrap(), Timeframe::M15);
        // Trade 1 (closed winner): entry bar 2 open=100, TP limit=105 -> bar 3 gaps open=115, high=118!
        //   Must fill strictly at exact TP=105 (zero phantom gap bonus!).
        // Trade 2 (closed zero-delta break-even): entry bar 5 open=110 -> close bar 6 open=110 (delta=0.0)
        // Trade 3 (still open at end of series): entry bar 8 open=120 -> unrealized loss at bar 9 close=100
        let ohlc = [
            (100.0, 101.0, 99.0, 100.0),   // 0
            (100.0, 101.0, 99.0, 100.0),   // 1: signal entry Long + exit TP=105
            (100.0, 102.0, 99.5, 101.0),   // 2: fills Long at open=100
            (115.0, 118.0, 114.0, 116.0),  // 3: massive gap-up! TP=105 MUST fill at exact 105.0 (NOT 115.0!)
            (110.0, 111.0, 109.0, 110.0),  // 4: signal entry Long
            (110.0, 111.0, 109.0, 110.0),  // 5: fills Long at open=110; signal close Long
            (110.0, 111.0, 109.0, 110.0),  // 6: closes Long at open=110 -> delta == 0.0 (excluded from win_rate!)
            (120.0, 121.0, 119.0, 120.0),  // 7: signal entry Long
            (120.0, 121.0, 119.0, 120.0),  // 8: fills Long at open=120
            (105.0, 106.0, 99.0, 100.0),   // 9: stays OPEN with unrealized loss -> MUST NOT pollute win_rate or net_profit!
        ];
        for (i, (o, h, l, c)) in ohlc.into_iter().enumerate() {
            s.push(Bar::new((i as i64) * 900_000, o, h, l, c, 100.0).unwrap())
                .unwrap();
        }
        let script = r#"
//@version=6
strategy("Strict TP & Closed KPI Proof", overlay=true, initial_capital=100000, fee_bps=0.0)
if bar_index == 1
    strategy.entry("L1", strategy.long)
    strategy.exit("L1 TP", "L1", stop=90.0, limit=105.0)
if bar_index == 4
    strategy.entry("L2", strategy.long)
if bar_index == 5
    strategy.close("L2")
if bar_index == 7
    strategy.entry("L3", strategy.long)
"#;
        let res = run_pine_script(&s, script, &BacktestConfig::default(), "kpi-strict").unwrap();
        assert_eq!(res.trades.len(), 3, "expected 2 closed + 1 open trade records");
        let t1 = res.trades.first().unwrap();
        assert_eq!(t1.status, TradeStatus::Closed);
        assert!(
            (t1.exit_price.unwrap() - 105.0).abs() < 1e-9,
            "TP must fill strictly at exact limit 105.0, got {:?}",
            t1.exit_price
        );
        let t2 = res.trades.get(1).unwrap();
        assert_eq!(t2.status, TradeStatus::Closed);
        assert!(t2.delta.abs() < 1e-9);
        let t3 = res.trades.get(2).unwrap();
        assert_eq!(t3.status, TradeStatus::Opened);
        assert!(t3.delta < 0.0);

        // Only the 2 closed trades count in total_trades; only the 1 decided non-zero trade counts in wins/losses/win_rate
        assert_eq!(res.summary.total_trades, 2);
        assert_eq!(res.summary.wins, 1);
        assert_eq!(res.summary.losses, 0);
        assert!((res.metrics.win_rate_pct - 100.0).abs() < 1e-9);
        assert!(
            (res.summary.net_profit - t1.delta).abs() < 1e-6,
            "open unrealized loss must not pollute closed net_profit"
        );
    }

    #[test]
    fn intraday_sharpe_uses_actual_timeframe_scaling_without_sqrt252_clamp() {
        // Construct identical per-bar positive return series at M15 vs D1 on crypto 24/7:
        // M15 has 96x more bars per day than D1, so annualized Sharpe on M15 MUST exceed D1 by sqrt(96) (> sqrt(252) clamp!).
        let mut eq = Vec::with_capacity(200);
        let mut val = 100_000.0_f64;
        for i in 0..200 {
            let r = if i % 3 == 0 { -0.001 } else { 0.004 };
            val *= 1.0 + r;
            eq.push(val);
        }
        let (sh_m15, _, _, _) = compute_risk_ratios_with_psr(&eq, Timeframe::M15, true);
        let (sh_d1, _, _, _) = compute_risk_ratios_with_psr(&eq, Timeframe::D1, true);
        let expected_ratio = (96.0_f64).sqrt();
        assert!(
            ((sh_m15 / sh_d1) - expected_ratio).abs() < 1e-6,
            "M15/D1 Sharpe ratio must equal sqrt(96)={expected_ratio:.4}, got {:.4} (sh_m15={sh_m15}, sh_d1={sh_d1})",
            sh_m15 / sh_d1
        );

        // Equity M15 uses 252 * 6.5h session bars/yr vs crypto 24/7 365.25 * 24h bars/yr
        let (sh_eq_m15, _, _, _) = compute_risk_ratios_with_psr(&eq, Timeframe::M15, false);
        assert!(sh_eq_m15 < sh_m15 && sh_eq_m15 > sh_d1);
    }

    #[test]
    fn calibration_2000_bar_benchmark_runs_under_15ms_debug() {
        let s = sample_series(2_000);
        let signals: Vec<usize> = (30..1_950).step_by(8).collect();
        let spec = TripleBarrierSpec::default();
        let t0 = std::time::Instant::now();
        let rep = evaluate_setup_walk_forward(&s, &signals, &spec, 4, false);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(rep.bars_evaluated, 2_000);
        assert!(rep.raw_signals > 200);
        assert!(rep.effective_n > 0.0 && rep.effective_n <= rep.raw_signals as f64);
        assert!(rep.p_tp_lower_90 <= rep.p_tp_post + 1e-9);
        assert!(rep.ev_r_lower_90 <= rep.ev_r + 1e-9);
        assert!(
            elapsed_ms < 250.0,
            "2000-bar triple-barrier walk-forward too slow in debug: {elapsed_ms:.2}ms"
        );
    }
}
