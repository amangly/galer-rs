//! Pure-Rust Pine Script v6 subset parser, vectorized evaluator, and bar-by-bar strategy engine.
//!
//! Supports:
//! - `//@version=6`, `strategy(...)`, `indicator(...)`
//! - `input.int(...)`, `input.float(...)`, `input.bool(...)`
//! - Built-in series (`open`, `high`, `low`, `close`, `volume`, `hl2`, `hlc3`, `ohlc4`, `bar_index`, `na`)
//! - Arithmetic, comparison, boolean, ternary `cond ? a : b`, and history lookback `expr[n]`
//! - `ta.ema`, `ta.sma`, `ta.wma`, `ta.rma`, `ta.rsi`, `ta.atr`, `ta.highest`, `ta.lowest`,
//!   `ta.vwap`, `ta.crossover`, `ta.crossunder`, `ta.macd`, `ta.supertrend`, `ta.bb`, `ta.change`
//! - `math.abs`, `math.max`, `math.min`, `nz`
//! - Tuple destructuring `[a, b, c] = ta.macd(...)`, `[st, dir] = ta.supertrend(...)`, `[mid, up, dn] = ta.bb(...)`
//! - Indented `if` blocks, single-line `if <cond> stmt`, and `when=<cond>`
//! - `strategy.entry`, `strategy.close`, `strategy.close_all`, `strategy.exit` (intrabar SL/TP)
//! - `plot(...)` and `alertcondition(...)`

use crate::{BacktestConfig, BacktestFinalizeParams, BacktestResult, finalize_backtest};
use galer_indicators::{
    IndicatorPlot, atr, bollinger_values, ema_values, highest_values, lowest_values, macd_values,
    rma_values, rsi_values, sma_values, supertrend, vwap_values, wma_values,
};
use galer_series::BarSeries;
use galer_types::{BacktestTrade, Bar, GalerError, GalerResult, TradeDirection, TradeStatus};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Number(f64),
    Str(String),
    Color(u32),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Question,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Assign,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
enum Expr {
    Number(f64),
    Bool(bool),
    Na,
    Str(String),
    Color(u32),
    Ident(String),
    UnaryNeg(Box<Expr>),
    UnaryNot(Box<Expr>),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Index {
        target: Box<Expr>,
        offset: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<CallArg>,
    },
}

#[derive(Debug, Clone)]
struct CallArg {
    name: Option<String>,
    value: Expr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
enum Stmt {
    Assign {
        name: String,
        expr: Expr,
    },
    TupleAssign {
        names: Vec<String>,
        expr: Expr,
    },
    Call {
        name: String,
        args: Vec<CallArg>,
        cond: Option<Expr>,
    },
}

#[derive(Debug, Clone)]
enum PineVal {
    Num(Vec<Option<f64>>),
    Bool(Vec<Option<bool>>),
    Tuple(Vec<Vec<Option<f64>>>),
    Str(String),
    Color(u32),
    Dir(TradeDirection),
}

#[derive(Debug, Clone)]
struct HeaderConfig {
    title: String,
    overlay: bool,
    initial_capital: Option<f64>,
    fee_bps: Option<f64>,
}

#[derive(Debug, Clone)]
enum ActionKind {
    Entry {
        id: String,
        direction: TradeDirection,
    },
    Close {
        id: Option<String>,
    },
    Exit {
        from_id: Option<String>,
        stop: Option<Vec<Option<f64>>>,
        limit: Option<Vec<Option<f64>>>,
    },
}

#[derive(Debug, Clone)]
struct StrategyAction {
    cond: Vec<bool>,
    kind: ActionKind,
}

#[derive(Debug, Clone)]
struct OpenPosition {
    id: String,
    direction: TradeDirection,
    entry_price: f64,
    entry_bar: usize,
    opened_at: i64,
    size: f64,
    mae: f64,
    mfe: f64,
    stop_price: Option<f64>,
    limit_price: Option<f64>,
}

/// Parses and executes a Pine Script v6 strategy or indicator over `series`.
pub fn run_pine_script(
    series: &BarSeries,
    source: &str,
    config: &BacktestConfig,
    run_token: impl Into<String>,
) -> GalerResult<BacktestResult> {
    if source.trim().is_empty() {
        return Err(GalerError::InvalidInput(
            "Pine script source cannot be empty".to_owned(),
        ));
    }
    if !config.initial_capital.is_finite() || config.initial_capital <= 0.0 {
        return Err(GalerError::InvalidInput(
            "initial_capital must be > 0".to_owned(),
        ));
    }

    let bars: Vec<Bar> = series.iter().collect();
    let stmts = parse_program(source)?;
    if stmts.is_empty() {
        return Err(GalerError::InvalidInput(
            "Pine script contains no executable statements".to_owned(),
        ));
    }

    let mut env = EvalEnv::new(&bars);
    let mut header = HeaderConfig {
        title: "Pine v6 Strategy".to_owned(),
        overlay: true,
        initial_capital: None,
        fee_bps: None,
    };
    let mut actions: Vec<StrategyAction> = Vec::new();
    let mut plots: Vec<IndicatorPlot> = Vec::new();
    let mut logs: Vec<String> = Vec::new();

    for stmt in stmts {
        match stmt {
            Stmt::Assign { name, expr } => {
                let val = env.eval_expr(&expr)?;
                env.vars.insert(name, val);
            }
            Stmt::TupleAssign { names, expr } => {
                let val = env.eval_expr(&expr)?;
                match val {
                    PineVal::Tuple(parts) => {
                        for (idx, name) in names.into_iter().enumerate() {
                            if name == "_" {
                                continue;
                            }
                            let ser = parts
                                .get(idx)
                                .cloned()
                                .unwrap_or_else(|| vec![None; bars.len()]);
                            env.vars.insert(name, PineVal::Num(ser));
                        }
                    }
                    PineVal::Num(ser) => {
                        if let Some(first) = names.into_iter().next()
                            && first != "_"
                        {
                            env.vars.insert(first, PineVal::Num(ser));
                        }
                    }
                    _ => {
                        return Err(GalerError::InvalidInput(
                            "tuple destructuring requires a multi-output ta.* expression"
                                .to_owned(),
                        ));
                    }
                }
            }
            Stmt::Call { name, args, cond } => {
                handle_stmt_call(
                    &mut env,
                    &name,
                    &args,
                    cond.as_ref(),
                    &mut header,
                    &mut actions,
                    &mut plots,
                    &mut logs,
                )?;
            }
        }
    }

    let eff_capital = header.initial_capital.unwrap_or(config.initial_capital);
    let eff_fee_bps = header.fee_bps.unwrap_or(config.fee_bps);
    if !eff_capital.is_finite() || eff_capital <= 0.0 {
        return Err(GalerError::InvalidInput(
            "strategy initial_capital must be > 0".to_owned(),
        ));
    }

    let sim = simulate_strategy(
        &bars,
        &actions,
        eff_capital,
        config.position_fraction,
        eff_fee_bps,
        config.allow_short,
    );
    if sim.sl_tp_fills > 0 {
        logs.push(format!(
            "[Pine v6] Intrabar SL/TP exits filled: {} (SL: {}, TP: {})",
            sim.sl_tp_fills, sim.sl_fills, sim.tp_fills
        ));
    }
    logs.push(format!(
        "[Pine v6] Compiled '{}' · {} bars · {} trades · {} plots",
        header.title,
        bars.len(),
        sim.trades.len(),
        plots.len()
    ));

    Ok(finalize_backtest(BacktestFinalizeParams {
        run_token: run_token.into(),
        series,
        bars: &bars,
        initial_capital: eff_capital,
        max_drawdown: sim.max_drawdown,
        total_fees: sim.total_fees,
        raw_equity: &sim.raw_equity,
        trades: sim.trades,
        script_title: header.title,
        plots,
        logs,
    }))
}

#[allow(clippy::too_many_arguments)]
fn handle_stmt_call(
    env: &mut EvalEnv<'_>,
    name: &str,
    args: &[CallArg],
    block_cond: Option<&Expr>,
    header: &mut HeaderConfig,
    actions: &mut Vec<StrategyAction>,
    plots: &mut Vec<IndicatorPlot>,
    logs: &mut Vec<String>,
) -> GalerResult<()> {
    match name {
        "strategy" | "indicator" => {
            if let Some(title_expr) = positional_or_named(args, 0, "title")
                && let Ok(PineVal::Str(t)) = env.eval_expr(title_expr)
            {
                header.title = t;
            }
            if let Some(ov_expr) = named_arg(args, "overlay")
                && let Ok(val) = env.eval_expr(ov_expr)
                && let Some(b) = val.as_scalar_bool()
            {
                header.overlay = b;
            }
            if let Some(cap_expr) = named_arg(args, "initial_capital")
                && let Ok(val) = env.eval_expr(cap_expr)
                && let Some(c) = val.as_scalar_f64()
            {
                header.initial_capital = Some(c);
            }
            if let Some(fee_expr) = named_arg(args, "fee_bps")
                && let Ok(val) = env.eval_expr(fee_expr)
                && let Some(bps) = val.as_scalar_f64()
            {
                header.fee_bps = Some(bps.max(0.0));
            } else if let Some(comm_expr) = named_arg(args, "commission_value")
                && let Ok(val) = env.eval_expr(comm_expr)
                && let Some(pct) = val.as_scalar_f64()
            {
                // Pine commission_value is in percent (e.g. 0.04 == 4 bps).
                header.fee_bps = Some((pct * 100.0).max(0.0));
            }
            Ok(())
        }
        "strategy.entry" => {
            let id = positional_or_named(args, 0, "id")
                .and_then(|e| env.eval_expr(e).ok())
                .and_then(|v| match v {
                    PineVal::Str(s) => Some(s),
                    _ => None,
                })
                .unwrap_or_else(|| "Entry".to_owned());
            let dir_expr = positional_or_named(args, 1, "direction").ok_or_else(|| {
                GalerError::InvalidInput("strategy.entry requires direction".to_owned())
            })?;
            let dir = match env.eval_expr(dir_expr)? {
                PineVal::Dir(d) => d,
                PineVal::Str(s) if s.eq_ignore_ascii_case("short") => TradeDirection::Short,
                _ => TradeDirection::Long,
            };
            let cond = resolve_action_cond(env, block_cond, named_arg(args, "when"))?;
            actions.push(StrategyAction {
                cond,
                kind: ActionKind::Entry { id, direction: dir },
            });
            Ok(())
        }
        "strategy.close" => {
            let id = positional_or_named(args, 0, "id")
                .and_then(|e| env.eval_expr(e).ok())
                .and_then(|v| match v {
                    PineVal::Str(s) => Some(s),
                    _ => None,
                });
            let cond = resolve_action_cond(env, block_cond, named_arg(args, "when"))?;
            actions.push(StrategyAction {
                cond,
                kind: ActionKind::Close { id },
            });
            Ok(())
        }
        "strategy.close_all" => {
            let cond = resolve_action_cond(env, block_cond, named_arg(args, "when"))?;
            actions.push(StrategyAction {
                cond,
                kind: ActionKind::Close { id: None },
            });
            Ok(())
        }
        "strategy.exit" => {
            let from_id = positional_or_named(args, 1, "from_entry")
                .and_then(|e| env.eval_expr(e).ok())
                .and_then(|v| match v {
                    PineVal::Str(s) => Some(s),
                    _ => None,
                });
            let stop = match named_arg(args, "stop") {
                Some(e) => Some(env.eval_num_series(e)?),
                None => None,
            };
            let limit = match named_arg(args, "limit") {
                Some(e) => Some(env.eval_num_series(e)?),
                None => None,
            };
            let cond = resolve_action_cond(env, block_cond, named_arg(args, "when"))?;
            actions.push(StrategyAction {
                cond,
                kind: ActionKind::Exit {
                    from_id,
                    stop,
                    limit,
                },
            });
            Ok(())
        }
        "plot" => {
            let ser_expr = positional_or_named(args, 0, "series").ok_or_else(|| {
                GalerError::InvalidInput("plot() requires a series argument".to_owned())
            })?;
            let values = env.eval_num_series(ser_expr)?;
            let plot_name = positional_or_named(args, 1, "title")
                .and_then(|e| env.eval_expr(e).ok())
                .and_then(|v| match v {
                    PineVal::Str(s) => Some(s),
                    _ => None,
                })
                .unwrap_or_else(|| format!("Plot {}", plots.len().saturating_add(1)));
            let color_hex = named_arg(args, "color")
                .or_else(|| positional_arg(args, 2))
                .and_then(|e| env.eval_expr(e).ok())
                .and_then(|v| match v {
                    PineVal::Color(c) => Some(c),
                    _ => None,
                })
                .unwrap_or_else(|| default_plot_color(plots.len()));
            plots.push(IndicatorPlot {
                name: plot_name,
                color_hex,
                overlay: header.overlay,
                values,
            });
            Ok(())
        }
        "alertcondition" => {
            let cond_expr = positional_or_named(args, 0, "condition").ok_or_else(|| {
                GalerError::InvalidInput("alertcondition() requires condition".to_owned())
            })?;
            let cond_vec = env.eval_bool_series(cond_expr)?;
            let title = positional_or_named(args, 1, "title")
                .and_then(|e| env.eval_expr(e).ok())
                .and_then(|v| match v {
                    PineVal::Str(s) => Some(s),
                    _ => None,
                })
                .unwrap_or_else(|| "Pine Alert".to_owned());
            let mut count = 0_usize;
            let mut last_ts: Option<i64> = None;
            for (idx, fired) in cond_vec.iter().enumerate() {
                if *fired {
                    count = count.saturating_add(1);
                    if let Some(bar) = env.bars.get(idx) {
                        last_ts = Some(bar.time_ms);
                    }
                }
            }
            if let Some(ts) = last_ts {
                logs.push(format!(
                    "[Alert] '{title}' triggered {count} time(s) (last @ {ts})"
                ));
            } else {
                logs.push(format!("[Alert] '{title}' triggered 0 times"));
            }
            Ok(())
        }
        _ => {
            // Evaluate non-side-effect calls gracefully so unused helpers do not fail compilation.
            let _ = env.eval_call(name, args);
            Ok(())
        }
    }
}

fn resolve_action_cond(
    env: &EvalEnv<'_>,
    block_cond: Option<&Expr>,
    when_expr: Option<&Expr>,
) -> GalerResult<Vec<bool>> {
    let n = env.bars.len();
    let mut out = vec![true; n];
    if let Some(bc) = block_cond {
        let bv = env.eval_bool_series(bc)?;
        for (o, b) in out.iter_mut().zip(bv.iter()) {
            *o = *o && *b;
        }
    }
    if let Some(we) = when_expr {
        let wv = env.eval_bool_series(we)?;
        for (o, w) in out.iter_mut().zip(wv.iter()) {
            *o = *o && *w;
        }
    }
    Ok(out)
}

struct SimOutput {
    trades: Vec<BacktestTrade>,
    raw_equity: Vec<f64>,
    max_drawdown: f64,
    total_fees: f64,
    sl_tp_fills: u32,
    sl_fills: u32,
    tp_fills: u32,
}

fn simulate_strategy(
    bars: &[Bar],
    actions: &[StrategyAction],
    initial_capital: f64,
    position_fraction: f64,
    fee_bps: f64,
    allow_short: bool,
) -> SimOutput {
    let mut cash = initial_capital;
    let mut peak_equity = initial_capital;
    let mut max_drawdown = 0.0_f64;
    let mut total_fees = 0.0_f64;
    let mut raw_equity = Vec::with_capacity(bars.len());
    let mut trades = Vec::new();
    let mut pos: Option<OpenPosition> = None;
    let mut sl_fills = 0_u32;
    let mut tp_fills = 0_u32;

    for (idx, bar) in bars.iter().enumerate() {
        // 1. Update MAE/MFE & check active intrabar SL/TP brackets from prior bars.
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

            let bracket_fill = check_intrabar_bracket(open, bar);
            if let Some((exit_px, is_stop)) = bracket_fill
                && let Some(closed) = pos.take()
            {
                let (net, fees) = close_position(&closed, exit_px, bar.time_ms, idx, fee_bps);
                total_fees += fees;
                cash += net;
                if is_stop {
                    sl_fills = sl_fills.saturating_add(1);
                } else {
                    tp_fills = tp_fills.saturating_add(1);
                }
                trades.push(closed_trade(&closed, exit_px, bar.time_ms, idx, net));
            }
        }

        // 2. Process Pine strategy actions in script declaration order.
        for action in actions {
            if !action.cond.get(idx).copied().unwrap_or(false) {
                continue;
            }
            match &action.kind {
                ActionKind::Entry { id, direction } => {
                    let should_close = pos.as_ref().is_some_and(|p| p.direction != *direction);
                    if should_close
                        && let Some(closed) = pos.take()
                    {
                        let (net, fees) =
                            close_position(&closed, bar.close, bar.time_ms, idx, fee_bps);
                        total_fees += fees;
                        cash += net;
                        trades.push(closed_trade(&closed, bar.close, bar.time_ms, idx, net));
                    }
                    if pos.is_none()
                        && (*direction == TradeDirection::Long || allow_short)
                        && bar.close > 0.0
                    {
                        let notional = (cash * position_fraction).max(0.0);
                        let size = notional / bar.close;
                        if size > 0.0 {
                            pos = Some(OpenPosition {
                                id: id.clone(),
                                direction: *direction,
                                entry_price: bar.close,
                                entry_bar: idx,
                                opened_at: bar.time_ms,
                                size,
                                mae: 0.0,
                                mfe: 0.0,
                                stop_price: None,
                                limit_price: None,
                            });
                        }
                    }
                }
                ActionKind::Close { id } => {
                    let matches = match (pos.as_ref(), id) {
                        (Some(_), None) => true,
                        (Some(open), Some(target)) => open.id == *target,
                        (None, _) => false,
                    };
                    if matches
                        && let Some(closed) = pos.take()
                    {
                        let (net, fees) =
                            close_position(&closed, bar.close, bar.time_ms, idx, fee_bps);
                        total_fees += fees;
                        cash += net;
                        trades.push(closed_trade(&closed, bar.close, bar.time_ms, idx, net));
                    }
                }
                ActionKind::Exit {
                    from_id,
                    stop,
                    limit,
                } => {
                    if let Some(open) = pos.as_mut()
                        && from_id.as_ref().is_none_or(|fid| fid == &open.id)
                    {
                        if let Some(stop_ser) = stop
                            && let Some(sp) = stop_ser.get(idx).and_then(|v| *v)
                            && sp.is_finite()
                            && sp > 0.0
                        {
                            open.stop_price = Some(sp);
                        }
                        if let Some(lim_ser) = limit
                            && let Some(lp) = lim_ser.get(idx).and_then(|v| *v)
                            && lp.is_finite()
                            && lp > 0.0
                        {
                            open.limit_price = Some(lp);
                        }
                    }
                }
            }
        }

        let unrealized = pos.as_ref().map_or(0.0, |open| match open.direction {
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

    SimOutput {
        trades,
        raw_equity,
        max_drawdown,
        total_fees,
        sl_tp_fills: sl_fills.saturating_add(tp_fills),
        sl_fills,
        tp_fills,
    }
}

fn check_intrabar_bracket(open: &OpenPosition, bar: &Bar) -> Option<(f64, bool)> {
    // Conservative ordering: stop-loss checked before take-profit if both hit within the same bar.
    match open.direction {
        TradeDirection::Long => {
            if let Some(sp) = open.stop_price
                && bar.low <= sp
            {
                return Some((sp.min(bar.open), true));
            }
            if let Some(lp) = open.limit_price
                && bar.high >= lp
            {
                return Some((lp.max(bar.open), false));
            }
            None
        }
        TradeDirection::Short => {
            if let Some(sp) = open.stop_price
                && bar.high >= sp
            {
                return Some((sp.max(bar.open), true));
            }
            if let Some(lp) = open.limit_price
                && bar.low <= lp
            {
                return Some((lp.min(bar.open), false));
            }
            None
        }
    }
}

fn close_position(
    open: &OpenPosition,
    exit_price: f64,
    _time_ms: i64,
    _bar_idx: usize,
    fee_bps: f64,
) -> (f64, f64) {
    let gross = match open.direction {
        TradeDirection::Long => (exit_price - open.entry_price) * open.size,
        TradeDirection::Short => (open.entry_price - exit_price) * open.size,
    };
    let fees = (open.entry_price + exit_price) * open.size * (fee_bps / 10_000.0);
    (gross - fees, fees)
}

fn closed_trade(
    open: &OpenPosition,
    exit_price: f64,
    time_ms: i64,
    bar_idx: usize,
    net: f64,
) -> BacktestTrade {
    BacktestTrade {
        opened_at_timestamp: open.opened_at,
        closed_at_timestamp: Some(time_ms),
        entry_price: open.entry_price,
        exit_price: Some(exit_price),
        delta: net,
        direction: open.direction,
        status: TradeStatus::Closed,
        mae: Some(open.mae),
        mfe: Some(open.mfe),
        position_size: open.size,
        duration_bars: bar_idx.saturating_sub(open.entry_bar) as u32,
    }
}

fn default_plot_color(index: usize) -> u32 {
    const PALETTE: [u32; 6] = [
        0x005C_DCF5,
        0x00FF_C060,
        0x0022_AB94,
        0x00F9_5F6B,
        0x00A8_55F7,
        0x00B6_D2F9,
    ];
    PALETTE
        .get(index % PALETTE.len())
        .copied()
        .unwrap_or(0x005C_DCF5)
}

fn positional_arg(args: &[CallArg], pos: usize) -> Option<&Expr> {
    let mut seen = 0_usize;
    for a in args {
        if a.name.is_none() {
            if seen == pos {
                return Some(&a.value);
            }
            seen = seen.saturating_add(1);
        }
    }
    None
}

fn named_arg<'a>(args: &'a [CallArg], key: &str) -> Option<&'a Expr> {
    args.iter()
        .find(|a| a.name.as_deref() == Some(key))
        .map(|a| &a.value)
}

fn positional_or_named<'a>(args: &'a [CallArg], pos: usize, key: &str) -> Option<&'a Expr> {
    named_arg(args, key).or_else(|| positional_arg(args, pos))
}

impl PineVal {
    fn as_scalar_f64(&self) -> Option<f64> {
        match self {
            Self::Num(v) => v.iter().rev().flatten().copied().next(),
            Self::Bool(b) => b
                .iter()
                .rev()
                .flatten()
                .next()
                .map(|flag| if *flag { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    fn as_scalar_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => b.iter().rev().flatten().copied().next(),
            Self::Num(v) => v.iter().rev().flatten().next().map(|n| *n != 0.0),
            _ => None,
        }
    }

    fn into_num_series(self, len: usize) -> GalerResult<Vec<Option<f64>>> {
        match self {
            Self::Num(v) => Ok(v),
            Self::Bool(b) => Ok(b
                .into_iter()
                .map(|opt| opt.map(|flag| if flag { 1.0 } else { 0.0 }))
                .collect()),
            Self::Tuple(mut t) => Ok(t.drain(..).next().unwrap_or_else(|| vec![None; len])),
            _ => Err(GalerError::InvalidInput(
                "expected numeric Pine series expression".to_owned(),
            )),
        }
    }

    fn into_bool_series(self, len: usize) -> GalerResult<Vec<Option<bool>>> {
        match self {
            Self::Bool(b) => Ok(b),
            Self::Num(v) => Ok(v.into_iter().map(|opt| opt.map(|n| n != 0.0)).collect()),
            Self::Tuple(mut t) => {
                let first = t.drain(..).next().unwrap_or_else(|| vec![None; len]);
                Ok(first
                    .into_iter()
                    .map(|opt| opt.map(|n| n != 0.0))
                    .collect())
            }
            _ => Err(GalerError::InvalidInput(
                "expected boolean Pine series expression".to_owned(),
            )),
        }
    }
}

struct EvalEnv<'a> {
    bars: &'a [Bar],
    vars: BTreeMap<String, PineVal>,
}

impl<'a> EvalEnv<'a> {
    fn new(bars: &'a [Bar]) -> Self {
        Self {
            bars,
            vars: BTreeMap::new(),
        }
    }

    fn eval_num_series(&self, expr: &Expr) -> GalerResult<Vec<Option<f64>>> {
        self.eval_expr(expr)?.into_num_series(self.bars.len())
    }

    fn eval_bool_series(&self, expr: &Expr) -> GalerResult<Vec<bool>> {
        let opt = self.eval_expr(expr)?.into_bool_series(self.bars.len())?;
        Ok(opt.into_iter().map(|v| v.unwrap_or(false)).collect())
    }

    fn eval_expr(&self, expr: &Expr) -> GalerResult<PineVal> {
        let n = self.bars.len();
        match expr {
            Expr::Number(v) => Ok(PineVal::Num(vec![Some(*v); n])),
            Expr::Bool(b) => Ok(PineVal::Bool(vec![Some(*b); n])),
            Expr::Na => Ok(PineVal::Num(vec![None; n])),
            Expr::Str(s) => Ok(PineVal::Str(s.clone())),
            Expr::Color(c) => Ok(PineVal::Color(*c)),
            Expr::Ident(id) => self.resolve_ident(id),
            Expr::UnaryNeg(inner) => {
                let vals = self.eval_num_series(inner)?;
                Ok(PineVal::Num(
                    vals.into_iter().map(|o| o.map(|x| -x)).collect(),
                ))
            }
            Expr::UnaryNot(inner) => {
                let vals = self.eval_expr(inner)?.into_bool_series(n)?;
                Ok(PineVal::Bool(
                    vals.into_iter().map(|o| o.map(|b| !b)).collect(),
                ))
            }
            Expr::Binary { op, lhs, rhs } => self.eval_binary(*op, lhs, rhs),
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.eval_expr(cond)?.into_bool_series(n)?;
                let a = self.eval_num_series(then_expr)?;
                let b = self.eval_num_series(else_expr)?;
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    let pick_a = c.get(i).and_then(|v| *v).unwrap_or(false);
                    let val = if pick_a {
                        a.get(i).and_then(|v| *v)
                    } else {
                        b.get(i).and_then(|v| *v)
                    };
                    out.push(val);
                }
                Ok(PineVal::Num(out))
            }
            Expr::Index { target, offset } => {
                let off_val = self
                    .eval_expr(offset)?
                    .as_scalar_f64()
                    .unwrap_or(0.0)
                    .max(0.0)
                    .round() as usize;
                let base = self.eval_expr(target)?;
                match base {
                    PineVal::Num(ser) => {
                        let mut out = Vec::with_capacity(n);
                        for i in 0..n {
                            if i >= off_val {
                                out.push(ser.get(i - off_val).and_then(|v| *v));
                            } else {
                                out.push(None);
                            }
                        }
                        Ok(PineVal::Num(out))
                    }
                    PineVal::Bool(ser) => {
                        let mut out = Vec::with_capacity(n);
                        for i in 0..n {
                            if i >= off_val {
                                out.push(ser.get(i - off_val).and_then(|v| *v));
                            } else {
                                out.push(None);
                            }
                        }
                        Ok(PineVal::Bool(out))
                    }
                    other => Ok(other),
                }
            }
            Expr::Call { name, args } => self.eval_call(name, args),
        }
    }

    fn resolve_ident(&self, id: &str) -> GalerResult<PineVal> {
        if let Some(found) = self.vars.get(id) {
            return Ok(found.clone());
        }
        match id {
            "open" => Ok(PineVal::Num(self.bars.iter().map(|b| Some(b.open)).collect())),
            "high" => Ok(PineVal::Num(self.bars.iter().map(|b| Some(b.high)).collect())),
            "low" => Ok(PineVal::Num(self.bars.iter().map(|b| Some(b.low)).collect())),
            "close" => Ok(PineVal::Num(self.bars.iter().map(|b| Some(b.close)).collect())),
            "volume" => Ok(PineVal::Num(
                self.bars.iter().map(|b| Some(b.volume)).collect(),
            )),
            "hl2" => Ok(PineVal::Num(
                self.bars
                    .iter()
                    .map(|b| Some((b.high + b.low) * 0.5))
                    .collect(),
            )),
            "hlc3" => Ok(PineVal::Num(
                self.bars
                    .iter()
                    .map(|b| Some((b.high + b.low + b.close) / 3.0))
                    .collect(),
            )),
            "ohlc4" => Ok(PineVal::Num(
                self.bars
                    .iter()
                    .map(|b| Some((b.open + b.high + b.low + b.close) * 0.25))
                    .collect(),
            )),
            "bar_index" => Ok(PineVal::Num(
                (0..self.bars.len()).map(|i| Some(i as f64)).collect(),
            )),
            "ta.vwap" => {
                let hlc3: Vec<Option<f64>> = self
                    .bars
                    .iter()
                    .map(|b| Some((b.high + b.low + b.close) / 3.0))
                    .collect();
                let vols: Vec<f64> = self.bars.iter().map(|b| b.volume).collect();
                Ok(PineVal::Num(vwap_values(&hlc3, &vols)))
            }
            "strategy.long" => Ok(PineVal::Dir(TradeDirection::Long)),
            "strategy.short" => Ok(PineVal::Dir(TradeDirection::Short)),
            "color.aqua" | "color.teal" => Ok(PineVal::Color(0x005C_DCF5)),
            "color.orange" => Ok(PineVal::Color(0x00FF_9800)),
            "color.green" | "color.lime" => Ok(PineVal::Color(0x0022_AB94)),
            "color.red" | "color.maroon" => Ok(PineVal::Color(0x00F9_5F6B)),
            "color.blue" | "color.navy" => Ok(PineVal::Color(0x0029_62FF)),
            "color.purple" | "color.fuchsia" => Ok(PineVal::Color(0x00A8_55F7)),
            "color.yellow" => Ok(PineVal::Color(0x00F5_9E0B)),
            "color.white" | "color.silver" => Ok(PineVal::Color(0x00E5_E7EB)),
            "color.gray" | "color.grey" => Ok(PineVal::Color(0x008A_8D96)),
            other => Err(GalerError::InvalidInput(format!(
                "unknown Pine identifier: '{other}'"
            ))),
        }
    }

    fn eval_binary(&self, op: BinOp, lhs: &Expr, rhs: &Expr) -> GalerResult<PineVal> {
        let n = self.bars.len();
        match op {
            BinOp::And | BinOp::Or => {
                let a = self.eval_expr(lhs)?.into_bool_series(n)?;
                let b = self.eval_expr(rhs)?.into_bool_series(n)?;
                let mut out = Vec::with_capacity(n);
                for (av, bv) in a.into_iter().zip(b) {
                    let res = match (av, bv) {
                        (Some(x), Some(y)) => Some(if op == BinOp::And { x && y } else { x || y }),
                        (Some(false), None) | (None, Some(false)) if op == BinOp::And => {
                            Some(false)
                        }
                        (Some(true), None) | (None, Some(true)) if op == BinOp::Or => Some(true),
                        _ => Some(false),
                    };
                    out.push(res);
                }
                Ok(PineVal::Bool(out))
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                let a = self.eval_num_series(lhs)?;
                let b = self.eval_num_series(rhs)?;
                let mut out = Vec::with_capacity(n);
                for (av, bv) in a.into_iter().zip(b) {
                    let res = match (av, bv) {
                        (Some(x), Some(y)) => match op {
                            BinOp::Add => Some(x + y),
                            BinOp::Sub => Some(x - y),
                            BinOp::Mul => Some(x * y),
                            BinOp::Div => {
                                if y.abs() > 1e-12 {
                                    Some(x / y)
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    out.push(res);
                }
                Ok(PineVal::Num(out))
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let a = self.eval_num_series(lhs)?;
                let b = self.eval_num_series(rhs)?;
                let mut out = Vec::with_capacity(n);
                for (av, bv) in a.into_iter().zip(b) {
                    let res = match (av, bv) {
                        (Some(x), Some(y)) => Some(match op {
                            BinOp::Eq => (x - y).abs() <= 1e-12,
                            BinOp::Ne => (x - y).abs() > 1e-12,
                            BinOp::Lt => x < y,
                            BinOp::Le => x <= y,
                            BinOp::Gt => x > y,
                            BinOp::Ge => x >= y,
                            _ => false,
                        }),
                        _ => Some(false),
                    };
                    out.push(res);
                }
                Ok(PineVal::Bool(out))
            }
        }
    }

    fn eval_call(&self, name: &str, args: &[CallArg]) -> GalerResult<PineVal> {
        let n = self.bars.len();
        let eval_len = |pos: usize, key: &str, default_len: usize| -> GalerResult<usize> {
            match positional_or_named(args, pos, key) {
                Some(e) => {
                    let v = self
                        .eval_expr(e)?
                        .as_scalar_f64()
                        .unwrap_or(default_len as f64);
                    Ok(v.round().max(1.0) as usize)
                }
                None => Ok(default_len),
            }
        };
        let eval_f64 = |pos: usize, key: &str, default_val: f64| -> GalerResult<f64> {
            match positional_or_named(args, pos, key) {
                Some(e) => Ok(self
                    .eval_expr(e)?
                    .as_scalar_f64()
                    .unwrap_or(default_val)),
                None => Ok(default_val),
            }
        };

        match name {
            "input.int" | "input.float" | "input" => {
                let expr = positional_or_named(args, 0, "defval").ok_or_else(|| {
                    GalerError::InvalidInput(format!("{name}() requires default value"))
                })?;
                let v = self.eval_expr(expr)?.as_scalar_f64().unwrap_or(0.0);
                Ok(PineVal::Num(vec![Some(v); n]))
            }
            "input.bool" => {
                let expr = positional_or_named(args, 0, "defval").ok_or_else(|| {
                    GalerError::InvalidInput("input.bool() requires default value".to_owned())
                })?;
                let b = self.eval_expr(expr)?.as_scalar_bool().unwrap_or(false);
                Ok(PineVal::Bool(vec![Some(b); n]))
            }
            "ta.ema" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.ema requires source".to_owned())
                    })?,
                )?;
                let len = eval_len(1, "length", 14)?;
                Ok(PineVal::Num(ema_values(&src, len)))
            }
            "ta.sma" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.sma requires source".to_owned())
                    })?,
                )?;
                let len = eval_len(1, "length", 14)?;
                Ok(PineVal::Num(sma_values(&src, len)))
            }
            "ta.wma" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.wma requires source".to_owned())
                    })?,
                )?;
                let len = eval_len(1, "length", 14)?;
                Ok(PineVal::Num(wma_values(&src, len)))
            }
            "ta.rma" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.rma requires source".to_owned())
                    })?,
                )?;
                let len = eval_len(1, "length", 14)?;
                Ok(PineVal::Num(rma_values(&src, len)))
            }
            "ta.rsi" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.rsi requires source".to_owned())
                    })?,
                )?;
                let len = eval_len(1, "length", 14)?;
                Ok(PineVal::Num(rsi_values(&src, len)))
            }
            "ta.atr" => {
                let len = eval_len(0, "length", 14)?;
                Ok(PineVal::Num(atr(self.bars, len)))
            }
            "ta.highest" => {
                let (src, len) = if positional_arg(args, 1).is_some() {
                    let s = self.eval_num_series(
                        positional_or_named(args, 0, "source").ok_or_else(|| {
                            GalerError::InvalidInput("ta.highest requires source".to_owned())
                        })?,
                    )?;
                    (s, eval_len(1, "length", 14)?)
                } else {
                    let s: Vec<Option<f64>> = self.bars.iter().map(|b| Some(b.high)).collect();
                    (s, eval_len(0, "length", 14)?)
                };
                Ok(PineVal::Num(highest_values(&src, len)))
            }
            "ta.lowest" => {
                let (src, len) = if positional_arg(args, 1).is_some() {
                    let s = self.eval_num_series(
                        positional_or_named(args, 0, "source").ok_or_else(|| {
                            GalerError::InvalidInput("ta.lowest requires source".to_owned())
                        })?,
                    )?;
                    (s, eval_len(1, "length", 14)?)
                } else {
                    let s: Vec<Option<f64>> = self.bars.iter().map(|b| Some(b.low)).collect();
                    (s, eval_len(0, "length", 14)?)
                };
                Ok(PineVal::Num(lowest_values(&src, len)))
            }
            "ta.vwap" => {
                let src = match positional_or_named(args, 0, "source") {
                    Some(e) => self.eval_num_series(e)?,
                    None => self
                        .bars
                        .iter()
                        .map(|b| Some((b.high + b.low + b.close) / 3.0))
                        .collect(),
                };
                let vols: Vec<f64> = self.bars.iter().map(|b| b.volume).collect();
                Ok(PineVal::Num(vwap_values(&src, &vols)))
            }
            "ta.crossover" | "ta.crossunder" => {
                let a = self.eval_num_series(
                    positional_or_named(args, 0, "source1").ok_or_else(|| {
                        GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                    })?,
                )?;
                let b = self.eval_num_series(
                    positional_or_named(args, 1, "source2").ok_or_else(|| {
                        GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                    })?,
                )?;
                let is_over = name == "ta.crossover";
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    if i == 0 {
                        out.push(Some(false));
                        continue;
                    }
                    let flag = match (
                        a.get(i - 1).and_then(|v| *v),
                        b.get(i - 1).and_then(|v| *v),
                        a.get(i).and_then(|v| *v),
                        b.get(i).and_then(|v| *v),
                    ) {
                        (Some(pa), Some(pb), Some(ca), Some(cb)) => {
                            if is_over {
                                pa <= pb && ca > cb
                            } else {
                                pa >= pb && ca < cb
                            }
                        }
                        _ => false,
                    };
                    out.push(Some(flag));
                }
                Ok(PineVal::Bool(out))
            }
            "ta.macd" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.macd requires source".to_owned())
                    })?,
                )?;
                let fast = eval_len(1, "fastlen", 12)?;
                let slow = eval_len(2, "slowlen", 26)?;
                let sig = eval_len(3, "siglen", 9)?;
                let (m, s, h) = macd_values(&src, fast, slow, sig);
                Ok(PineVal::Tuple(vec![m, s, h]))
            }
            "ta.supertrend" => {
                let factor = eval_f64(0, "factor", 3.0)?;
                let atr_len = eval_len(1, "atrPeriod", 10)?;
                let (st_vals, dirs) = supertrend(self.bars, atr_len, factor);
                let dir_f64: Vec<Option<f64>> =
                    dirs.into_iter().map(|d| d.map(f64::from)).collect();
                Ok(PineVal::Tuple(vec![st_vals, dir_f64]))
            }
            "ta.bb" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "series").ok_or_else(|| {
                        GalerError::InvalidInput("ta.bb requires series".to_owned())
                    })?,
                )?;
                let len = eval_len(1, "length", 20)?;
                let mult = eval_f64(2, "mult", 2.0)?;
                let (mid, up, dn) = bollinger_values(&src, len, mult);
                Ok(PineVal::Tuple(vec![mid, up, dn]))
            }
            "ta.change" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.change requires source".to_owned())
                    })?,
                )?;
                let len = eval_len(1, "length", 1)?;
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    if i >= len {
                        match (
                            src.get(i).and_then(|v| *v),
                            src.get(i - len).and_then(|v| *v),
                        ) {
                            (Some(cur), Some(prev)) => out.push(Some(cur - prev)),
                            _ => out.push(None),
                        }
                    } else {
                        out.push(None);
                    }
                }
                Ok(PineVal::Num(out))
            }
            "math.abs" => {
                let src = self.eval_num_series(
                    positional_arg(args, 0).ok_or_else(|| {
                        GalerError::InvalidInput("math.abs requires argument".to_owned())
                    })?,
                )?;
                Ok(PineVal::Num(
                    src.into_iter().map(|o| o.map(f64::abs)).collect(),
                ))
            }
            "math.max" | "math.min" => {
                let a = self.eval_num_series(
                    positional_arg(args, 0).ok_or_else(|| {
                        GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                    })?,
                )?;
                let b = self.eval_num_series(
                    positional_arg(args, 1).ok_or_else(|| {
                        GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                    })?,
                )?;
                let is_max = name == "math.max";
                let mut out = Vec::with_capacity(n);
                for (av, bv) in a.into_iter().zip(b) {
                    out.push(match (av, bv) {
                        (Some(x), Some(y)) => Some(if is_max { x.max(y) } else { x.min(y) }),
                        _ => None,
                    });
                }
                Ok(PineVal::Num(out))
            }
            "nz" => {
                let src = self.eval_num_series(
                    positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("nz() requires source".to_owned())
                    })?,
                )?;
                let repl = match positional_or_named(args, 1, "replacement") {
                    Some(e) => self.eval_num_series(e)?,
                    None => vec![Some(0.0); n],
                };
                let mut out = Vec::with_capacity(n);
                for (s, r) in src.into_iter().zip(repl) {
                    out.push(s.or(r).or(Some(0.0)));
                }
                Ok(PineVal::Num(out))
            }
            "color.new" => {
                let base = positional_arg(args, 0)
                    .and_then(|e| self.eval_expr(e).ok())
                    .and_then(|v| match v {
                        PineVal::Color(c) => Some(c),
                        _ => None,
                    })
                    .unwrap_or(0x005C_DCF5);
                Ok(PineVal::Color(base))
            }
            other => Err(GalerError::InvalidInput(format!(
                "unsupported Pine function: '{other}'"
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// Lexer & Recursive-Descent Parser
// ---------------------------------------------------------------------------

fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut idx = 0_usize;
    while idx < bytes.len() {
        let Some(&b) = bytes.get(idx) else {
            break;
        };
        if let Some(q) = in_quote {
            if b == b'\\' {
                idx = idx.saturating_add(2);
                continue;
            }
            if b == q {
                in_quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            in_quote = Some(b);
        } else if b == b'/' && bytes.get(idx + 1) == Some(&b'/') {
            return line.get(..idx).unwrap_or("");
        }
        idx = idx.saturating_add(1);
    }
    line
}

fn leading_indent(line: &str) -> usize {
    let mut cols = 0_usize;
    for ch in line.chars() {
        match ch {
            ' ' => cols = cols.saturating_add(1),
            '\t' => cols = cols.saturating_add(4),
            _ => break,
        }
    }
    cols
}

fn tokenize(src: &str) -> GalerResult<Vec<Token>> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0_usize;

    while i < chars.len() {
        let Some(&ch) = chars.get(i) else {
            break;
        };
        if ch.is_whitespace() {
            i = i.saturating_add(1);
            continue;
        }
        match ch {
            '(' => {
                out.push(Token::LParen);
                i = i.saturating_add(1);
            }
            ')' => {
                out.push(Token::RParen);
                i = i.saturating_add(1);
            }
            '[' => {
                out.push(Token::LBracket);
                i = i.saturating_add(1);
            }
            ']' => {
                out.push(Token::RBracket);
                i = i.saturating_add(1);
            }
            ',' => {
                out.push(Token::Comma);
                i = i.saturating_add(1);
            }
            '?' => {
                out.push(Token::Question);
                i = i.saturating_add(1);
            }
            ':' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::Assign);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Colon);
                    i = i.saturating_add(1);
                }
            }
            '+' => {
                out.push(Token::Plus);
                i = i.saturating_add(1);
            }
            '-' => {
                out.push(Token::Minus);
                i = i.saturating_add(1);
            }
            '*' => {
                out.push(Token::Star);
                i = i.saturating_add(1);
            }
            '/' => {
                out.push(Token::Slash);
                i = i.saturating_add(1);
            }
            '=' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::Eq);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Assign);
                    i = i.saturating_add(1);
                }
            }
            '!' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::Ne);
                    i = i.saturating_add(2);
                } else {
                    return Err(GalerError::InvalidInput(
                        "unexpected '!' in Pine script (use 'not')".to_owned(),
                    ));
                }
            }
            '<' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::Le);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Lt);
                    i = i.saturating_add(1);
                }
            }
            '>' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::Ge);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Gt);
                    i = i.saturating_add(1);
                }
            }
            '"' | '\'' => {
                let quote = ch;
                i = i.saturating_add(1);
                let mut s = String::new();
                while let Some(&c) = chars.get(i) {
                    if c == '\\'
                        && let Some(&esc) = chars.get(i + 1)
                    {
                        s.push(esc);
                        i = i.saturating_add(2);
                        continue;
                    }
                    if c == quote {
                        i = i.saturating_add(1);
                        break;
                    }
                    s.push(c);
                    i = i.saturating_add(1);
                }
                out.push(Token::Str(s));
            }
            '#' => {
                i = i.saturating_add(1);
                let mut hex = String::new();
                while let Some(&c) = chars.get(i) {
                    if c.is_ascii_hexdigit() {
                        hex.push(c);
                        i = i.saturating_add(1);
                    } else {
                        break;
                    }
                }
                let rgb = if hex.len() >= 6 {
                    u32::from_str_radix(hex.get(..6).unwrap_or("5CDCF5"), 16)
                        .unwrap_or(0x005C_DCF5)
                } else {
                    0x005C_DCF5
                };
                out.push(Token::Color(rgb));
            }
            c if c.is_ascii_digit()
                || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) =>
            {
                let mut num = String::new();
                let mut seen_dot = false;
                while let Some(&d) = chars.get(i) {
                    if d.is_ascii_digit() {
                        num.push(d);
                        i = i.saturating_add(1);
                    } else if d == '.' && !seen_dot {
                        seen_dot = true;
                        num.push(d);
                        i = i.saturating_add(1);
                    } else {
                        break;
                    }
                }
                let val = num
                    .parse::<f64>()
                    .map_err(|e| GalerError::InvalidInput(format!("invalid number '{num}': {e}")))?;
                out.push(Token::Number(val));
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let mut ident = String::new();
                while let Some(&d) = chars.get(i) {
                    if d.is_ascii_alphanumeric() || d == '_' || d == '.' {
                        ident.push(d);
                        i = i.saturating_add(1);
                    } else {
                        break;
                    }
                }
                out.push(Token::Ident(ident));
            }
            other => {
                return Err(GalerError::InvalidInput(format!(
                    "unexpected character '{other}' in Pine script"
                )));
            }
        }
    }
    Ok(out)
}

fn parse_program(source: &str) -> GalerResult<Vec<Stmt>> {
    let mut stmts = Vec::new();
    let mut active_if: Option<(usize, Expr)> = None;

    for raw_line in source.lines() {
        let stripped = strip_line_comment(raw_line);
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = leading_indent(stripped);
        if let Some((if_indent, _)) = &active_if
            && indent <= *if_indent
        {
            active_if = None;
        }

        let tokens = tokenize(trimmed)?;
        if tokens.is_empty() {
            continue;
        }

        if matches!(tokens.first(), Some(Token::Ident(k)) if k == "if") {
            let rest = tokens.get(1..).unwrap_or(&[]);
            let mut parser = Parser::new(rest);
            let cond_expr = parser.parse_expr()?;
            if parser.is_eof() {
                active_if = Some((indent, cond_expr));
            } else {
                // Single-line `if <cond> <stmt>`
                let tail = parser.remaining();
                let mut stmt = parse_single_stmt(tail)?;
                attach_cond(&mut stmt, cond_expr);
                stmts.push(stmt);
            }
            continue;
        }

        let mut stmt = parse_single_stmt(&tokens)?;
        if let Some((_, cond_expr)) = &active_if {
            attach_cond(&mut stmt, cond_expr.clone());
        }
        stmts.push(stmt);
    }
    Ok(stmts)
}

fn attach_cond(stmt: &mut Stmt, cond_expr: Expr) {
    if let Stmt::Call { cond, .. } = stmt {
        *cond = Some(match cond.take() {
            Some(existing) => Expr::Binary {
                op: BinOp::And,
                lhs: Box::new(existing),
                rhs: Box::new(cond_expr),
            },
            None => cond_expr,
        });
    }
}

fn parse_single_stmt(tokens: &[Token]) -> GalerResult<Stmt> {
    let mut slice = tokens;
    // Strip optional leading Pine qualifiers: `var`, `varip`, `int`, `float`, `bool`, `string`, `series`
    while let Some(Token::Ident(kw)) = slice.first() {
        if matches!(
            kw.as_str(),
            "var" | "varip" | "int" | "float" | "bool" | "string" | "series"
        ) && slice.len() >= 3
        {
            slice = slice.get(1..).unwrap_or(&[]);
        } else {
            break;
        }
    }

    // Tuple destructuring: `[a, b, c] = expr`
    if slice.first() == Some(&Token::LBracket) {
        let mut idx = 1_usize;
        let mut names = Vec::new();
        while let Some(tok) = slice.get(idx) {
            match tok {
                Token::Ident(id) => {
                    names.push(id.clone());
                    idx = idx.saturating_add(1);
                }
                Token::Comma => {
                    idx = idx.saturating_add(1);
                }
                Token::RBracket => {
                    idx = idx.saturating_add(1);
                    break;
                }
                _ => {
                    return Err(GalerError::InvalidInput(
                        "invalid tuple destructuring target in Pine script".to_owned(),
                    ));
                }
            }
        }
        if slice.get(idx) == Some(&Token::Assign) {
            let rhs_tokens = slice.get(idx + 1..).unwrap_or(&[]);
            let mut parser = Parser::new(rhs_tokens);
            let expr = parser.parse_expr()?;
            return Ok(Stmt::TupleAssign { names, expr });
        }
    }

    // Simple assignment: `ident = expr`
    if let (Some(Token::Ident(name)), Some(Token::Assign)) = (slice.first(), slice.get(1)) {
        let rhs_tokens = slice.get(2..).unwrap_or(&[]);
        let mut parser = Parser::new(rhs_tokens);
        let expr = parser.parse_expr()?;
        return Ok(Stmt::Assign {
            name: name.clone(),
            expr,
        });
    }

    // Standalone call statement (strategy.*, indicator, plot, alertcondition)
    let mut parser = Parser::new(slice);
    let expr = parser.parse_expr()?;
    match expr {
        Expr::Call { name, args } => Ok(Stmt::Call {
            name,
            args,
            cond: None,
        }),
        _ => Err(GalerError::InvalidInput(
            "expected Pine assignment or function call statement".to_owned(),
        )),
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn peek_next(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos + 1)
    }

    fn bump(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.pos);
        if tok.is_some() {
            self.pos = self.pos.saturating_add(1);
        }
        tok
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn remaining(&self) -> &'a [Token] {
        self.tokens.get(self.pos..).unwrap_or(&[])
    }

    fn parse_expr(&mut self) -> GalerResult<Expr> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> GalerResult<Expr> {
        let cond = self.parse_or()?;
        if self.peek() == Some(&Token::Question) {
            self.bump();
            let then_expr = self.parse_ternary()?;
            if self.peek() != Some(&Token::Colon) {
                return Err(GalerError::InvalidInput(
                    "expected ':' in ternary expression".to_owned(),
                ));
            }
            self.bump();
            let else_expr = self.parse_ternary()?;
            Ok(Expr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_or(&mut self) -> GalerResult<Expr> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek(), Some(Token::Ident(k)) if k == "or") {
            self.bump();
            let rhs = self.parse_and()?;
            lhs = Expr::Binary {
                op: BinOp::Or,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> GalerResult<Expr> {
        let mut lhs = self.parse_not()?;
        while matches!(self.peek(), Some(Token::Ident(k)) if k == "and") {
            self.bump();
            let rhs = self.parse_not()?;
            lhs = Expr::Binary {
                op: BinOp::And,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_not(&mut self) -> GalerResult<Expr> {
        if matches!(self.peek(), Some(Token::Ident(k)) if k == "not") {
            self.bump();
            let inner = self.parse_not()?;
            Ok(Expr::UnaryNot(Box::new(inner)))
        } else {
            self.parse_cmp()
        }
    }

    fn parse_cmp(&mut self) -> GalerResult<Expr> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Some(Token::Eq) => BinOp::Eq,
                Some(Token::Ne) => BinOp::Ne,
                Some(Token::Lt) => BinOp::Lt,
                Some(Token::Le) => BinOp::Le,
                Some(Token::Gt) => BinOp::Gt,
                Some(Token::Ge) => BinOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> GalerResult<Expr> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinOp::Add,
                Some(Token::Minus) => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> GalerResult<Expr> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinOp::Mul,
                Some(Token::Slash) => BinOp::Div,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> GalerResult<Expr> {
        match self.peek() {
            Some(Token::Minus) => {
                self.bump();
                Ok(Expr::UnaryNeg(Box::new(self.parse_unary()?)))
            }
            Some(Token::Plus) => {
                self.bump();
                self.parse_unary()
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> GalerResult<Expr> {
        let mut expr = self.parse_primary()?;
        while self.peek() == Some(&Token::LBracket) {
            self.bump();
            let offset = self.parse_expr()?;
            if self.peek() != Some(&Token::RBracket) {
                return Err(GalerError::InvalidInput(
                    "expected ']' after history lookback offset".to_owned(),
                ));
            }
            self.bump();
            expr = Expr::Index {
                target: Box::new(expr),
                offset: Box::new(offset),
            };
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> GalerResult<Expr> {
        let Some(tok) = self.bump() else {
            return Err(GalerError::InvalidInput(
                "unexpected end of Pine expression".to_owned(),
            ));
        };
        match tok {
            Token::Number(n) => Ok(Expr::Number(*n)),
            Token::Str(s) => Ok(Expr::Str(s.clone())),
            Token::Color(c) => Ok(Expr::Color(*c)),
            Token::LParen => {
                let inner = self.parse_expr()?;
                if self.peek() != Some(&Token::RParen) {
                    return Err(GalerError::InvalidInput(
                        "expected ')' in Pine expression".to_owned(),
                    ));
                }
                self.bump();
                Ok(inner)
            }
            Token::Ident(id) => {
                if id == "true" {
                    return Ok(Expr::Bool(true));
                }
                if id == "false" {
                    return Ok(Expr::Bool(false));
                }
                if id == "na" {
                    return Ok(Expr::Na);
                }
                if self.peek() == Some(&Token::LParen) {
                    self.bump();
                    let mut args = Vec::new();
                    if self.peek() != Some(&Token::RParen) {
                        loop {
                            let arg = if let (Some(Token::Ident(arg_name)), Some(Token::Assign)) =
                                (self.peek(), self.peek_next())
                            {
                                let key = arg_name.clone();
                                self.bump();
                                self.bump();
                                let value = self.parse_expr()?;
                                CallArg {
                                    name: Some(key),
                                    value,
                                }
                            } else {
                                let value = self.parse_expr()?;
                                CallArg { name: None, value }
                            };
                            args.push(arg);
                            if self.peek() == Some(&Token::Comma) {
                                self.bump();
                                if self.peek() == Some(&Token::RParen) {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    if self.peek() != Some(&Token::RParen) {
                        return Err(GalerError::InvalidInput(format!(
                            "expected ')' after arguments to '{id}'"
                        )));
                    }
                    self.bump();
                    Ok(Expr::Call {
                        name: id.clone(),
                        args,
                    })
                } else {
                    Ok(Expr::Ident(id.clone()))
                }
            }
            other => Err(GalerError::InvalidInput(format!(
                "unexpected token '{other:?}' in Pine expression"
            ))),
        }
    }
}
