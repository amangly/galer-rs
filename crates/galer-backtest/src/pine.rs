//! Pure-Rust Pine Script v6 parser, bar-by-bar stateful VM, and strategy execution engine.
//!
//! Supports:
//! - `//@version=6`, `strategy(...)`, `indicator(...)`
//! - `var` / `varip` persistent variable state across bars + `:=` / `+=` / `-=` / `*=` / `/=` reassignment
//! - Structured `if` / `else if` / `else` blocks, nested `if`, single-line `if`/`else`, and `if`-expressions
//! - Multiline statement continuation (open parens/brackets, trailing/leading operators)
//! - `for i = start to end [by step]` loops
//! - User-defined functions `fn(a, b) => ...` (single-line and multi-line indented bodies)
//! - `input.int(...)`, `input.float(...)`, `input.bool(...)`
//! - Built-in series (`open`, `high`, `low`, `close`, `volume`, `hl2`, `hlc3`, `ohlc4`, `bar_index`,
//!   `strategy.position_size`, `na`)
//! - Arithmetic (`+`, `-`, `*`, `/`, `%`), comparisons, booleans, ternary `cond ? a : b`, history lookback `expr[n]`
//! - Streaming stateful `ta.ema`, `ta.sma`, `ta.wma`, `ta.rma`, `ta.rsi`, `ta.atr`, `ta.stdev`,
//!   `ta.highest`, `ta.lowest`, `ta.vwap`, `ta.crossover`, `ta.crossunder`, `ta.cross`,
//!   `ta.macd`, `ta.supertrend`, `ta.bb`, `ta.change`
//! - `math.abs`, `math.max`, `math.min`, `math.sqrt`, `math.pow`, `math.round`, `math.floor`,
//!   `math.ceil`, `math.avg`, `nz`, `na(x)`
//! - Tuple destructuring `[a, b, c] = ta.macd(...)`, `[st, dir] = ta.supertrend(...)`, `[mid, up, dn] = ta.bb(...)`
//! - `strategy.entry`, `strategy.close`, `strategy.close_all`, `strategy.exit` with next-bar `open` fills
//!   (eliminating signal-bar `close` lookahead bias; opt-in `process_orders_on_close=true` also supported)
//! - `plot(...)` and `alertcondition(...)`

use crate::{BacktestConfig, BacktestFinalizeParams, BacktestResult, finalize_backtest};
use galer_indicators::{IndicatorPlot, atr, supertrend};
use galer_series::BarSeries;
use galer_types::{BacktestTrade, Bar, GalerError, GalerResult, TradeDirection, TradeStatus};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Typed default or user-overridden value for a Pine Script `input.*` declaration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PineInputValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(String),
}

/// Metadata extracted from `input.int`, `input.float`, `input.bool`, and `input.string` declarations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PineInput {
    pub var_name: String,
    pub title: String,
    pub default_value: PineInputValue,
    pub min_val: Option<f64>,
    pub max_val: Option<f64>,
    pub step: Option<f64>,
}

const MAX_FOR_ITERS: usize = 10_000;
const MAX_CALL_DEPTH: usize = 16;

// ---------------------------------------------------------------------------
// Tokens & AST
// ---------------------------------------------------------------------------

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
    Percent,
    Assign,
    Reassign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    FatArrow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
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
struct CallArg {
    name: Option<String>,
    value: Expr,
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
        site_id: usize,
        target: Box<Expr>,
        offset: Box<Expr>,
    },
    Call {
        site_id: usize,
        name: String,
        args: Vec<CallArg>,
    },
}

#[derive(Debug, Clone)]
struct FnParam {
    name: String,
    default: Option<Expr>,
}

#[derive(Debug, Clone)]
struct FnDef {
    params: Vec<FnParam>,
    body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
struct SwitchArm {
    pattern: Option<Expr>,
    body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
enum Stmt {
    VarDecl {
        is_var: bool,
        name: String,
        expr: Expr,
    },
    Reassign {
        name: String,
        expr: Expr,
    },
    TupleAssign {
        names: Vec<String>,
        expr: Expr,
    },
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Vec<Stmt>,
    },
    AssignIf {
        is_var: bool,
        is_reassign: bool,
        name: String,
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Vec<Stmt>,
    },
    Switch {
        target: Option<Expr>,
        arms: Vec<SwitchArm>,
    },
    AssignSwitch {
        is_var: bool,
        is_reassign: bool,
        name: String,
        target: Option<Expr>,
        arms: Vec<SwitchArm>,
    },
    For {
        var: String,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
        body: Vec<Stmt>,
    },
    FnDef {
        name: String,
        def: FnDef,
    },
    Call {
        site_id: usize,
        name: String,
        args: Vec<CallArg>,
    },
    Expr(Expr),
}

// ---------------------------------------------------------------------------
// Runtime Values & Stateful TA Engines
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum BarVal {
    Num(Option<f64>),
    Bool(Option<bool>),
    Tuple(Vec<Option<f64>>),
    Str(String),
    Color(u32),
    Dir(TradeDirection),
}

impl BarVal {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Num(v) => *v,
            Self::Bool(b) => b.map(|flag| if flag { 1.0 } else { 0.0 }),
            Self::Tuple(t) => t.first().and_then(|v| *v),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => *b,
            Self::Num(v) => v.map(|n| n != 0.0),
            Self::Tuple(t) => t.first().and_then(|v| *v).map(|n| n != 0.0),
            _ => None,
        }
    }

    fn as_bool_or_false(&self) -> bool {
        self.as_bool().unwrap_or(false)
    }

    fn is_na(&self) -> bool {
        match self {
            Self::Num(v) => v.is_none(),
            Self::Bool(b) => b.is_none(),
            Self::Tuple(t) => t.first().is_none_or(Option::is_none),
            Self::Str(_) | Self::Color(_) | Self::Dir(_) => false,
        }
    }
}

#[derive(Debug, Clone)]
struct VarSlot {
    is_var: bool,
    initialized: bool,
    current: BarVal,
    history: Vec<BarVal>,
}

#[derive(Debug, Clone)]
struct HeaderConfig {
    title: String,
    overlay: bool,
    initial_capital: Option<f64>,
    fee_bps: Option<f64>,
    process_orders_on_close: bool,
}

#[derive(Debug, Clone)]
struct EmaState {
    period: usize,
    prev: Option<f64>,
    seed_sum: f64,
    seed_count: usize,
}

impl EmaState {
    fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            prev: None,
            seed_sum: 0.0,
            seed_count: 0,
        }
    }

    fn step(&mut self, input: Option<f64>) -> Option<f64> {
        let v = input.filter(|x| x.is_finite())?;
        if let Some(p) = self.prev {
            let k = 2.0 / ((self.period as f64) + 1.0);
            let next = v * k + p * (1.0 - k);
            self.prev = Some(next);
            Some(next)
        } else {
            self.seed_sum += v;
            self.seed_count = self.seed_count.saturating_add(1);
            if self.seed_count == self.period {
                let first = self.seed_sum / (self.period as f64);
                self.prev = Some(first);
                Some(first)
            } else {
                None
            }
        }
    }
}

#[derive(Debug, Clone)]
struct RmaState {
    period: usize,
    prev: Option<f64>,
    seed_sum: f64,
    seed_count: usize,
}

impl RmaState {
    fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            prev: None,
            seed_sum: 0.0,
            seed_count: 0,
        }
    }

    fn step(&mut self, input: Option<f64>) -> Option<f64> {
        let v = input.filter(|x| x.is_finite())?;
        if let Some(p) = self.prev {
            let alpha = 1.0 / (self.period as f64);
            let next = alpha * v + (1.0 - alpha) * p;
            self.prev = Some(next);
            Some(next)
        } else {
            self.seed_sum += v;
            self.seed_count = self.seed_count.saturating_add(1);
            if self.seed_count == self.period {
                let first = self.seed_sum / (self.period as f64);
                self.prev = Some(first);
                Some(first)
            } else {
                None
            }
        }
    }
}

#[derive(Debug, Clone)]
struct RsiState {
    prev_src: Option<f64>,
    avg_gain: RmaState,
    avg_loss: RmaState,
}

impl RsiState {
    fn new(period: usize) -> Self {
        Self {
            prev_src: None,
            avg_gain: RmaState::new(period),
            avg_loss: RmaState::new(period),
        }
    }

    fn step(&mut self, input: Option<f64>) -> Option<f64> {
        let cur = input.filter(|x| x.is_finite());
        let (gain, loss) = match (cur, self.prev_src) {
            (Some(c), Some(p)) => {
                let d = c - p;
                (Some(d.max(0.0)), Some((-d).max(0.0)))
            }
            _ => (None, None),
        };
        self.prev_src = cur;
        let g = self.avg_gain.step(gain);
        let l = self.avg_loss.step(loss);
        match (g, l) {
            (Some(gv), Some(lv)) => {
                if lv <= 1e-12 {
                    if gv <= 1e-12 { Some(50.0) } else { Some(100.0) }
                } else {
                    Some((100.0 - (100.0 / (1.0 + gv / lv))).clamp(0.0, 100.0))
                }
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct MacdState {
    fast: EmaState,
    slow: EmaState,
    signal: EmaState,
}

impl MacdState {
    fn new(fast: usize, slow: usize, signal: usize) -> Self {
        Self {
            fast: EmaState::new(fast),
            slow: EmaState::new(slow),
            signal: EmaState::new(signal),
        }
    }

    fn step(&mut self, input: Option<f64>) -> (Option<f64>, Option<f64>, Option<f64>) {
        let f = self.fast.step(input);
        let s = self.slow.step(input);
        let m = match (f, s) {
            (Some(fv), Some(sv)) => Some(fv - sv),
            _ => None,
        };
        let sig = self.signal.step(m);
        let hist = match (m, sig) {
            (Some(mv), Some(sv)) => Some(mv - sv),
            _ => None,
        };
        (m, sig, hist)
    }
}

#[derive(Debug, Clone)]
enum TaState {
    Ema(EmaState),
    Rma(RmaState),
    Rsi(RsiState),
    Macd(MacdState),
    Window(Vec<Option<f64>>),
    Vwap { cum_pv: f64, cum_v: f64 },
    Cross { prev_a: Option<f64>, prev_b: Option<f64> },
    Atr(Vec<Option<f64>>),
    Supertrend(Vec<Option<f64>>, Vec<Option<i8>>),
}

// ---------------------------------------------------------------------------
// Strategy Order Queue & Broker State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum PendingOrder {
    Entry {
        id: String,
        direction: TradeDirection,
    },
    Close {
        id: Option<String>,
    },
    Exit {
        from_id: Option<String>,
        stop: Option<f64>,
        limit: Option<f64>,
    },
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

#[derive(Debug, Clone)]
struct PlotCollector {
    name: String,
    color_hex: u32,
    overlay: bool,
    values: Vec<Option<f64>>,
}

#[derive(Debug, Clone)]
struct AlertCollector {
    title: String,
    count: usize,
    last_ts: Option<i64>,
}

struct StrategyBroker {
    cash: f64,
    peak_equity: f64,
    max_drawdown: f64,
    total_fees: f64,
    position_fraction: f64,
    fee_bps: f64,
    spread_bps: f64,
    slip_bps: f64,
    funding_bps_per_8h: f64,
    timeframe_seconds: u32,
    allow_short: bool,
    raw_equity: Vec<f64>,
    trades: Vec<BacktestTrade>,
    pos: Option<OpenPosition>,
    pending_orders: Vec<PendingOrder>,
    sl_fills: u32,
    tp_fills: u32,
}

impl StrategyBroker {
    fn new(
        initial_capital: f64,
        config: &BacktestConfig,
        eff_fee_bps: f64,
        timeframe_seconds: u32,
        bar_count: usize,
    ) -> Self {
        Self {
            cash: initial_capital,
            peak_equity: initial_capital,
            max_drawdown: 0.0,
            total_fees: 0.0,
            position_fraction: config.position_fraction,
            fee_bps: eff_fee_bps,
            spread_bps: config.spread_bps.max(0.0),
            slip_bps: config.slip_bps.max(0.0),
            funding_bps_per_8h: config.funding_bps_per_8h.max(0.0),
            timeframe_seconds: timeframe_seconds.max(1),
            allow_short: config.allow_short,
            raw_equity: Vec::with_capacity(bar_count),
            trades: Vec::new(),
            pos: None,
            pending_orders: Vec::new(),
            sl_fills: 0,
            tp_fills: 0,
        }
    }

    fn adverse_fill_price(&self, base_px: f64, side_is_buy: bool) -> f64 {
        let half_spread = self.spread_bps * 0.5 / 10_000.0;
        let slip = self.slip_bps / 10_000.0;
        if side_is_buy {
            base_px * (1.0 + half_spread + slip)
        } else {
            base_px * (1.0 - half_spread - slip)
        }
    }

    fn funding_cost(&self, open: &OpenPosition, exit_bar: usize) -> f64 {
        if self.funding_bps_per_8h <= 0.0 {
            return 0.0;
        }
        match open.direction {
            TradeDirection::Long => {
                let dur_bars = exit_bar.saturating_sub(open.entry_bar).max(1) as f64;
                let hours = (dur_bars * f64::from(self.timeframe_seconds)) / 3_600.0;
                open.entry_price * open.size * (self.funding_bps_per_8h / 10_000.0) * (hours / 8.0)
            }
            TradeDirection::Short => 0.0,
        }
    }

    fn signed_position_size(&self) -> f64 {
        match &self.pos {
            Some(p) => match p.direction {
                TradeDirection::Long => p.size,
                TradeDirection::Short => -p.size,
            },
            None => 0.0,
        }
    }

    fn execute_orders(&mut self, orders: Vec<PendingOrder>, fill_price: f64, bar: &Bar, idx: usize) {
        for order in orders {
            match order {
                PendingOrder::Entry { id, direction } => {
                    let should_close = self.pos.as_ref().is_some_and(|p| p.direction != direction);
                    if should_close
                        && let Some(closed) = self.pos.take()
                    {
                        let exit_fill = self.adverse_fill_price(
                            fill_price,
                            closed.direction == TradeDirection::Short,
                        );
                        let (mut net, fees) = close_position(&closed, exit_fill, self.fee_bps);
                        let funding = self.funding_cost(&closed, idx);
                        net -= funding;
                        self.total_fees += fees + funding;
                        self.cash += net;
                        self.trades
                            .push(closed_trade(&closed, exit_fill, bar.time_ms, idx, net));
                    }
                    if self.pos.is_none()
                        && (direction == TradeDirection::Long || self.allow_short)
                        && fill_price.is_finite()
                        && fill_price > 0.0
                    {
                        let entry_fill = self.adverse_fill_price(
                            fill_price,
                            direction == TradeDirection::Long,
                        );
                        let notional = (self.cash * self.position_fraction).max(0.0);
                        let size = notional / entry_fill;
                        if size > 0.0 {
                            self.pos = Some(OpenPosition {
                                id,
                                direction,
                                entry_price: entry_fill,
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
                PendingOrder::Close { id } => {
                    let matches = match (self.pos.as_ref(), &id) {
                        (Some(_), None) => true,
                        (Some(open), Some(target)) => open.id == *target,
                        (None, _) => false,
                    };
                    if matches
                        && let Some(closed) = self.pos.take()
                    {
                        let exit_fill = self.adverse_fill_price(
                            fill_price,
                            closed.direction == TradeDirection::Short,
                        );
                        let (mut net, fees) = close_position(&closed, exit_fill, self.fee_bps);
                        let funding = self.funding_cost(&closed, idx);
                        net -= funding;
                        self.total_fees += fees + funding;
                        self.cash += net;
                        self.trades
                            .push(closed_trade(&closed, exit_fill, bar.time_ms, idx, net));
                    }
                }
                PendingOrder::Exit {
                    from_id,
                    stop,
                    limit,
                } => {
                    if let Some(open) = self.pos.as_mut()
                        && from_id.as_ref().is_none_or(|fid| fid == &open.id)
                    {
                        if let Some(sp) = stop
                            && sp.is_finite()
                            && sp > 0.0
                        {
                            open.stop_price = Some(sp);
                        }
                        if let Some(lp) = limit
                            && lp.is_finite()
                            && lp > 0.0
                        {
                            open.limit_price = Some(lp);
                        }
                    }
                }
            }
        }
    }

    fn process_bar_open_and_intrabar(&mut self, bar: &Bar, idx: usize) {
        // 1. Fill any orders queued on the previous bar at current bar's open (zero lookahead bias).
        if !self.pending_orders.is_empty() {
            let queued = std::mem::take(&mut self.pending_orders);
            self.execute_orders(queued, bar.open, bar, idx);
        }

        // 2. Update MAE/MFE & check active intrabar SL/TP brackets.
        if let Some(open) = self.pos.as_mut() {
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

            if let Some((raw_exit_px, is_stop)) = check_intrabar_bracket(open, bar)
                && let Some(closed) = self.pos.take()
            {
                let exit_px = if is_stop {
                    self.adverse_fill_price(
                        raw_exit_px,
                        closed.direction == TradeDirection::Short,
                    )
                } else {
                    raw_exit_px
                };
                let (mut net, fees) = close_position(&closed, exit_px, self.fee_bps);
                let funding = self.funding_cost(&closed, idx);
                net -= funding;
                self.total_fees += fees + funding;
                self.cash += net;
                if is_stop {
                    self.sl_fills = self.sl_fills.saturating_add(1);
                } else {
                    self.tp_fills = self.tp_fills.saturating_add(1);
                }
                self.trades
                    .push(closed_trade(&closed, exit_px, bar.time_ms, idx, net));
            }
        }
    }

    fn mark_to_market(&mut self, bar: &Bar) {
        let unrealized = self.pos.as_ref().map_or(0.0, |open| match open.direction {
            TradeDirection::Long => (bar.close - open.entry_price) * open.size,
            TradeDirection::Short => (open.entry_price - bar.close) * open.size,
        });
        let equity_now = self.cash + unrealized;
        self.peak_equity = self.peak_equity.max(equity_now);
        if self.peak_equity > 0.0 {
            let dd = (self.peak_equity - equity_now) / self.peak_equity;
            self.max_drawdown = self.max_drawdown.max(dd);
        }
        self.raw_equity.push(equity_now);
    }

    fn finalize_open_trade(&mut self, bars: &[Bar]) {
        if let (Some(open), Some(last_bar)) = (self.pos.take(), bars.last().copied()) {
            let unrealized = match open.direction {
                TradeDirection::Long => (last_bar.close - open.entry_price) * open.size,
                TradeDirection::Short => (open.entry_price - last_bar.close) * open.size,
            };
            self.trades.push(BacktestTrade {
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
    }
}

// ---------------------------------------------------------------------------
// Public Entry Point
// ---------------------------------------------------------------------------

/// Parses all `input.int`, `input.float`, `input.bool`, and `input.string` metadata from Pine source.
pub fn parse_pine_inputs(source: &str) -> GalerResult<Vec<PineInput>> {
    if source.trim().is_empty() {
        return Ok(Vec::new());
    }
    let stmts = parse_program(source)?;
    Ok(extract_pine_inputs(&stmts))
}

/// Parses and executes a Pine Script v6 strategy or indicator bar-by-bar over `series`.
pub fn run_pine_script(
    series: &BarSeries,
    source: &str,
    config: &BacktestConfig,
    run_token: impl Into<String>,
) -> GalerResult<BacktestResult> {
    let empty = BTreeMap::new();
    run_pine_script_with_inputs(series, source, &empty, config, run_token)
}

/// Parses and executes a Pine Script v6 strategy or indicator with optional `input.*` overrides.
pub fn run_pine_script_with_inputs(
    series: &BarSeries,
    source: &str,
    input_overrides: &BTreeMap<String, PineInputValue>,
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

    let inputs = extract_pine_inputs(&stmts);
    let mut header = HeaderConfig {
        title: "Pine v6 Strategy".to_owned(),
        overlay: true,
        initial_capital: None,
        fee_bps: None,
        process_orders_on_close: false,
    };
    scan_header_config(&stmts, &mut header);

    let eff_capital = header.initial_capital.unwrap_or(config.initial_capital);
    let eff_fee_bps = header.fee_bps.unwrap_or(config.fee_bps);
    if !eff_capital.is_finite() || eff_capital <= 0.0 {
        return Err(GalerError::InvalidInput(
            "strategy initial_capital must be > 0".to_owned(),
        ));
    }

    let broker = StrategyBroker::new(
        eff_capital,
        config,
        eff_fee_bps,
        series.timeframe.seconds,
        bars.len(),
    );

    let mut vm = PineVm::new(&bars, header, broker, input_overrides.clone());
    vm.register_functions(&stmts);

    for bar_idx in 0..bars.len() {
        let Some(&bar) = bars.get(bar_idx) else {
            break;
        };
        vm.begin_bar(bar_idx);
        vm.broker.process_bar_open_and_intrabar(&bar, bar_idx);
        vm.exec_stmts(&stmts, bar_idx)?;

        let bar_orders = std::mem::take(&mut vm.bar_orders);
        if !bar_orders.is_empty() {
            if vm.header.process_orders_on_close {
                vm.broker.execute_orders(bar_orders, bar.close, &bar, bar_idx);
            } else {
                vm.broker.pending_orders.extend(bar_orders);
            }
        }

        vm.broker.mark_to_market(&bar);
        vm.end_bar(bar_idx);
    }

    vm.broker.finalize_open_trade(&bars);

    let mut plots = Vec::with_capacity(vm.plot_order.len());
    for site_id in &vm.plot_order {
        if let Some(collector) = vm.plot_collectors.get(site_id) {
            plots.push(IndicatorPlot {
                name: collector.name.clone(),
                color_hex: collector.color_hex,
                overlay: collector.overlay,
                values: collector.values.clone(),
            });
        }
    }

    let mut logs = Vec::new();
    for site_id in &vm.alert_order {
        if let Some(alert) = vm.alert_collectors.get(site_id) {
            if let Some(ts) = alert.last_ts {
                logs.push(format!(
                    "[Alert] '{}' triggered {} time(s) (last @ {})",
                    alert.title, alert.count, ts
                ));
            } else {
                logs.push(format!("[Alert] '{}' triggered 0 times", alert.title));
            }
        }
    }
    let sl_tp_fills = vm.broker.sl_fills.saturating_add(vm.broker.tp_fills);
    if sl_tp_fills > 0 {
        logs.push(format!(
            "[Pine v6] Intrabar SL/TP exits filled: {} (SL: {}, TP: {})",
            sl_tp_fills, vm.broker.sl_fills, vm.broker.tp_fills
        ));
    }
    logs.push(format!(
        "[Pine v6] Compiled '{}' · {} bars · {} trades · {} plots",
        vm.header.title,
        bars.len(),
        vm.broker.trades.len(),
        plots.len()
    ));

    Ok(finalize_backtest(BacktestFinalizeParams {
        run_token: run_token.into(),
        series,
        bars: &bars,
        initial_capital: eff_capital,
        max_drawdown: vm.broker.max_drawdown,
        total_fees: vm.broker.total_fees,
        raw_equity: &vm.broker.raw_equity,
        trades: vm.broker.trades,
        script_title: vm.header.title,
        inputs,
        plots,
        logs,
    }))
}

fn extract_pine_inputs(stmts: &[Stmt]) -> Vec<PineInput> {
    let mut out = Vec::new();
    for stmt in stmts {
        if let Stmt::VarDecl { name, expr, .. } = stmt
            && let Expr::Call {
                name: fn_name,
                args,
                ..
            } = expr
        {
            let title = positional_or_named(args, 1, "title")
                .and_then(|e| match e {
                    Expr::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| name.clone());
            let min_val = named_arg(args, "minval").and_then(const_expr_f64);
            let max_val = named_arg(args, "maxval").and_then(const_expr_f64);
            let step = named_arg(args, "step").and_then(const_expr_f64);

            let default_value = match fn_name.as_str() {
                "input.int" => positional_or_named(args, 0, "defval")
                    .and_then(const_expr_f64)
                    .map(|v| PineInputValue::Int(v.round() as i64)),
                "input.float" | "input" => positional_or_named(args, 0, "defval")
                    .and_then(const_expr_f64)
                    .map(PineInputValue::Float),
                "input.bool" => positional_or_named(args, 0, "defval").and_then(|e| match e {
                    Expr::Bool(b) => Some(PineInputValue::Bool(*b)),
                    _ => None,
                }),
                "input.string" => positional_or_named(args, 0, "defval").and_then(|e| match e {
                    Expr::Str(s) => Some(PineInputValue::String(s.clone())),
                    _ => None,
                }),
                _ => None,
            };
            if let Some(default_value) = default_value {
                out.push(PineInput {
                    var_name: name.clone(),
                    title,
                    default_value,
                    min_val,
                    max_val,
                    step,
                });
            }
        }
    }
    out
}

fn scan_header_config(stmts: &[Stmt], header: &mut HeaderConfig) {
    for stmt in stmts {
        if let Stmt::Call { name, args, .. } = stmt
            && (name == "strategy" || name == "indicator")
        {
            if let Some(Expr::Str(t)) = positional_or_named(args, 0, "title") {
                header.title = t.clone();
            }
            if let Some(Expr::Bool(b)) = named_arg(args, "overlay") {
                header.overlay = *b;
            }
            if let Some(c) = named_arg(args, "initial_capital").and_then(const_expr_f64) {
                header.initial_capital = Some(c);
            }
            if let Some(bps) = named_arg(args, "fee_bps").and_then(const_expr_f64) {
                header.fee_bps = Some(bps.max(0.0));
            } else if let Some(pct) = named_arg(args, "commission_value").and_then(const_expr_f64) {
                header.fee_bps = Some((pct * 100.0).max(0.0));
            }
            if let Some(Expr::Bool(poc)) = named_arg(args, "process_orders_on_close") {
                header.process_orders_on_close = *poc;
            }
        }
    }
}

fn const_expr_f64(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Number(n) => Some(*n),
        Expr::UnaryNeg(inner) => const_expr_f64(inner).map(|v| -v),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Bar-by-Bar Pine v6 VM
// ---------------------------------------------------------------------------

struct PineVm<'a> {
    bars: &'a [Bar],
    header: HeaderConfig,
    broker: StrategyBroker,
    input_overrides: BTreeMap<String, PineInputValue>,
    vars: BTreeMap<String, VarSlot>,
    locals: Vec<BTreeMap<String, BarVal>>,
    functions: BTreeMap<String, FnDef>,
    ta_states: BTreeMap<Vec<usize>, TaState>,
    expr_histories: BTreeMap<Vec<usize>, Vec<BarVal>>,
    param_histories: BTreeMap<(Vec<usize>, String), Vec<BarVal>>,
    call_stack: Vec<usize>,
    bar_orders: Vec<PendingOrder>,
    plot_collectors: BTreeMap<usize, PlotCollector>,
    plot_order: Vec<usize>,
    alert_collectors: BTreeMap<usize, AlertCollector>,
    alert_order: Vec<usize>,
}

impl<'a> PineVm<'a> {
    fn new(
        bars: &'a [Bar],
        header: HeaderConfig,
        broker: StrategyBroker,
        input_overrides: BTreeMap<String, PineInputValue>,
    ) -> Self {
        Self {
            bars,
            header,
            broker,
            input_overrides,
            vars: BTreeMap::new(),
            locals: Vec::new(),
            functions: BTreeMap::new(),
            ta_states: BTreeMap::new(),
            expr_histories: BTreeMap::new(),
            param_histories: BTreeMap::new(),
            call_stack: Vec::new(),
            bar_orders: Vec::new(),
            plot_collectors: BTreeMap::new(),
            plot_order: Vec::new(),
            alert_collectors: BTreeMap::new(),
            alert_order: Vec::new(),
        }
    }

    fn register_functions(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            if let Stmt::FnDef { name, def } = stmt {
                self.functions.insert(name.clone(), def.clone());
            }
        }
    }

    fn begin_bar(&mut self, _bar_idx: usize) {
        self.bar_orders.clear();
        for slot in self.vars.values_mut() {
            if !slot.is_var {
                slot.current = BarVal::Num(None);
            }
        }
    }

    fn end_bar(&mut self, bar_idx: usize) {
        for slot in self.vars.values_mut() {
            while slot.history.len() < bar_idx {
                slot.history.push(BarVal::Num(None));
            }
            if slot.history.len() == bar_idx {
                slot.history.push(slot.current.clone());
            } else if let Some(entry) = slot.history.get_mut(bar_idx) {
                *entry = slot.current.clone();
            }
        }
    }

    fn state_key(&self, site_id: usize) -> Vec<usize> {
        let mut key = Vec::with_capacity(self.call_stack.len().saturating_add(1));
        key.extend_from_slice(&self.call_stack);
        key.push(site_id);
        key
    }

    fn set_var_decl(&mut self, is_var: bool, name: &str, val: BarVal, bar_idx: usize) {
        // Inside a user-defined function, non-`var` declarations stay local to the call frame.
        if !self.locals.is_empty()
            && !is_var
            && let Some(frame) = self.locals.last_mut()
        {
            frame.insert(name.to_owned(), val);
            return;
        }
        if let Some(slot) = self.vars.get_mut(name) {
            if is_var {
                slot.is_var = true;
                if !slot.initialized {
                    slot.current = val;
                    slot.initialized = true;
                }
            } else {
                slot.current = val;
                slot.initialized = true;
            }
        } else {
            let mut history = Vec::with_capacity(bar_idx.saturating_add(1));
            history.resize(bar_idx, BarVal::Num(None));
            self.vars.insert(
                name.to_owned(),
                VarSlot {
                    is_var,
                    initialized: true,
                    current: val,
                    history,
                },
            );
        }
    }

    fn reassign_var(&mut self, name: &str, val: BarVal, bar_idx: usize) -> GalerResult<()> {
        for frame in self.locals.iter_mut().rev() {
            if let Some(slot) = frame.get_mut(name) {
                *slot = val;
                return Ok(());
            }
        }
        if let Some(slot) = self.vars.get_mut(name) {
            slot.current = val;
            slot.initialized = true;
            Ok(())
        } else {
            // Gracefully initialize if reassigned in a conditional before explicit outer decl
            self.set_var_decl(false, name, val, bar_idx);
            Ok(())
        }
    }

    fn exec_switch(
        &mut self,
        target: Option<&Expr>,
        arms: &[SwitchArm],
        bar_idx: usize,
    ) -> GalerResult<BarVal> {
        if let Some(target_expr) = target {
            let t_val = self.eval_expr(target_expr, bar_idx)?;
            for arm in arms {
                let matched = match &arm.pattern {
                    None => true,
                    Some(pat_expr) => {
                        let p_val = self.eval_expr(pat_expr, bar_idx)?;
                        bar_val_eq(&t_val, &p_val)
                    }
                };
                if matched {
                    return self.exec_stmts(&arm.body, bar_idx);
                }
            }
        } else {
            for arm in arms {
                let matched = match &arm.pattern {
                    None => true,
                    Some(cond_expr) => self.eval_expr(cond_expr, bar_idx)?.as_bool_or_false(),
                };
                if matched {
                    return self.exec_stmts(&arm.body, bar_idx);
                }
            }
        }
        Ok(BarVal::Num(None))
    }

    fn exec_stmts(&mut self, stmts: &[Stmt], bar_idx: usize) -> GalerResult<BarVal> {
        let mut last_val = BarVal::Num(None);
        for stmt in stmts {
            last_val = self.exec_stmt(stmt, bar_idx)?;
        }
        Ok(last_val)
    }

    fn exec_stmt(&mut self, stmt: &Stmt, bar_idx: usize) -> GalerResult<BarVal> {
        match stmt {
            Stmt::FnDef { name, def } => {
                self.functions.insert(name.clone(), def.clone());
                Ok(BarVal::Num(None))
            }
            Stmt::VarDecl { is_var, name, expr } => {
                if *is_var
                    && self
                        .vars
                        .get(name)
                        .is_some_and(|slot| slot.is_var && slot.initialized)
                {
                    let existing = self
                        .vars
                        .get(name)
                        .map_or(BarVal::Num(None), |s| s.current.clone());
                    return Ok(existing);
                }
                let val = if let Some(ov) = self.input_overrides.get(name).cloned()
                    && is_input_call(expr)
                {
                    match ov {
                        PineInputValue::Int(i) => BarVal::Num(Some(i as f64)),
                        PineInputValue::Float(f) => BarVal::Num(Some(f)),
                        PineInputValue::Bool(b) => BarVal::Bool(Some(b)),
                        PineInputValue::String(s) => BarVal::Str(s),
                    }
                } else {
                    self.eval_expr(expr, bar_idx)?
                };
                self.set_var_decl(*is_var, name, val.clone(), bar_idx);
                Ok(val)
            }
            Stmt::Reassign { name, expr } => {
                let val = self.eval_expr(expr, bar_idx)?;
                self.reassign_var(name, val.clone(), bar_idx)?;
                Ok(val)
            }
            Stmt::TupleAssign { names, expr } => {
                let val = self.eval_expr(expr, bar_idx)?;
                match val {
                    BarVal::Tuple(parts) => {
                        for (idx, name) in names.iter().enumerate() {
                            if name == "_" {
                                continue;
                            }
                            let item = parts.get(idx).and_then(|v| *v);
                            self.set_var_decl(false, name, BarVal::Num(item), bar_idx);
                        }
                        Ok(BarVal::Tuple(parts))
                    }
                    BarVal::Num(v) => {
                        if let Some(first) = names.first()
                            && first != "_"
                        {
                            self.set_var_decl(false, first, BarVal::Num(v), bar_idx);
                        }
                        Ok(BarVal::Num(v))
                    }
                    _ => Err(GalerError::InvalidInput(
                        "tuple destructuring requires a multi-output ta.* expression".to_owned(),
                    )),
                }
            }
            Stmt::If {
                branches,
                else_body,
            } => {
                for (cond_expr, body) in branches {
                    if self.eval_expr(cond_expr, bar_idx)?.as_bool_or_false() {
                        return self.exec_stmts(body, bar_idx);
                    }
                }
                if !else_body.is_empty() {
                    return self.exec_stmts(else_body, bar_idx);
                }
                Ok(BarVal::Num(None))
            }
            Stmt::AssignIf {
                is_var,
                is_reassign,
                name,
                branches,
                else_body,
            } => {
                if *is_var
                    && !*is_reassign
                    && self
                        .vars
                        .get(name)
                        .is_some_and(|slot| slot.is_var && slot.initialized)
                {
                    let existing = self
                        .vars
                        .get(name)
                        .map_or(BarVal::Num(None), |s| s.current.clone());
                    return Ok(existing);
                }
                let mut result = BarVal::Num(None);
                let mut matched = false;
                for (cond_expr, body) in branches {
                    if self.eval_expr(cond_expr, bar_idx)?.as_bool_or_false() {
                        result = self.exec_stmts(body, bar_idx)?;
                        matched = true;
                        break;
                    }
                }
                if !matched && !else_body.is_empty() {
                    result = self.exec_stmts(else_body, bar_idx)?;
                }
                if *is_reassign {
                    self.reassign_var(name, result.clone(), bar_idx)?;
                } else {
                    self.set_var_decl(*is_var, name, result.clone(), bar_idx);
                }
                Ok(result)
            }
            Stmt::Switch { target, arms } => self.exec_switch(target.as_ref(), arms, bar_idx),
            Stmt::AssignSwitch {
                is_var,
                is_reassign,
                name,
                target,
                arms,
            } => {
                if *is_var
                    && !*is_reassign
                    && self
                        .vars
                        .get(name)
                        .is_some_and(|slot| slot.is_var && slot.initialized)
                {
                    let existing = self
                        .vars
                        .get(name)
                        .map_or(BarVal::Num(None), |s| s.current.clone());
                    return Ok(existing);
                }
                let result = self.exec_switch(target.as_ref(), arms, bar_idx)?;
                if *is_reassign {
                    self.reassign_var(name, result.clone(), bar_idx)?;
                } else {
                    self.set_var_decl(*is_var, name, result.clone(), bar_idx);
                }
                Ok(result)
            }
            Stmt::For {
                var,
                start,
                end,
                step,
                body,
            } => {
                let start_v = self.eval_expr(start, bar_idx)?.as_f64();
                let end_v = self.eval_expr(end, bar_idx)?.as_f64();
                let (Some(s_f), Some(e_f)) = (start_v, end_v) else {
                    return Ok(BarVal::Num(None));
                };
                if !s_f.is_finite() || !e_f.is_finite() {
                    return Ok(BarVal::Num(None));
                }
                let step_v = match step {
                    Some(se) => self.eval_expr(se, bar_idx)?.as_f64().unwrap_or(1.0),
                    None => {
                        if s_f <= e_f {
                            1.0
                        } else {
                            -1.0
                        }
                    }
                };
                if !step_v.is_finite() || step_v.abs() <= 1e-12 {
                    return Ok(BarVal::Num(None));
                }
                let mut frame = BTreeMap::new();
                frame.insert(var.clone(), BarVal::Num(Some(s_f)));
                self.locals.push(frame);

                let mut cur = s_f;
                let mut iters = 0_usize;
                let mut last_val = BarVal::Num(None);
                let forward = step_v > 0.0;
                while iters < MAX_FOR_ITERS && if forward { cur <= e_f + 1e-9 } else { cur >= e_f - 1e-9 } {
                    if let Some(top) = self.locals.last_mut() {
                        top.insert(var.clone(), BarVal::Num(Some(cur)));
                    }
                    let res = self.exec_stmts(body, bar_idx);
                    match res {
                        Ok(v) => last_val = v,
                        Err(e) => {
                            let _ = self.locals.pop();
                            return Err(e);
                        }
                    }
                    cur += step_v;
                    iters = iters.saturating_add(1);
                }
                let _ = self.locals.pop();
                Ok(last_val)
            }
            Stmt::Call {
                site_id,
                name,
                args,
            } => self.exec_stmt_call(*site_id, name, args, bar_idx),
            Stmt::Expr(expr) => self.eval_expr(expr, bar_idx),
        }
    }

    fn exec_stmt_call(
        &mut self,
        site_id: usize,
        name: &str,
        args: &[CallArg],
        bar_idx: usize,
    ) -> GalerResult<BarVal> {
        match name {
            "strategy" | "indicator" => {
                if bar_idx == 0 {
                    if let Some(title_expr) = positional_or_named(args, 0, "title")
                        && let Ok(BarVal::Str(t)) = self.eval_expr(title_expr, bar_idx)
                    {
                        self.header.title = t;
                    }
                    if let Some(ov_expr) = named_arg(args, "overlay")
                        && let Ok(val) = self.eval_expr(ov_expr, bar_idx)
                        && let Some(b) = val.as_bool()
                    {
                        self.header.overlay = b;
                    }
                    if let Some(poc_expr) = named_arg(args, "process_orders_on_close")
                        && let Ok(val) = self.eval_expr(poc_expr, bar_idx)
                        && let Some(b) = val.as_bool()
                    {
                        self.header.process_orders_on_close = b;
                    }
                }
                Ok(BarVal::Num(None))
            }
            "strategy.entry" => {
                let when_ok = match named_arg(args, "when") {
                    Some(w) => self.eval_expr(w, bar_idx)?.as_bool_or_false(),
                    None => true,
                };
                if !when_ok {
                    return Ok(BarVal::Num(None));
                }
                let id = positional_or_named(args, 0, "id")
                    .and_then(|e| self.eval_expr(e, bar_idx).ok())
                    .and_then(|v| match v {
                        BarVal::Str(s) => Some(s),
                        _ => None,
                    })
                    .unwrap_or_else(|| "Entry".to_owned());
                let dir_expr = positional_or_named(args, 1, "direction").ok_or_else(|| {
                    GalerError::InvalidInput("strategy.entry requires direction".to_owned())
                })?;
                let dir = match self.eval_expr(dir_expr, bar_idx)? {
                    BarVal::Dir(d) => d,
                    BarVal::Str(s) if s.eq_ignore_ascii_case("short") => TradeDirection::Short,
                    _ => TradeDirection::Long,
                };
                self.bar_orders.push(PendingOrder::Entry {
                    id,
                    direction: dir,
                });
                Ok(BarVal::Num(None))
            }
            "strategy.close" => {
                let when_ok = match named_arg(args, "when") {
                    Some(w) => self.eval_expr(w, bar_idx)?.as_bool_or_false(),
                    None => true,
                };
                if !when_ok {
                    return Ok(BarVal::Num(None));
                }
                let id = positional_or_named(args, 0, "id")
                    .and_then(|e| self.eval_expr(e, bar_idx).ok())
                    .and_then(|v| match v {
                        BarVal::Str(s) => Some(s),
                        _ => None,
                    });
                self.bar_orders.push(PendingOrder::Close { id });
                Ok(BarVal::Num(None))
            }
            "strategy.close_all" => {
                let when_ok = match named_arg(args, "when") {
                    Some(w) => self.eval_expr(w, bar_idx)?.as_bool_or_false(),
                    None => true,
                };
                if !when_ok {
                    return Ok(BarVal::Num(None));
                }
                self.bar_orders.push(PendingOrder::Close { id: None });
                Ok(BarVal::Num(None))
            }
            "strategy.exit" => {
                let when_ok = match named_arg(args, "when") {
                    Some(w) => self.eval_expr(w, bar_idx)?.as_bool_or_false(),
                    None => true,
                };
                if !when_ok {
                    return Ok(BarVal::Num(None));
                }
                let from_id = positional_or_named(args, 1, "from_entry")
                    .and_then(|e| self.eval_expr(e, bar_idx).ok())
                    .and_then(|v| match v {
                        BarVal::Str(s) => Some(s),
                        _ => None,
                    });
                let stop = match named_arg(args, "stop") {
                    Some(e) => self.eval_expr(e, bar_idx)?.as_f64(),
                    None => None,
                };
                let limit = match named_arg(args, "limit") {
                    Some(e) => self.eval_expr(e, bar_idx)?.as_f64(),
                    None => None,
                };
                self.bar_orders.push(PendingOrder::Exit {
                    from_id,
                    stop,
                    limit,
                });
                Ok(BarVal::Num(None))
            }
            "plot" => {
                let ser_expr = positional_or_named(args, 0, "series").ok_or_else(|| {
                    GalerError::InvalidInput("plot() requires a series argument".to_owned())
                })?;
                let val = self.eval_expr(ser_expr, bar_idx)?.as_f64();
                if !self.plot_collectors.contains_key(&site_id) {
                    let plot_idx = self.plot_order.len();
                    let plot_name = positional_or_named(args, 1, "title")
                        .and_then(|e| self.eval_expr(e, bar_idx).ok())
                        .and_then(|v| match v {
                            BarVal::Str(s) => Some(s),
                            _ => None,
                        })
                        .unwrap_or_else(|| format!("Plot {}", plot_idx.saturating_add(1)));
                    let color_hex = named_arg(args, "color")
                        .or_else(|| positional_arg(args, 2))
                        .and_then(|e| self.eval_expr(e, bar_idx).ok())
                        .and_then(|v| match v {
                            BarVal::Color(c) => Some(c),
                            _ => None,
                        })
                        .unwrap_or_else(|| default_plot_color(plot_idx));
                    self.plot_order.push(site_id);
                    self.plot_collectors.insert(
                        site_id,
                        PlotCollector {
                            name: plot_name,
                            color_hex,
                            overlay: self.header.overlay,
                            values: vec![None; self.bars.len()],
                        },
                    );
                }
                if let Some(collector) = self.plot_collectors.get_mut(&site_id)
                    && let Some(slot) = collector.values.get_mut(bar_idx)
                {
                    *slot = val.filter(|x| x.is_finite());
                }
                Ok(BarVal::Num(val))
            }
            "alertcondition" => {
                let cond_expr = positional_or_named(args, 0, "condition").ok_or_else(|| {
                    GalerError::InvalidInput("alertcondition() requires condition".to_owned())
                })?;
                let fired = self.eval_expr(cond_expr, bar_idx)?.as_bool_or_false();
                if !self.alert_collectors.contains_key(&site_id) {
                    let title = positional_or_named(args, 1, "title")
                        .and_then(|e| self.eval_expr(e, bar_idx).ok())
                        .and_then(|v| match v {
                            BarVal::Str(s) => Some(s),
                            _ => None,
                        })
                        .unwrap_or_else(|| "Pine Alert".to_owned());
                    self.alert_order.push(site_id);
                    self.alert_collectors.insert(
                        site_id,
                        AlertCollector {
                            title,
                            count: 0,
                            last_ts: None,
                        },
                    );
                }
                if fired
                    && let Some(collector) = self.alert_collectors.get_mut(&site_id)
                {
                    collector.count = collector.count.saturating_add(1);
                    if let Some(bar) = self.bars.get(bar_idx) {
                        collector.last_ts = Some(bar.time_ms);
                    }
                }
                Ok(BarVal::Bool(Some(fired)))
            }
            "hline" | "bgcolor" | "fill" | "plotshape" | "plotchar" | "barcolor" => {
                Ok(BarVal::Num(None))
            }
            _ => match self.eval_call(site_id, name, args, bar_idx) {
                Ok(val) => Ok(val),
                Err(_) if self.call_stack.is_empty() => Ok(BarVal::Num(None)),
                Err(e) => Err(e),
            },
        }
    }

    fn eval_expr(&mut self, expr: &Expr, bar_idx: usize) -> GalerResult<BarVal> {
        match expr {
            Expr::Number(v) => Ok(BarVal::Num(Some(*v))),
            Expr::Bool(b) => Ok(BarVal::Bool(Some(*b))),
            Expr::Na => Ok(BarVal::Num(None)),
            Expr::Str(s) => Ok(BarVal::Str(s.clone())),
            Expr::Color(c) => Ok(BarVal::Color(*c)),
            Expr::Ident(id) => self.resolve_ident(id, bar_idx, 0),
            Expr::UnaryNeg(inner) => {
                let v = self.eval_expr(inner, bar_idx)?.as_f64();
                Ok(BarVal::Num(v.map(|x| -x)))
            }
            Expr::UnaryNot(inner) => {
                let v = self.eval_expr(inner, bar_idx)?.as_bool();
                Ok(BarVal::Bool(v.map(|b| !b)))
            }
            Expr::Binary { op, lhs, rhs } => self.eval_binary(*op, lhs, rhs, bar_idx),
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let pick_then = self.eval_expr(cond, bar_idx)?.as_bool_or_false();
                if pick_then {
                    self.eval_expr(then_expr, bar_idx)
                } else {
                    self.eval_expr(else_expr, bar_idx)
                }
            }
            Expr::Index {
                site_id,
                target,
                offset,
            } => {
                let off_val = self
                    .eval_expr(offset, bar_idx)?
                    .as_f64()
                    .unwrap_or(0.0)
                    .max(0.0)
                    .round() as usize;
                if let Expr::Ident(id) = target.as_ref() {
                    return self.resolve_ident(id, bar_idx, off_val);
                }
                let cur = self.eval_expr(target, bar_idx)?;
                let key = self.state_key(*site_id);
                let hist = self.expr_histories.entry(key).or_default();
                while hist.len() < bar_idx {
                    hist.push(BarVal::Num(None));
                }
                if hist.len() == bar_idx {
                    hist.push(cur.clone());
                } else if let Some(slot) = hist.get_mut(bar_idx) {
                    *slot = cur.clone();
                }
                if off_val == 0 {
                    Ok(cur)
                } else if bar_idx >= off_val {
                    Ok(hist
                        .get(bar_idx - off_val)
                        .cloned()
                        .unwrap_or(BarVal::Num(None)))
                } else {
                    Ok(BarVal::Num(None))
                }
            }
            Expr::Call {
                site_id,
                name,
                args,
            } => self.eval_call(*site_id, name, args, bar_idx),
        }
    }

    fn resolve_ident(&mut self, id: &str, bar_idx: usize, offset: usize) -> GalerResult<BarVal> {
        if offset == 0 {
            for frame in self.locals.iter().rev() {
                if let Some(v) = frame.get(id) {
                    return Ok(v.clone());
                }
            }
        } else if !self.call_stack.is_empty()
            && let Some(hist) = self.param_histories.get(&(self.call_stack.clone(), id.to_owned()))
        {
            return if bar_idx >= offset {
                Ok(hist
                    .get(bar_idx - offset)
                    .cloned()
                    .unwrap_or(BarVal::Num(None)))
            } else {
                Ok(BarVal::Num(None))
            };
        }
        if let Some(slot) = self.vars.get(id) {
            if offset == 0 {
                return Ok(slot.current.clone());
            }
            return if bar_idx >= offset {
                Ok(slot
                    .history
                    .get(bar_idx - offset)
                    .cloned()
                    .unwrap_or(BarVal::Num(None)))
            } else {
                Ok(BarVal::Num(None))
            };
        }
        if id == "ta.vwap" {
            let vwap_site = usize::MAX - 1;
            let key = self.state_key(vwap_site);
            let target_idx = bar_idx.checked_sub(offset);
            let Some(t_idx) = target_idx else {
                return Ok(BarVal::Num(None));
            };
            if offset == 0 {
                let Some(b) = self.bars.get(bar_idx) else {
                    return Ok(BarVal::Num(None));
                };
                let tp = (b.high + b.low + b.close) / 3.0;
                let vol = b.volume.max(0.0);
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert(TaState::Vwap { cum_pv: 0.0, cum_v: 0.0 });
                let val = if let TaState::Vwap { cum_pv, cum_v } = state {
                    *cum_pv += tp * vol;
                    *cum_v += vol;
                    if *cum_v > 0.0 {
                        Some(*cum_pv / *cum_v)
                    } else {
                        Some(tp)
                    }
                } else {
                    None
                };
                return Ok(BarVal::Num(val));
            }
            let mut cum_pv = 0.0_f64;
            let mut cum_v = 0.0_f64;
            for b in self.bars.iter().take(t_idx.saturating_add(1)) {
                let tp = (b.high + b.low + b.close) / 3.0;
                let vol = b.volume.max(0.0);
                cum_pv += tp * vol;
                cum_v += vol;
            }
            let v = if cum_v > 0.0 {
                Some(cum_pv / cum_v)
            } else {
                self.bars
                    .get(t_idx)
                    .map(|b| (b.high + b.low + b.close) / 3.0)
            };
            return Ok(BarVal::Num(v));
        }

        let target_bar = bar_idx.checked_sub(offset).and_then(|i| self.bars.get(i));
        match id {
            "open" => Ok(BarVal::Num(target_bar.map(|b| b.open))),
            "high" => Ok(BarVal::Num(target_bar.map(|b| b.high))),
            "low" => Ok(BarVal::Num(target_bar.map(|b| b.low))),
            "close" => Ok(BarVal::Num(target_bar.map(|b| b.close))),
            "volume" => Ok(BarVal::Num(target_bar.map(|b| b.volume))),
            "hl2" => Ok(BarVal::Num(target_bar.map(|b| (b.high + b.low) * 0.5))),
            "hlc3" => Ok(BarVal::Num(
                target_bar.map(|b| (b.high + b.low + b.close) / 3.0),
            )),
            "ohlc4" => Ok(BarVal::Num(
                target_bar.map(|b| (b.open + b.high + b.low + b.close) * 0.25),
            )),
            "bar_index" => Ok(BarVal::Num(
                bar_idx.checked_sub(offset).map(|i| i as f64),
            )),
            "strategy.position_size" => Ok(BarVal::Num(Some(self.broker.signed_position_size()))),
            "strategy.long" => Ok(BarVal::Dir(TradeDirection::Long)),
            "strategy.short" => Ok(BarVal::Dir(TradeDirection::Short)),
            "color.aqua" | "color.teal" => Ok(BarVal::Color(0x005C_DCF5)),
            "color.orange" => Ok(BarVal::Color(0x00FF_9800)),
            "color.green" | "color.lime" => Ok(BarVal::Color(0x0022_AB94)),
            "color.red" | "color.maroon" => Ok(BarVal::Color(0x00F9_5F6B)),
            "color.blue" | "color.navy" => Ok(BarVal::Color(0x0029_62FF)),
            "color.purple" | "color.fuchsia" => Ok(BarVal::Color(0x00A8_55F7)),
            "color.yellow" => Ok(BarVal::Color(0x00F5_9E0B)),
            "color.white" | "color.silver" => Ok(BarVal::Color(0x00E5_E7EB)),
            "color.gray" | "color.grey" => Ok(BarVal::Color(0x008A_8D96)),
            other => Err(GalerError::InvalidInput(format!(
                "unknown Pine identifier: '{other}'"
            ))),
        }
    }

    fn eval_binary(
        &mut self,
        op: BinOp,
        lhs: &Expr,
        rhs: &Expr,
        bar_idx: usize,
    ) -> GalerResult<BarVal> {
        match op {
            BinOp::And | BinOp::Or => {
                let av = self.eval_expr(lhs, bar_idx)?.as_bool();
                let bv = self.eval_expr(rhs, bar_idx)?.as_bool();
                let res = match (av, bv) {
                    (Some(x), Some(y)) => Some(if op == BinOp::And { x && y } else { x || y }),
                    (Some(false), None) | (None, Some(false)) if op == BinOp::And => Some(false),
                    (Some(true), None) | (None, Some(true)) if op == BinOp::Or => Some(true),
                    _ => Some(false),
                };
                Ok(BarVal::Bool(res))
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let av = self.eval_expr(lhs, bar_idx)?.as_f64();
                let bv = self.eval_expr(rhs, bar_idx)?.as_f64();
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
                        BinOp::Rem => {
                            if y.abs() > 1e-12 {
                                Some(x % y)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    },
                    _ => None,
                };
                Ok(BarVal::Num(res))
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let lv = self.eval_expr(lhs, bar_idx)?;
                let rv = self.eval_expr(rhs, bar_idx)?;
                if let (BarVal::Str(ls), BarVal::Str(rs)) = (&lv, &rv) {
                    let cmp = match op {
                        BinOp::Eq => ls == rs,
                        BinOp::Ne => ls != rs,
                        _ => false,
                    };
                    return Ok(BarVal::Bool(Some(cmp)));
                }
                let res = match (lv.as_f64(), rv.as_f64()) {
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
                Ok(BarVal::Bool(res))
            }
        }
    }

    fn eval_len_arg(
        &mut self,
        args: &[CallArg],
        pos: usize,
        key: &str,
        default_len: usize,
        bar_idx: usize,
    ) -> GalerResult<usize> {
        match positional_or_named(args, pos, key) {
            Some(e) => {
                let v = self
                    .eval_expr(e, bar_idx)?
                    .as_f64()
                    .unwrap_or(default_len as f64);
                Ok(v.round().max(1.0) as usize)
            }
            None => Ok(default_len),
        }
    }

    fn eval_f64_arg(
        &mut self,
        args: &[CallArg],
        pos: usize,
        key: &str,
        default_val: f64,
        bar_idx: usize,
    ) -> GalerResult<f64> {
        match positional_or_named(args, pos, key) {
            Some(e) => Ok(self.eval_expr(e, bar_idx)?.as_f64().unwrap_or(default_val)),
            None => Ok(default_val),
        }
    }

    fn eval_call(
        &mut self,
        site_id: usize,
        name: &str,
        args: &[CallArg],
        bar_idx: usize,
    ) -> GalerResult<BarVal> {
        // User-defined function dispatch
        if let Some(def) = self.functions.get(name).cloned() {
            if self.call_stack.len() >= MAX_CALL_DEPTH {
                return Err(GalerError::InvalidInput(format!(
                    "Pine function recursion limit exceeded calling '{name}'"
                )));
            }
            let mut frame = BTreeMap::new();
            for (idx, param) in def.params.iter().enumerate() {
                let val = if let Some(arg_expr) = positional_or_named(args, idx, &param.name) {
                    self.eval_expr(arg_expr, bar_idx)?
                } else if let Some(default_expr) = &param.default {
                    self.eval_expr(default_expr, bar_idx)?
                } else {
                    BarVal::Num(None)
                };
                frame.insert(param.name.clone(), val);
            }
            self.call_stack.push(site_id);
            let stack_key = self.call_stack.clone();
            for (param_name, val) in &frame {
                let hist = self
                    .param_histories
                    .entry((stack_key.clone(), param_name.clone()))
                    .or_default();
                while hist.len() < bar_idx {
                    hist.push(BarVal::Num(None));
                }
                if hist.len() == bar_idx {
                    hist.push(val.clone());
                } else if let Some(slot) = hist.get_mut(bar_idx) {
                    *slot = val.clone();
                }
            }
            self.locals.push(frame);
            let res = self.exec_stmts(&def.body, bar_idx);
            let _ = self.locals.pop();
            let _ = self.call_stack.pop();
            return res;
        }

        let key = self.state_key(site_id);

        match name {
            "input.int" | "input.float" | "input" => {
                let expr = positional_or_named(args, 0, "defval").ok_or_else(|| {
                    GalerError::InvalidInput(format!("{name}() requires default value"))
                })?;
                let v = self.eval_expr(expr, bar_idx)?.as_f64().unwrap_or(0.0);
                Ok(BarVal::Num(Some(v)))
            }
            "input.bool" => {
                let expr = positional_or_named(args, 0, "defval").ok_or_else(|| {
                    GalerError::InvalidInput("input.bool() requires default value".to_owned())
                })?;
                let b = self.eval_expr(expr, bar_idx)?.as_bool().unwrap_or(false);
                Ok(BarVal::Bool(Some(b)))
            }
            "input.string" => {
                let expr = positional_or_named(args, 0, "defval").ok_or_else(|| {
                    GalerError::InvalidInput("input.string() requires default value".to_owned())
                })?;
                let s = match self.eval_expr(expr, bar_idx)? {
                    BarVal::Str(v) => v,
                    other => format!("{other:?}"),
                };
                Ok(BarVal::Str(s))
            }
            "ta.ema" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.ema requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 14, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Ema(EmaState::new(len)));
                let val = if let TaState::Ema(st) = state {
                    st.step(src)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.rma" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.rma requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 14, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Rma(RmaState::new(len)));
                let val = if let TaState::Rma(st) = state {
                    st.step(src)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.sma" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.sma requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 14, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Window(Vec::new()));
                let val = if let TaState::Window(buf) = state {
                    buf.push(src);
                    window_sma(buf, len)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.wma" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.wma requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 14, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Window(Vec::new()));
                let val = if let TaState::Window(buf) = state {
                    buf.push(src);
                    window_wma(buf, len)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.stdev" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.stdev requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 14, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Window(Vec::new()));
                let val = if let TaState::Window(buf) = state {
                    buf.push(src);
                    window_stdev(buf, len)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.rsi" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.rsi requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 14, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Rsi(RsiState::new(len)));
                let val = if let TaState::Rsi(st) = state {
                    st.step(src)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.atr" => {
                let len = self.eval_len_arg(args, 0, "length", 14, bar_idx)?;
                let bars = self.bars;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Atr(atr(bars, len)));
                let val = if let TaState::Atr(series) = state {
                    series.get(bar_idx).and_then(|v| *v)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.highest" => {
                let (src, len) = if positional_arg(args, 1).is_some() {
                    let s_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.highest requires source".to_owned())
                    })?;
                    (
                        self.eval_expr(s_e, bar_idx)?.as_f64(),
                        self.eval_len_arg(args, 1, "length", 14, bar_idx)?,
                    )
                } else {
                    let h = self.bars.get(bar_idx).map(|b| b.high);
                    (h, self.eval_len_arg(args, 0, "length", 14, bar_idx)?)
                };
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Window(Vec::new()));
                let val = if let TaState::Window(buf) = state {
                    buf.push(src);
                    window_extreme(buf, len, true)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.lowest" => {
                let (src, len) = if positional_arg(args, 1).is_some() {
                    let s_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                        GalerError::InvalidInput("ta.lowest requires source".to_owned())
                    })?;
                    (
                        self.eval_expr(s_e, bar_idx)?.as_f64(),
                        self.eval_len_arg(args, 1, "length", 14, bar_idx)?,
                    )
                } else {
                    let l = self.bars.get(bar_idx).map(|b| b.low);
                    (l, self.eval_len_arg(args, 0, "length", 14, bar_idx)?)
                };
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Window(Vec::new()));
                let val = if let TaState::Window(buf) = state {
                    buf.push(src);
                    window_extreme(buf, len, false)
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.vwap" => {
                let src = match positional_or_named(args, 0, "source") {
                    Some(e) => self.eval_expr(e, bar_idx)?.as_f64(),
                    None => self
                        .bars
                        .get(bar_idx)
                        .map(|b| (b.high + b.low + b.close) / 3.0),
                };
                let vol = self
                    .bars
                    .get(bar_idx)
                    .map_or(0.0, |b| if b.volume.is_finite() { b.volume.max(0.0) } else { 0.0 });
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert(TaState::Vwap { cum_pv: 0.0, cum_v: 0.0 });
                let val = if let TaState::Vwap { cum_pv, cum_v } = state {
                    if let Some(p) = src.filter(|x| x.is_finite()) {
                        *cum_pv += p * vol;
                        *cum_v += vol;
                        if *cum_v > 0.0 {
                            Some(*cum_pv / *cum_v)
                        } else {
                            Some(p)
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "ta.crossover" | "ta.crossunder" | "ta.cross" => {
                let a_e = positional_or_named(args, 0, "source1").ok_or_else(|| {
                    GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                })?;
                let b_e = positional_or_named(args, 1, "source2").ok_or_else(|| {
                    GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                })?;
                let ca = self.eval_expr(a_e, bar_idx)?.as_f64();
                let cb = self.eval_expr(b_e, bar_idx)?.as_f64();
                let state = self.ta_states.entry(key).or_insert(TaState::Cross {
                    prev_a: None,
                    prev_b: None,
                });
                let flag = if let TaState::Cross { prev_a, prev_b } = state {
                    let res = match (*prev_a, *prev_b, ca, cb) {
                        (Some(pa), Some(pb), Some(a), Some(b)) => match name {
                            "ta.crossover" => pa <= pb && a > b,
                            "ta.crossunder" => pa >= pb && a < b,
                            _ => (pa <= pb && a > b) || (pa >= pb && a < b),
                        },
                        _ => false,
                    };
                    *prev_a = ca;
                    *prev_b = cb;
                    res
                } else {
                    false
                };
                Ok(BarVal::Bool(Some(flag)))
            }
            "ta.macd" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.macd requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let fast = self.eval_len_arg(args, 1, "fastlen", 12, bar_idx)?;
                let slow = self.eval_len_arg(args, 2, "slowlen", 26, bar_idx)?;
                let sig = self.eval_len_arg(args, 3, "siglen", 9, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Macd(MacdState::new(fast, slow, sig)));
                let (m, s, h) = if let TaState::Macd(st) = state {
                    st.step(src)
                } else {
                    (None, None, None)
                };
                Ok(BarVal::Tuple(vec![m, s, h]))
            }
            "ta.supertrend" => {
                let factor = self.eval_f64_arg(args, 0, "factor", 3.0, bar_idx)?;
                let atr_len = self.eval_len_arg(args, 1, "atrPeriod", 10, bar_idx)?;
                let bars = self.bars;
                let state = self.ta_states.entry(key).or_insert_with(|| {
                    let (st_vals, dirs) = supertrend(bars, atr_len, factor);
                    TaState::Supertrend(st_vals, dirs)
                });
                let (st, dir) = if let TaState::Supertrend(st_vals, dirs) = state {
                    (
                        st_vals.get(bar_idx).and_then(|v| *v),
                        dirs.get(bar_idx).and_then(|d| *d).map(f64::from),
                    )
                } else {
                    (None, None)
                };
                Ok(BarVal::Tuple(vec![st, dir]))
            }
            "ta.bb" => {
                let src_e = positional_or_named(args, 0, "series").ok_or_else(|| {
                    GalerError::InvalidInput("ta.bb requires series".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 20, bar_idx)?;
                let mult = self.eval_f64_arg(args, 2, "mult", 2.0, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Window(Vec::new()));
                let (mid, up, dn) = if let TaState::Window(buf) = state {
                    buf.push(src);
                    let m = window_sma(buf, len);
                    let sd = window_stdev(buf, len);
                    match (m, sd) {
                        (Some(mv), Some(sv)) => (Some(mv), Some(mv + mult * sv), Some(mv - mult * sv)),
                        _ => (m, None, None),
                    }
                } else {
                    (None, None, None)
                };
                Ok(BarVal::Tuple(vec![mid, up, dn]))
            }
            "ta.change" => {
                let src_e = positional_or_named(args, 0, "source").ok_or_else(|| {
                    GalerError::InvalidInput("ta.change requires source".to_owned())
                })?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let len = self.eval_len_arg(args, 1, "length", 1, bar_idx)?;
                let state = self
                    .ta_states
                    .entry(key)
                    .or_insert_with(|| TaState::Window(Vec::new()));
                let val = if let TaState::Window(buf) = state {
                    buf.push(src);
                    if buf.len() > len {
                        let prev = buf.get(buf.len() - 1 - len).and_then(|v| *v);
                        match (src, prev) {
                            (Some(c), Some(p)) => Some(c - p),
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                Ok(BarVal::Num(val))
            }
            "math.abs" => {
                let e = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput("math.abs requires argument".to_owned())
                })?;
                Ok(BarVal::Num(self.eval_expr(e, bar_idx)?.as_f64().map(f64::abs)))
            }
            "math.sqrt" => {
                let e = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput("math.sqrt requires argument".to_owned())
                })?;
                Ok(BarVal::Num(
                    self.eval_expr(e, bar_idx)?
                        .as_f64()
                        .filter(|v| *v >= 0.0)
                        .map(f64::sqrt),
                ))
            }
            "math.log" => {
                let e = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput("math.log requires argument".to_owned())
                })?;
                Ok(BarVal::Num(
                    self.eval_expr(e, bar_idx)?
                        .as_f64()
                        .filter(|v| *v > 0.0)
                        .map(f64::ln),
                ))
            }
            "math.log10" => {
                let e = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput("math.log10 requires argument".to_owned())
                })?;
                Ok(BarVal::Num(
                    self.eval_expr(e, bar_idx)?
                        .as_f64()
                        .filter(|v| *v > 0.0)
                        .map(f64::log10),
                ))
            }
            "math.exp" => {
                let e = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput("math.exp requires argument".to_owned())
                })?;
                Ok(BarVal::Num(
                    self.eval_expr(e, bar_idx)?
                        .as_f64()
                        .map(f64::exp)
                        .filter(|v| v.is_finite()),
                ))
            }
            "math.round" | "math.floor" | "math.ceil" => {
                let e = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput(format!("{name} requires argument"))
                })?;
                let v = self.eval_expr(e, bar_idx)?.as_f64().map(|x| match name {
                    "math.floor" => x.floor(),
                    "math.ceil" => x.ceil(),
                    _ => x.round(),
                });
                Ok(BarVal::Num(v))
            }
            "math.pow" => {
                let a = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput("math.pow requires 2 arguments".to_owned())
                })?;
                let b = positional_arg(args, 1).ok_or_else(|| {
                    GalerError::InvalidInput("math.pow requires 2 arguments".to_owned())
                })?;
                let res = match (
                    self.eval_expr(a, bar_idx)?.as_f64(),
                    self.eval_expr(b, bar_idx)?.as_f64(),
                ) {
                    (Some(x), Some(y)) => {
                        let p = x.powf(y);
                        if p.is_finite() { Some(p) } else { None }
                    }
                    _ => None,
                };
                Ok(BarVal::Num(res))
            }
            "math.max" | "math.min" => {
                let a = positional_arg(args, 0).ok_or_else(|| {
                    GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                })?;
                let b = positional_arg(args, 1).ok_or_else(|| {
                    GalerError::InvalidInput(format!("{name} requires 2 arguments"))
                })?;
                let is_max = name == "math.max";
                let res = match (
                    self.eval_expr(a, bar_idx)?.as_f64(),
                    self.eval_expr(b, bar_idx)?.as_f64(),
                ) {
                    (Some(x), Some(y)) => Some(if is_max { x.max(y) } else { x.min(y) }),
                    _ => None,
                };
                Ok(BarVal::Num(res))
            }
            "math.avg" => {
                if args.is_empty() {
                    return Ok(BarVal::Num(None));
                }
                let mut sum = 0.0_f64;
                let mut cnt = 0_usize;
                for arg in args {
                    if let Some(v) = self.eval_expr(&arg.value, bar_idx)?.as_f64() {
                        sum += v;
                        cnt = cnt.saturating_add(1);
                    } else {
                        return Ok(BarVal::Num(None));
                    }
                }
                Ok(BarVal::Num(if cnt > 0 {
                    Some(sum / (cnt as f64))
                } else {
                    None
                }))
            }
            "nz" => {
                let src_e = positional_or_named(args, 0, "source")
                    .ok_or_else(|| GalerError::InvalidInput("nz() requires source".to_owned()))?;
                let src = self.eval_expr(src_e, bar_idx)?.as_f64();
                let repl = match positional_or_named(args, 1, "replacement") {
                    Some(e) => self.eval_expr(e, bar_idx)?.as_f64(),
                    None => Some(0.0),
                };
                Ok(BarVal::Num(src.or(repl).or(Some(0.0))))
            }
            "na" => {
                let src_e = positional_arg(args, 0)
                    .ok_or_else(|| GalerError::InvalidInput("na() requires argument".to_owned()))?;
                let val = self.eval_expr(src_e, bar_idx)?;
                Ok(BarVal::Bool(Some(val.is_na())))
            }
            "color.new" => {
                let base = positional_arg(args, 0)
                    .and_then(|e| self.eval_expr(e, bar_idx).ok())
                    .and_then(|v| match v {
                        BarVal::Color(c) => Some(c),
                        _ => None,
                    })
                    .unwrap_or(0x005C_DCF5);
                Ok(BarVal::Color(base))
            }
            other => Err(GalerError::InvalidInput(format!(
                "unsupported Pine function: '{other}'"
            ))),
        }
    }
}

fn is_input_call(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Call { name, .. }
            if matches!(
                name.as_str(),
                "input" | "input.int" | "input.float" | "input.bool" | "input.string"
            )
    )
}

fn bar_val_eq(a: &BarVal, b: &BarVal) -> bool {
    match (a, b) {
        (BarVal::Str(x), BarVal::Str(y)) => x == y,
        (BarVal::Bool(Some(x)), BarVal::Bool(Some(y))) => x == y,
        (BarVal::Dir(x), BarVal::Dir(y)) => x == y,
        (BarVal::Color(x), BarVal::Color(y)) => x == y,
        _ => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= 1e-12,
            _ => false,
        },
    }
}

fn window_sma(buf: &[Option<f64>], period: usize) -> Option<f64> {
    if period == 0 || buf.len() < period {
        return None;
    }
    let slice = buf.get(buf.len() - period..)?;
    let mut sum = 0.0_f64;
    for item in slice {
        let v = (*item)?;
        if !v.is_finite() {
            return None;
        }
        sum += v;
    }
    Some(sum / (period as f64))
}

fn window_wma(buf: &[Option<f64>], period: usize) -> Option<f64> {
    if period == 0 || buf.len() < period {
        return None;
    }
    let slice = buf.get(buf.len() - period..)?;
    let weight_sum = (period as f64) * ((period as f64) + 1.0) * 0.5;
    let mut acc = 0.0_f64;
    for (idx, item) in slice.iter().enumerate() {
        let v = (*item)?;
        if !v.is_finite() {
            return None;
        }
        acc += v * ((idx + 1) as f64);
    }
    Some(acc / weight_sum)
}

fn window_stdev(buf: &[Option<f64>], period: usize) -> Option<f64> {
    let mean = window_sma(buf, period)?;
    let slice = buf.get(buf.len() - period..)?;
    let mut var = 0.0_f64;
    for item in slice {
        let v = (*item)?;
        if !v.is_finite() {
            return None;
        }
        let d = v - mean;
        var += d * d;
    }
    Some((var / (period as f64)).sqrt())
}

fn window_extreme(buf: &[Option<f64>], period: usize, highest: bool) -> Option<f64> {
    if period == 0 || buf.len() < period {
        return None;
    }
    let slice = buf.get(buf.len() - period..)?;
    let mut best = if highest {
        f64::NEG_INFINITY
    } else {
        f64::INFINITY
    };
    for item in slice {
        let v = (*item)?;
        if !v.is_finite() {
            return None;
        }
        best = if highest { best.max(v) } else { best.min(v) };
    }
    if best.is_finite() { Some(best) } else { None }
}

// ---------------------------------------------------------------------------
// Bracket & Trade Helpers
// ---------------------------------------------------------------------------

fn check_intrabar_bracket(open: &OpenPosition, bar: &Bar) -> Option<(f64, bool)> {
    // Conservative ordering: stop-loss checked before take-profit if both hit within the same bar.
    // Take-profit fills strictly at the exact limit price `lp` (zero phantom gap bonus).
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
                return Some((lp, false));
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
                return Some((lp, false));
            }
            None
        }
    }
}

fn close_position(open: &OpenPosition, exit_price: f64, fee_bps: f64) -> (f64, f64) {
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

// ---------------------------------------------------------------------------
// Preprocessor (Multiline Continuation), Lexer & Block-Structured Parser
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

fn delimiter_balance(tokens: &[Token]) -> isize {
    let mut depth = 0_isize;
    for tok in tokens {
        match tok {
            Token::LParen | Token::LBracket => depth = depth.saturating_add(1),
            Token::RParen | Token::RBracket => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

fn ends_with_continuation(tokens: &[Token]) -> bool {
    match tokens.last() {
        Some(
            Token::Comma
            | Token::Plus
            | Token::Minus
            | Token::Star
            | Token::Slash
            | Token::Percent
            | Token::Question
            | Token::Colon
            | Token::Assign
            | Token::Reassign
            | Token::PlusAssign
            | Token::MinusAssign
            | Token::StarAssign
            | Token::SlashAssign,
        ) => true,
        Some(Token::Ident(kw)) => matches!(kw.as_str(), "and" | "or"),
        _ => false,
    }
}

fn starts_with_continuation(tokens: &[Token]) -> bool {
    match tokens.first() {
        Some(
            Token::Question
            | Token::Colon
            | Token::Plus
            | Token::Minus
            | Token::Star
            | Token::Slash
            | Token::Percent,
        ) => true,
        Some(Token::Ident(kw)) => matches!(kw.as_str(), "and" | "or"),
        _ => false,
    }
}

struct LogicalLine {
    indent: usize,
    tokens: Vec<Token>,
}

fn build_logical_lines(source: &str) -> GalerResult<Vec<LogicalLine>> {
    let mut raw_lines: Vec<(usize, Vec<Token>)> = Vec::new();
    for raw_line in source.lines() {
        let stripped = strip_line_comment(raw_line);
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = leading_indent(stripped);
        let tokens = tokenize(trimmed)?;
        if !tokens.is_empty() {
            raw_lines.push((indent, tokens));
        }
    }

    let mut out: Vec<LogicalLine> = Vec::new();
    let mut idx = 0_usize;
    while idx < raw_lines.len() {
        let Some((base_indent, first_tokens)) = raw_lines.get(idx) else {
            break;
        };
        let base_indent = *base_indent;
        let mut combined = first_tokens.clone();
        let mut open_depth = delimiter_balance(&combined);
        idx = idx.saturating_add(1);

        while idx < raw_lines.len() {
            let Some((next_indent, next_tokens)) = raw_lines.get(idx) else {
                break;
            };
            let must_continue = open_depth > 0
                || ends_with_continuation(&combined)
                || (*next_indent > base_indent && starts_with_continuation(next_tokens));
            if !must_continue {
                break;
            }
            open_depth = open_depth.saturating_add(delimiter_balance(next_tokens));
            combined.extend(next_tokens.iter().cloned());
            idx = idx.saturating_add(1);
        }

        out.push(LogicalLine {
            indent: base_indent,
            tokens: combined,
        });
    }
    Ok(out)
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
                    out.push(Token::Reassign);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Colon);
                    i = i.saturating_add(1);
                }
            }
            '+' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::PlusAssign);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Plus);
                    i = i.saturating_add(1);
                }
            }
            '-' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::MinusAssign);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Minus);
                    i = i.saturating_add(1);
                }
            }
            '*' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::StarAssign);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Star);
                    i = i.saturating_add(1);
                }
            }
            '/' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::SlashAssign);
                    i = i.saturating_add(2);
                } else {
                    out.push(Token::Slash);
                    i = i.saturating_add(1);
                }
            }
            '%' => {
                out.push(Token::Percent);
                i = i.saturating_add(1);
            }
            '=' => {
                if chars.get(i + 1) == Some(&'=') {
                    out.push(Token::Eq);
                    i = i.saturating_add(2);
                } else if chars.get(i + 1) == Some(&'>') {
                    out.push(Token::FatArrow);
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
                let val = num.parse::<f64>().map_err(|e| {
                    GalerError::InvalidInput(format!("invalid number '{num}': {e}"))
                })?;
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
    let lines = build_logical_lines(source)?;
    let mut pos = 0_usize;
    let mut next_site_id = 1_usize;
    parse_block(&lines, &mut pos, 0, &mut next_site_id)
}

fn parse_block(
    lines: &[LogicalLine],
    pos: &mut usize,
    min_indent: usize,
    next_site_id: &mut usize,
) -> GalerResult<Vec<Stmt>> {
    let mut stmts = Vec::new();
    while let Some(line) = lines.get(*pos) {
        if line.indent < min_indent {
            break;
        }
        let line_indent = line.indent;
        let tokens = &line.tokens;

        // 1. User-defined function: `fnName(p1, p2) => ...`
        if let Some((fn_name, params, tail_tokens)) = try_parse_fn_header(tokens, next_site_id)? {
            *pos = pos.saturating_add(1);
            let body = if !tail_tokens.is_empty() {
                vec![parse_single_stmt(tail_tokens, next_site_id, true)?]
            } else {
                parse_indented_children(lines, pos, line_indent, next_site_id)?
            };
            stmts.push(Stmt::FnDef {
                name: fn_name,
                def: FnDef { params, body },
            });
            continue;
        }

        // 2. `if` / `else if` / `else`
        if matches!(tokens.first(), Some(Token::Ident(k)) if k == "if") {
            let (branches, else_body) =
                parse_if_chain(lines, pos, line_indent, tokens, next_site_id)?;
            stmts.push(Stmt::If {
                branches,
                else_body,
            });
            continue;
        }

        // 2b. `switch [target]`
        if matches!(tokens.first(), Some(Token::Ident(k)) if k == "switch") {
            let (target, arms) = parse_switch_stmt(lines, pos, line_indent, tokens, next_site_id)?;
            stmts.push(Stmt::Switch { target, arms });
            continue;
        }

        // 3. `for <var> = <start> to <end> [by <step>]`
        if matches!(tokens.first(), Some(Token::Ident(k)) if k == "for") {
            let stmt = parse_for_stmt(lines, pos, line_indent, tokens, next_site_id)?;
            stmts.push(stmt);
            continue;
        }

        // 4. `name = if <cond>` / `name := if <cond>` (Pine if-expression assignment)
        if let Some((is_var, is_reassign, name, if_tokens)) = try_split_assign_kw(tokens, "if") {
            let (branches, else_body) =
                parse_if_chain(lines, pos, line_indent, if_tokens, next_site_id)?;
            stmts.push(Stmt::AssignIf {
                is_var,
                is_reassign,
                name,
                branches,
                else_body,
            });
            continue;
        }

        // 4b. `name = switch [target]` / `name := switch [target]` (Pine switch-expression assignment)
        if let Some((is_var, is_reassign, name, sw_tokens)) = try_split_assign_kw(tokens, "switch")
        {
            let (target, arms) =
                parse_switch_stmt(lines, pos, line_indent, sw_tokens, next_site_id)?;
            stmts.push(Stmt::AssignSwitch {
                is_var,
                is_reassign,
                name,
                target,
                arms,
            });
            continue;
        }

        // 5. Standalone `else` outside an `if`
        if matches!(tokens.first(), Some(Token::Ident(k)) if k == "else") {
            return Err(GalerError::InvalidInput(
                "unexpected 'else' without matching 'if' in Pine script".to_owned(),
            ));
        }

        // 6. Ordinary single statement
        let stmt = parse_single_stmt(tokens, next_site_id, true)?;
        *pos = pos.saturating_add(1);
        stmts.push(stmt);
    }
    Ok(stmts)
}

fn parse_indented_children(
    lines: &[LogicalLine],
    pos: &mut usize,
    parent_indent: usize,
    next_site_id: &mut usize,
) -> GalerResult<Vec<Stmt>> {
    if let Some(next_line) = lines.get(*pos)
        && next_line.indent > parent_indent
    {
        let child_indent = next_line.indent;
        return parse_block(lines, pos, child_indent, next_site_id);
    }
    Ok(Vec::new())
}

type IfBranch = (Expr, Vec<Stmt>);
type ParsedIfChain = (Vec<IfBranch>, Vec<Stmt>);
type ParsedFnHeader<'a> = (String, Vec<FnParam>, &'a [Token]);

fn parse_if_chain(
    lines: &[LogicalLine],
    pos: &mut usize,
    base_indent: usize,
    first_if_tokens: &[Token],
    next_site_id: &mut usize,
) -> GalerResult<ParsedIfChain> {
    let mut branches = Vec::new();
    let mut else_body = Vec::new();

    // Parse initial `if <cond> [inline_stmt]`
    let rest = first_if_tokens.get(1..).unwrap_or(&[]);
    let mut expr_parser = Parser::new(rest, next_site_id);
    let cond_expr = expr_parser.parse_expr()?;
    let inline_tail = expr_parser.remaining();
    *pos = pos.saturating_add(1);
    let body = if !inline_tail.is_empty() {
        vec![parse_single_stmt(inline_tail, next_site_id, true)?]
    } else {
        parse_indented_children(lines, pos, base_indent, next_site_id)?
    };
    branches.push((cond_expr, body));

    // Attach subsequent `else if` / `else` lines at the exact same `base_indent`
    while let Some(next_line) = lines.get(*pos) {
        if next_line.indent != base_indent {
            break;
        }
        if !matches!(next_line.tokens.first(), Some(Token::Ident(k)) if k == "else") {
            break;
        }
        let after_else = next_line.tokens.get(1..).unwrap_or(&[]);
        if matches!(after_else.first(), Some(Token::Ident(k)) if k == "if") {
            let cond_tokens = after_else.get(1..).unwrap_or(&[]);
            let mut ep = Parser::new(cond_tokens, next_site_id);
            let else_if_cond = ep.parse_expr()?;
            let tail = ep.remaining();
            *pos = pos.saturating_add(1);
            let branch_body = if !tail.is_empty() {
                vec![parse_single_stmt(tail, next_site_id, true)?]
            } else {
                parse_indented_children(lines, pos, base_indent, next_site_id)?
            };
            branches.push((else_if_cond, branch_body));
        } else {
            *pos = pos.saturating_add(1);
            else_body = if !after_else.is_empty() {
                vec![parse_single_stmt(after_else, next_site_id, true)?]
            } else {
                parse_indented_children(lines, pos, base_indent, next_site_id)?
            };
            break;
        }
    }

    Ok((branches, else_body))
}

fn parse_switch_stmt(
    lines: &[LogicalLine],
    pos: &mut usize,
    base_indent: usize,
    tokens: &[Token],
    next_site_id: &mut usize,
) -> GalerResult<(Option<Expr>, Vec<SwitchArm>)> {
    let rest = tokens.get(1..).unwrap_or(&[]);
    let target = if rest.is_empty() {
        None
    } else {
        let mut ep = Parser::new(rest, next_site_id);
        Some(ep.parse_expr()?)
    };
    *pos = pos.saturating_add(1);

    let mut arms = Vec::new();
    let Some(first_arm_line) = lines.get(*pos) else {
        return Ok((target, arms));
    };
    if first_arm_line.indent <= base_indent {
        return Ok((target, arms));
    }
    let arm_indent = first_arm_line.indent;

    while let Some(line) = lines.get(*pos) {
        if line.indent < arm_indent {
            break;
        }
        if line.indent != arm_indent {
            break;
        }
        let line_toks = &line.tokens;
        // Find top-level `=>` separating pattern from body
        let mut depth = 0_usize;
        let mut arrow_idx = None;
        for (idx, tok) in line_toks.iter().enumerate() {
            match tok {
                Token::LParen | Token::LBracket => depth = depth.saturating_add(1),
                Token::RParen | Token::RBracket => depth = depth.saturating_sub(1),
                Token::FatArrow if depth == 0 => {
                    arrow_idx = Some(idx);
                    break;
                }
                _ => {}
            }
        }
        let Some(a_idx) = arrow_idx else {
            return Err(GalerError::InvalidInput(
                "expected '=>' in Pine 'switch' arm".to_owned(),
            ));
        };
        let pat_slice = line_toks.get(..a_idx).unwrap_or(&[]);
        let pattern = if pat_slice.is_empty() {
            None
        } else {
            let mut ep = Parser::new(pat_slice, next_site_id);
            Some(ep.parse_expr()?)
        };
        let tail = line_toks.get(a_idx + 1..).unwrap_or(&[]);
        *pos = pos.saturating_add(1);
        let body = if !tail.is_empty() {
            vec![parse_single_stmt(tail, next_site_id, true)?]
        } else {
            parse_indented_children(lines, pos, arm_indent, next_site_id)?
        };
        arms.push(SwitchArm { pattern, body });
    }

    Ok((target, arms))
}

fn parse_for_stmt(
    lines: &[LogicalLine],
    pos: &mut usize,
    base_indent: usize,
    tokens: &[Token],
    next_site_id: &mut usize,
) -> GalerResult<Stmt> {
    let Some(Token::Ident(var_name)) = tokens.get(1) else {
        return Err(GalerError::InvalidInput(
            "expected loop variable identifier after 'for'".to_owned(),
        ));
    };
    if tokens.get(2) != Some(&Token::Assign) {
        return Err(GalerError::InvalidInput(
            "expected '=' in Pine 'for' loop header".to_owned(),
        ));
    }
    let rest = tokens.get(3..).unwrap_or(&[]);
    let mut ep = Parser::new(rest, next_site_id);
    let start_expr = ep.parse_expr()?;
    if !matches!(ep.peek(), Some(Token::Ident(k)) if k == "to") {
        return Err(GalerError::InvalidInput(
            "expected 'to' in Pine 'for' loop header".to_owned(),
        ));
    }
    ep.bump();
    let end_expr = ep.parse_expr()?;
    let step_expr = if matches!(ep.peek(), Some(Token::Ident(k)) if k == "by") {
        ep.bump();
        Some(ep.parse_expr()?)
    } else {
        None
    };
    let tail = ep.remaining();
    *pos = pos.saturating_add(1);
    let body = if !tail.is_empty() {
        vec![parse_single_stmt(tail, next_site_id, true)?]
    } else {
        parse_indented_children(lines, pos, base_indent, next_site_id)?
    };
    Ok(Stmt::For {
        var: var_name.clone(),
        start: start_expr,
        end: end_expr,
        step: step_expr,
        body,
    })
}

fn try_parse_fn_header<'a>(
    tokens: &'a [Token],
    next_site_id: &mut usize,
) -> GalerResult<Option<ParsedFnHeader<'a>>> {
    // Must contain `=>` at top level and start with `Ident(`
    let Some(Token::Ident(fn_name)) = tokens.first() else {
        return Ok(None);
    };
    if tokens.get(1) != Some(&Token::LParen) {
        return Ok(None);
    }
    // Find matching `)`
    let mut depth = 0_usize;
    let mut close_idx = None;
    for (idx, tok) in tokens.iter().enumerate().skip(1) {
        match tok {
            Token::LParen => depth = depth.saturating_add(1),
            Token::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close_idx = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(rparen_idx) = close_idx else {
        return Ok(None);
    };
    if tokens.get(rparen_idx + 1) != Some(&Token::FatArrow) {
        return Ok(None);
    }

    let param_slice = tokens.get(2..rparen_idx).unwrap_or(&[]);
    let mut params = Vec::new();
    if !param_slice.is_empty() {
        let mut p_idx = 0_usize;
        while p_idx < param_slice.len() {
            // Skip optional type qualifiers like `float`, `int`, `series`, `simple`
            while let Some(Token::Ident(kw)) = param_slice.get(p_idx) {
                if is_type_qualifier(kw)
                    && matches!(param_slice.get(p_idx + 1), Some(Token::Ident(_)))
                {
                    p_idx = p_idx.saturating_add(1);
                } else {
                    break;
                }
            }
            let Some(Token::Ident(param_name)) = param_slice.get(p_idx) else {
                return Err(GalerError::InvalidInput(format!(
                    "invalid parameter list in Pine function '{fn_name}'"
                )));
            };
            p_idx = p_idx.saturating_add(1);
            let default = if param_slice.get(p_idx) == Some(&Token::Assign) {
                p_idx = p_idx.saturating_add(1);
                let mut end = p_idx;
                let mut d = 0_usize;
                while let Some(t) = param_slice.get(end) {
                    match t {
                        Token::LParen | Token::LBracket => d = d.saturating_add(1),
                        Token::RParen | Token::RBracket => d = d.saturating_sub(1),
                        Token::Comma if d == 0 => break,
                        _ => {}
                    }
                    end = end.saturating_add(1);
                }
                let def_slice = param_slice.get(p_idx..end).unwrap_or(&[]);
                let mut ep = Parser::new(def_slice, next_site_id);
                let def_expr = ep.parse_expr()?;
                p_idx = end;
                Some(def_expr)
            } else {
                None
            };
            params.push(FnParam {
                name: param_name.clone(),
                default,
            });
            if param_slice.get(p_idx) == Some(&Token::Comma) {
                p_idx = p_idx.saturating_add(1);
            } else {
                break;
            }
        }
    }

    let tail = tokens.get(rparen_idx + 2..).unwrap_or(&[]);
    Ok(Some((fn_name.clone(), params, tail)))
}

fn is_type_qualifier(kw: &str) -> bool {
    matches!(
        kw,
        "int" | "float" | "bool" | "string" | "color" | "series" | "simple" | "const"
    )
}

fn strip_decl_qualifiers(tokens: &[Token]) -> (bool, &[Token]) {
    let mut slice = tokens;
    let mut is_var = false;
    while let Some(Token::Ident(kw)) = slice.first() {
        if (kw == "var" || kw == "varip") && slice.len() >= 3 {
            is_var = true;
            slice = slice.get(1..).unwrap_or(&[]);
        } else if is_type_qualifier(kw) && slice.len() >= 3 {
            slice = slice.get(1..).unwrap_or(&[]);
        } else {
            break;
        }
    }
    (is_var, slice)
}

fn try_split_assign_kw<'a>(
    tokens: &'a [Token],
    keyword: &str,
) -> Option<(bool, bool, String, &'a [Token])> {
    let (is_var, slice) = strip_decl_qualifiers(tokens);
    let (Some(Token::Ident(name)), Some(op), Some(Token::Ident(kw))) =
        (slice.first(), slice.get(1), slice.get(2))
    else {
        return None;
    };
    if kw != keyword {
        return None;
    }
    let is_reassign = match op {
        Token::Assign => false,
        Token::Reassign => true,
        _ => return None,
    };
    Some((is_var, is_reassign, name.clone(), slice.get(2..).unwrap_or(&[])))
}

fn parse_single_stmt(
    tokens: &[Token],
    next_site_id: &mut usize,
    allow_expr: bool,
) -> GalerResult<Stmt> {
    let (is_var, slice) = strip_decl_qualifiers(tokens);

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
            let mut parser = Parser::new(rhs_tokens, next_site_id);
            let expr = parser.parse_expr()?;
            return Ok(Stmt::TupleAssign { names, expr });
        }
    }

    // Declaration `ident = expr`, reassignment `ident := expr`, or compound `+=`, `-=`, `*=`, `/=`
    if let (Some(Token::Ident(name)), Some(op)) = (slice.first(), slice.get(1)) {
        match op {
            Token::Assign => {
                let rhs_tokens = slice.get(2..).unwrap_or(&[]);
                let mut parser = Parser::new(rhs_tokens, next_site_id);
                let expr = parser.parse_expr()?;
                return Ok(Stmt::VarDecl {
                    is_var,
                    name: name.clone(),
                    expr,
                });
            }
            Token::Reassign => {
                let rhs_tokens = slice.get(2..).unwrap_or(&[]);
                let mut parser = Parser::new(rhs_tokens, next_site_id);
                let expr = parser.parse_expr()?;
                return Ok(Stmt::Reassign {
                    name: name.clone(),
                    expr,
                });
            }
            Token::PlusAssign | Token::MinusAssign | Token::StarAssign | Token::SlashAssign => {
                let bin_op = match op {
                    Token::PlusAssign => BinOp::Add,
                    Token::MinusAssign => BinOp::Sub,
                    Token::StarAssign => BinOp::Mul,
                    _ => BinOp::Div,
                };
                let rhs_tokens = slice.get(2..).unwrap_or(&[]);
                let mut parser = Parser::new(rhs_tokens, next_site_id);
                let rhs = parser.parse_expr()?;
                return Ok(Stmt::Reassign {
                    name: name.clone(),
                    expr: Expr::Binary {
                        op: bin_op,
                        lhs: Box::new(Expr::Ident(name.clone())),
                        rhs: Box::new(rhs),
                    },
                });
            }
            _ => {}
        }
    }

    let mut parser = Parser::new(slice, next_site_id);
    let expr = parser.parse_expr()?;
    match expr {
        Expr::Call {
            site_id,
            name,
            args,
        } => Ok(Stmt::Call {
            site_id,
            name,
            args,
        }),
        other if allow_expr => Ok(Stmt::Expr(other)),
        _ => Err(GalerError::InvalidInput(
            "expected Pine assignment or function call statement".to_owned(),
        )),
    }
}

struct Parser<'a, 'id> {
    tokens: &'a [Token],
    pos: usize,
    next_site_id: &'id mut usize,
}

impl<'a, 'id> Parser<'a, 'id> {
    fn new(tokens: &'a [Token], next_site_id: &'id mut usize) -> Self {
        Self {
            tokens,
            pos: 0,
            next_site_id,
        }
    }

    fn alloc_site_id(&mut self) -> usize {
        let id = *self.next_site_id;
        *self.next_site_id = self.next_site_id.saturating_add(1);
        id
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
                Some(Token::Percent) => BinOp::Rem,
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
            let site_id = self.alloc_site_id();
            expr = Expr::Index {
                site_id,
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
                if id == "na" && self.peek() != Some(&Token::LParen) {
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
                    let site_id = self.alloc_site_id();
                    Ok(Expr::Call {
                        site_id,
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
