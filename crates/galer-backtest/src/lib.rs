pub mod pine;

use galer_indicators::{IndicatorPlot, ema};
use galer_series::BarSeries;
use galer_types::{
    BacktestSummary, BacktestTrade, Bar, GalerError, GalerResult, InstrumentId, Timeframe,
    TradeDirection, TradeStatus,
};
use serde::{Deserialize, Serialize};

pub use pine::run_pine_script;

/// Parameters for a deterministic bar-by-bar strategy backtest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BacktestConfig {
    pub fast_period: usize,
    pub slow_period: usize,
    pub initial_capital: f64,
    pub position_fraction: f64,
    pub fee_bps: f64,
    pub allow_short: bool,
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
        }
    }
}

/// Institutional performance & risk-adjusted backtest KPIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BacktestMetrics {
    pub win_rate_pct: f64,
    pub sharpe_ratio: f64,
    pub sortino_ratio: f64,
    pub avg_win: f64,
    pub avg_loss: f64,
    pub expectancy: f64,
    pub max_consecutive_wins: u32,
    pub max_consecutive_losses: u32,
    pub buy_and_hold_pct: f64,
    pub net_profit_pct: f64,
    pub total_fees: f64,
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
    pub trades: Vec<BacktestTrade>,
    #[serde(default)]
    pub script_title: String,
    #[serde(default)]
    pub metrics: BacktestMetrics,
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
    pub plots: Vec<IndicatorPlot>,
    pub logs: Vec<String>,
}

pub(crate) fn finalize_backtest(params: BacktestFinalizeParams<'_>) -> BacktestResult {
    let mut gross_profit = 0.0_f64;
    let mut gross_loss = 0.0_f64;
    let mut wins = 0_u32;
    let mut losses = 0_u32;
    let mut cur_wins = 0_u32;
    let mut cur_losses = 0_u32;
    let mut max_consecutive_wins = 0_u32;
    let mut max_consecutive_losses = 0_u32;

    for t in &params.trades {
        if t.delta >= 0.0 {
            gross_profit += t.delta;
            wins = wins.saturating_add(1);
            cur_wins = cur_wins.saturating_add(1);
            cur_losses = 0;
            max_consecutive_wins = max_consecutive_wins.max(cur_wins);
        } else {
            gross_loss += t.delta.abs();
            losses = losses.saturating_add(1);
            cur_losses = cur_losses.saturating_add(1);
            cur_wins = 0;
            max_consecutive_losses = max_consecutive_losses.max(cur_losses);
        }
    }

    let total_trades = params.trades.len() as u32;
    let net_profit = gross_profit - gross_loss;
    let profit_factor = if gross_loss > 1e-9 {
        Some(gross_profit / gross_loss)
    } else if gross_profit > 0.0 {
        Some(99.99)
    } else {
        None
    };

    let win_rate_pct = if total_trades > 0 {
        (f64::from(wins) / f64::from(total_trades)) * 100.0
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
    let expectancy = if total_trades > 0 {
        net_profit / f64::from(total_trades)
    } else {
        0.0
    };
    let buy_and_hold_pct = match (params.bars.first(), params.bars.last()) {
        (Some(first), Some(last)) if first.close > 0.0 => {
            ((last.close - first.close) / first.close) * 100.0
        }
        _ => 0.0,
    };
    let net_profit_pct = if params.initial_capital > 0.0 {
        (net_profit / params.initial_capital) * 100.0
    } else {
        0.0
    };

    let (sharpe_ratio, sortino_ratio) =
        compute_risk_ratios(params.raw_equity, params.series.timeframe);

    let metrics = BacktestMetrics {
        win_rate_pct,
        sharpe_ratio,
        sortino_ratio,
        avg_win,
        avg_loss,
        expectancy,
        max_consecutive_wins,
        max_consecutive_losses,
        buy_and_hold_pct,
        net_profit_pct,
        total_fees: params.total_fees,
    };

    let equity = downsample_equity(params.raw_equity, 500);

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
        trades: params.trades,
        script_title: params.script_title,
        metrics,
        plots: params.plots,
        logs: params.logs,
    }
}

fn compute_risk_ratios(raw_equity: &[f64], timeframe: Timeframe) -> (f64, f64) {
    if raw_equity.len() < 3 {
        return (0.0, 0.0);
    }
    let mut returns = Vec::with_capacity(raw_equity.len().saturating_sub(1));
    for idx in 1..raw_equity.len() {
        if let (Some(&prev), Some(&cur)) = (raw_equity.get(idx - 1), raw_equity.get(idx))
            && prev > 1e-9
            && cur.is_finite()
        {
            returns.push((cur - prev) / prev);
        }
    }
    let n = returns.len();
    if n < 2 {
        return (0.0, 0.0);
    }
    let n_f = n as f64;
    let mean = returns.iter().copied().sum::<f64>() / n_f;
    let var = returns
        .iter()
        .map(|r| {
            let d = *r - mean;
            d * d
        })
        .sum::<f64>()
        / ((n - 1) as f64);
    let std_dev = var.sqrt();

    let downside_var = returns
        .iter()
        .map(|r| {
            let d = r.min(0.0);
            d * d
        })
        .sum::<f64>()
        / n_f;
    let downside_dev = downside_var.sqrt();

    let bars_per_year = (365.25 * 86_400.0) / f64::from(timeframe.seconds.max(1));
    let ann_scale = bars_per_year.sqrt().min(252.0_f64.sqrt());

    let sharpe = if std_dev > 1e-12 {
        (mean / std_dev) * ann_scale
    } else {
        0.0
    };
    let sortino = if downside_dev > 1e-12 {
        (mean / downside_dev) * ann_scale
    } else if mean > 0.0 {
        sharpe
    } else {
        0.0
    };

    (
        if sharpe.is_finite() { sharpe } else { 0.0 },
        if sortino.is_finite() { sortino } else { 0.0 },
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

    for (idx, bar) in bars.iter().enumerate() {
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

        let prev_idx = idx.saturating_sub(1);
        let signal = if idx > 0 {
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

        if let Some(dir) = signal {
            let should_close = pos.is_some_and(|p| p.direction != dir);
            if should_close
                && let Some(open) = pos.take()
            {
                let gross = match open.direction {
                    TradeDirection::Long => (bar.close - open.entry_price) * open.size,
                    TradeDirection::Short => (open.entry_price - bar.close) * open.size,
                };
                let fees = (open.entry_price + bar.close) * open.size * (config.fee_bps / 10_000.0);
                total_fees += fees;
                let net = gross - fees;
                cash += net;
                trades.push(BacktestTrade {
                    opened_at_timestamp: open.opened_at,
                    closed_at_timestamp: Some(bar.time_ms),
                    entry_price: open.entry_price,
                    exit_price: Some(bar.close),
                    delta: net,
                    direction: open.direction,
                    status: TradeStatus::Closed,
                    mae: Some(open.mae),
                    mfe: Some(open.mfe),
                    position_size: open.size,
                    duration_bars: idx.saturating_sub(open.entry_bar) as u32,
                });
            }
            if pos.is_none() && (dir == TradeDirection::Long || config.allow_short) && bar.close > 0.0
            {
                let notional = (cash * config.position_fraction).max(0.0);
                let size = notional / bar.close;
                if size > 0.0 {
                    pos = Some(OpenPos {
                        direction: dir,
                        entry_price: bar.close,
                        entry_bar: idx,
                        opened_at: bar.time_ms,
                        size,
                        mae: 0.0,
                        mfe: 0.0,
                    });
                }
            }
        }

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
}
