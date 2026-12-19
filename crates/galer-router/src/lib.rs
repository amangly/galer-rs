pub mod shadow;

pub use shadow::{
    MAX_SHADOW_RECORDS, ShadowCloseReason, ShadowLedger, ShadowScorecard, ShadowSignalInput,
    ShadowTradeRecord, ShadowTradeStatus, ShadowVariant, ShadowVariantMetrics, wilson_ci_95_pct,
};

use galer_liquidity::{LiquidityAggregator, default_venue_maker_taker_fees};
use galer_types::{ExecutionMode, GalerError, GalerResult, InstrumentId, OrderKind, Side, VenueId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn default_starting_equity() -> f64 {
    100_000.0
}

fn default_daily_loss_limit_pct() -> f64 {
    2.5
}

fn default_max_dd_veto_pct() -> f64 {
    12.0
}

fn default_max_consecutive_losses() -> u32 {
    4
}

fn default_max_gross_heat_pct() -> f64 {
    6.0
}

fn default_max_correlated_heat_pct() -> f64 {
    3.5
}

/// Pre-trade safety & agentic execution guardrails.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiskPolicy {
    pub mode: ExecutionMode,
    pub max_order_notional: f64,
    pub max_slippage_bps: f64,
    pub max_venue_latency_ms: u32,
    pub allowed_venues: Vec<VenueId>,
    /// Daily loss circuit-breaker threshold (% of day-start equity).
    #[serde(default = "default_daily_loss_limit_pct")]
    pub daily_loss_limit_pct: f64,
    /// Peak-to-trough drawdown hard veto threshold (% of high-water mark equity).
    #[serde(default = "default_max_dd_veto_pct")]
    pub max_dd_veto_pct: f64,
    /// Consecutive closed losing trade streak hard breaker threshold.
    #[serde(default = "default_max_consecutive_losses")]
    pub max_consecutive_losses: u32,
    /// Maximum aggregate gross open portfolio risk (% of equity).
    #[serde(default = "default_max_gross_heat_pct")]
    pub max_gross_heat_pct: f64,
    /// Maximum Ledoit-Wolf correlation-adjusted portfolio heat (% of equity).
    #[serde(default = "default_max_correlated_heat_pct")]
    pub max_correlated_heat_pct: f64,
}

impl Default for RiskPolicy {
    fn default() -> Self {
        Self {
            mode: ExecutionMode::Paper,
            max_order_notional: 250_000.0,
            max_slippage_bps: 35.0,
            max_venue_latency_ms: 250,
            allowed_venues: Vec::new(),
            daily_loss_limit_pct: default_daily_loss_limit_pct(),
            max_dd_veto_pct: default_max_dd_veto_pct(),
            max_consecutive_losses: default_max_consecutive_losses(),
            max_gross_heat_pct: default_max_gross_heat_pct(),
            max_correlated_heat_pct: default_max_correlated_heat_pct(),
        }
    }
}

/// Child slice allocated to one venue in a multi-venue smart route.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteLeg {
    pub venue: VenueId,
    pub quantity: f64,
    pub expected_price: f64,
    pub fee_bps: f64,
    pub expected_fee: f64,
    pub latency_ms: u32,
}

/// Deterministic multi-venue split-execution plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutePlan {
    pub plan_id: String,
    pub instrument: InstrumentId,
    pub side: Side,
    pub requested_qty: f64,
    pub filled_qty: f64,
    pub vwap_price: f64,
    pub net_vwap_price: f64,
    pub total_notional: f64,
    pub total_fees: f64,
    pub estimated_slippage_bps: f64,
    pub reference_mid: f64,
    pub legs: Vec<RouteLeg>,
    pub mode: ExecutionMode,
}

/// Paper-execution fill record stored in the immutable audit log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReceipt {
    pub receipt_id: String,
    pub plan_id: String,
    pub instrument: InstrumentId,
    pub side: Side,
    pub filled_qty: f64,
    pub avg_price: f64,
    pub total_fees: f64,
    pub mode: ExecutionMode,
    pub timestamp_ms: i64,
    pub legs: Vec<RouteLeg>,
}

/// Institutional scaled exit plan attached to a live [`PaperPosition`]:
/// - On TP1 touch: partially close `tp1_pct` (45–50%) at maker fee and tighten SL to `-0.25R` (staged BE).
/// - At `+1.5R`: ratchet SL to `BE + round_trip_fees` (or `be_ratchet_price`).
/// - Trail remaining runner using `trail_atr_dist` anchored at `trail_anchor`.
/// - Close flat at `time_stop_ms` if stalled past horizon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BracketPlan {
    pub tp1_price: f64,
    pub tp1_pct: f64,
    #[serde(default)]
    pub tp1_hit: bool,
    #[serde(default)]
    pub be_ratchet_price: Option<f64>,
    #[serde(default)]
    pub staged_be_active: bool,
    #[serde(default)]
    pub trail_atr_dist: Option<f64>,
    #[serde(default)]
    pub trail_anchor: Option<f64>,
    #[serde(default)]
    pub time_stop_ms: Option<i64>,
    /// Cached initial 1R price risk distance (`|entry - initial_sl|`).
    #[serde(default)]
    pub initial_risk_dist: Option<f64>,
    /// Round-trip fee allowance (in bps) applied when ratcheting SL to breakeven at `+1.5R`.
    #[serde(default)]
    pub round_trip_fee_bps: f64,
}

/// Live paper position tracked per instrument.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperPosition {
    pub instrument: InstrumentId,
    pub net_qty: f64,
    pub avg_entry_price: f64,
    pub realized_pnl: f64,
    pub total_fees: f64,
    #[serde(default)]
    pub total_funding: f64,
    #[serde(default)]
    pub stop_loss: Option<f64>,
    #[serde(default)]
    pub take_profit: Option<f64>,
    #[serde(default)]
    pub bracket_plan: Option<BracketPlan>,
    #[serde(default)]
    pub opened_at_ms: i64,
    #[serde(default)]
    pub max_hold_ms: Option<i64>,
}

/// Honest portfolio equity, drawdown, and circuit-breaker telemetry summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouterSummary {
    pub starting_equity: f64,
    pub realized_pnl: f64,
    pub unrealized_pnl: f64,
    pub total_fees: f64,
    pub total_funding: f64,
    pub net_equity: f64,
    pub paper_equity: f64,
    pub high_water_mark_equity: f64,
    pub day_start_equity: f64,
    pub drawdown_pct: f64,
    pub daily_loss_pct: f64,
    pub open_positions: usize,
    pub pending_orders: usize,
    pub consecutive_losses: u32,
    pub drawdown_throttle: f64,
    pub circuit_breaker_reason: Option<String>,
}

/// Extended pro order execution type supported by [`SmartRouter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum OrderType {
    #[default]
    Market,
    Limit,
    Stop,
    StopLimit,
    TrailingStop,
}

impl OrderType {
    pub fn parse(raw: &str) -> GalerResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "market" => Ok(Self::Market),
            "limit" => Ok(Self::Limit),
            "stop" => Ok(Self::Stop),
            "stop-limit" | "stoplimit" | "stop_limit" => Ok(Self::StopLimit),
            "trailing-stop" | "trailingstop" | "trailing_stop" | "trailing" => {
                Ok(Self::TrailingStop)
            }
            other => Err(GalerError::InvalidPayload(format!(
                "invalid orderType: {other}"
            ))),
        }
    }

    pub const fn to_legacy_kind(self) -> OrderKind {
        match self {
            Self::Market => OrderKind::Market,
            Self::Limit => OrderKind::Limit,
            Self::Stop | Self::StopLimit | Self::TrailingStop => OrderKind::Stop,
        }
    }

    pub const fn from_legacy_kind(kind: OrderKind) -> Self {
        match kind {
            OrderKind::Market => Self::Market,
            OrderKind::Limit => Self::Limit,
            OrderKind::Stop => Self::Stop,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Market => "market",
            Self::Limit => "limit",
            Self::Stop => "stop",
            Self::StopLimit => "stop-limit",
            Self::TrailingStop => "trailing-stop",
        }
    }
}

/// Time-In-Force instruction for paper execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum TimeInForce {
    #[default]
    Gtc,
    Ioc,
    Fok,
}

impl TimeInForce {
    pub fn parse(raw: &str) -> GalerResult<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "" | "GTC" => Ok(Self::Gtc),
            "IOC" => Ok(Self::Ioc),
            "FOK" => Ok(Self::Fok),
            other => Err(GalerError::InvalidPayload(format!(
                "invalid timeInForce: {other}"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gtc => "GTC",
            Self::Ioc => "IOC",
            Self::Fok => "FOK",
        }
    }
}

/// Resting conditional order (Limit, Stop, Stop-Limit, or Trailing Stop) tracked by the smart router.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingOrder {
    pub order_id: String,
    pub instrument: InstrumentId,
    pub side: Side,
    pub kind: OrderKind,
    pub quantity: f64,
    pub trigger_price: f64,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub created_at_ms: i64,
    #[serde(default)]
    pub order_type: OrderType,
    #[serde(default)]
    pub limit_price: Option<f64>,
    #[serde(default)]
    pub time_in_force: TimeInForce,
    #[serde(default)]
    pub reduce_only: bool,
    #[serde(default)]
    pub post_only: bool,
    #[serde(default)]
    pub trailing_offset_bps: Option<f64>,
    #[serde(default)]
    pub trailing_anchor_price: Option<f64>,
    #[serde(default)]
    pub stop_triggered: bool,
    #[serde(default)]
    pub bracket_plan: Option<BracketPlan>,
    #[serde(default)]
    pub max_hold_ms: Option<i64>,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
}

impl PendingOrder {
    /// Resolves effective [`OrderType`] cleanly even when deserialized from older snapshots where
    /// `order_type` defaulted to `Market`.
    pub fn effective_order_type(&self) -> OrderType {
        if self.order_type == OrderType::Market && self.kind != OrderKind::Market {
            OrderType::from_legacy_kind(self.kind)
        } else {
            self.order_type
        }
    }
}

/// Submission request for placing a resting Limit or Stop order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderRequest {
    pub instrument: InstrumentId,
    pub side: Side,
    pub kind: OrderKind,
    pub quantity: f64,
    pub trigger_price: f64,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub timestamp_ms: i64,
}

/// Extended submission request supporting Stop-Limit, Trailing Stop, TIF, Reduce-Only, and Post-Only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProOrderRequest {
    pub instrument: InstrumentId,
    pub side: Side,
    pub order_type: OrderType,
    pub quantity: f64,
    pub trigger_price: f64,
    pub limit_price: Option<f64>,
    pub time_in_force: TimeInForce,
    pub reduce_only: bool,
    pub post_only: bool,
    pub trailing_offset_bps: Option<f64>,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub timestamp_ms: i64,
}

/// Smart multi-venue order router + deterministic paper execution engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartRouter {
    pub policy: RiskPolicy,
    next_seq: u64,
    pub positions: BTreeMap<String, PaperPosition>,
    pub receipts: Vec<ExecutionReceipt>,
    #[serde(default)]
    pub pending_orders: Vec<PendingOrder>,
    #[serde(default = "default_starting_equity")]
    pub starting_equity: f64,
    #[serde(default)]
    pub total_funding: f64,
    #[serde(default = "default_starting_equity")]
    pub high_water_mark_equity: f64,
    #[serde(default = "default_starting_equity")]
    pub day_start_equity: f64,
    #[serde(default)]
    pub day_epoch: i64,
    #[serde(default)]
    pub consecutive_losses: u32,
}

impl Default for SmartRouter {
    fn default() -> Self {
        Self::new(RiskPolicy::default())
    }
}

impl SmartRouter {
    pub fn new(policy: RiskPolicy) -> Self {
        let starting = default_starting_equity();
        Self {
            policy,
            next_seq: 1,
            positions: BTreeMap::new(),
            receipts: Vec::new(),
            pending_orders: Vec::new(),
            starting_equity: starting,
            total_funding: 0.0,
            high_water_mark_equity: starting,
            day_start_equity: starting,
            day_epoch: 0,
            consecutive_losses: 0,
        }
    }

    fn effective_starting_equity(&self) -> f64 {
        if self.starting_equity.is_finite() && self.starting_equity > 0.0 {
            self.starting_equity
        } else {
            default_starting_equity()
        }
    }

    /// Total realized PnL summed across all paper positions.
    pub fn total_realized_pnl(&self) -> f64 {
        self.positions
            .values()
            .map(|p| if p.realized_pnl.is_finite() { p.realized_pnl } else { 0.0 })
            .sum()
    }

    /// Total trading fees paid summed across all paper positions.
    pub fn total_fees_paid(&self) -> f64 {
        self.positions
            .values()
            .map(|p| if p.total_fees.is_finite() { p.total_fees } else { 0.0 })
            .sum()
    }

    /// Total cumulative funding paid (positive = cost paid, negative = funding earned).
    pub fn total_funding_paid(&self) -> f64 {
        let pos_sum: f64 = self
            .positions
            .values()
            .map(|p| if p.total_funding.is_finite() { p.total_funding } else { 0.0 })
            .sum();
        if self.total_funding.is_finite() && self.total_funding.abs() > 1e-12 {
            self.total_funding
        } else {
            pos_sum
        }
    }

    /// Mark-to-market unrealized PnL across all open paper positions using `mark_prices`.
    pub fn unrealized_pnl(&self, mark_prices: &BTreeMap<String, f64>) -> f64 {
        let mut total = 0.0_f64;
        for (sym, pos) in &self.positions {
            if pos.net_qty.abs() <= 1e-12 {
                continue;
            }
            if let Some(&mark) = mark_prices.get(sym)
                && mark.is_finite()
                && mark > 0.0
            {
                total += (mark - pos.avg_entry_price) * pos.net_qty;
            }
        }
        total
    }

    /// Honest mark-to-market paper equity:
    /// `starting_equity + realized_pnl - total_fees - total_funding + unrealized_pnl(mark)`.
    pub fn paper_equity(&self, mark_prices: &BTreeMap<String, f64>) -> f64 {
        self.effective_starting_equity()
            + self.total_realized_pnl()
            - self.total_fees_paid()
            - self.total_funding_paid()
            + self.unrealized_pnl(mark_prices)
    }

    /// Realized net equity without mark-to-market unrealized PnL:
    /// `starting_equity + realized_pnl - total_fees - total_funding`.
    pub fn net_equity(&self) -> f64 {
        self.effective_starting_equity()
            + self.total_realized_pnl()
            - self.total_fees_paid()
            - self.total_funding_paid()
    }

    /// Updates `high_water_mark_equity` and rolls `day_start_equity` at UTC midnight.
    pub fn update_equity_watermarks(
        &mut self,
        mark_prices: &BTreeMap<String, f64>,
        timestamp_ms: i64,
    ) {
        let eq = self.paper_equity(mark_prices);
        if !eq.is_finite() {
            return;
        }
        let start = self.effective_starting_equity();
        if !self.high_water_mark_equity.is_finite() || self.high_water_mark_equity <= 0.0 {
            self.high_water_mark_equity = start.max(eq);
        } else {
            self.high_water_mark_equity = self.high_water_mark_equity.max(eq);
        }
        if !self.day_start_equity.is_finite() || self.day_start_equity <= 0.0 {
            self.day_start_equity = start;
        }
        if timestamp_ms > 0 {
            let day = timestamp_ms.div_euclid(86_400_000);
            if self.day_epoch == 0 {
                self.day_epoch = day;
                self.day_start_equity = self.day_start_equity.max(1.0);
            } else if day > self.day_epoch {
                self.day_epoch = day;
                self.day_start_equity = eq.max(1.0);
            }
        }
    }

    /// Peak-to-trough drawdown percentage (`>= 0.0`) relative to `high_water_mark_equity`.
    pub fn current_drawdown_pct(&self, mark_prices: &BTreeMap<String, f64>) -> f64 {
        let hwm = self
            .high_water_mark_equity
            .max(self.effective_starting_equity())
            .max(1.0);
        let eq = self.paper_equity(mark_prices);
        (((hwm - eq) / hwm) * 100.0).max(0.0)
    }

    /// Current intraday loss percentage (`>= 0.0`) relative to `day_start_equity`.
    pub fn current_daily_loss_pct(&self, mark_prices: &BTreeMap<String, f64>) -> f64 {
        let base = if self.day_start_equity.is_finite() && self.day_start_equity > 0.0 {
            self.day_start_equity
        } else {
            self.effective_starting_equity()
        }
        .max(1.0);
        let eq = self.paper_equity(mark_prices);
        (((base - eq) / base) * 100.0).max(0.0)
    }

    /// Progressive drawdown risk-size throttle multiplier (`1.0` -> `0.50` @ 4% DD -> `0.25` @ 8% DD -> `0.0` @ max DD veto).
    pub fn drawdown_throttle_multiplier(&self, mark_prices: &BTreeMap<String, f64>) -> f64 {
        let dd = self.current_drawdown_pct(mark_prices);
        let max_veto = self.policy.max_dd_veto_pct.max(1.0);
        if dd >= max_veto {
            0.0
        } else if dd >= 8.0 {
            0.25
        } else if dd >= 4.0 {
            0.50
        } else {
            1.0
        }
    }

    /// Evaluates drawdown, daily loss, and consecutive-loss streak circuit breakers.
    /// Returns `Some(reason)` when new risk-taking entries MUST be halted (`VETO`).
    pub fn check_circuit_breakers(&self, mark_prices: &BTreeMap<String, f64>) -> Option<String> {
        let dd = self.current_drawdown_pct(mark_prices);
        if self.policy.max_dd_veto_pct > 0.0 && dd >= self.policy.max_dd_veto_pct {
            return Some(format!(
                "Max drawdown circuit breaker: {dd:.2}% >= {:.2}% cap",
                self.policy.max_dd_veto_pct
            ));
        }
        let daily_loss = self.current_daily_loss_pct(mark_prices);
        if self.policy.daily_loss_limit_pct > 0.0 && daily_loss >= self.policy.daily_loss_limit_pct {
            return Some(format!(
                "Daily loss circuit breaker: -{daily_loss:.2}% >= {:.2}% limit",
                self.policy.daily_loss_limit_pct
            ));
        }
        if self.policy.max_consecutive_losses > 0
            && self.consecutive_losses >= self.policy.max_consecutive_losses
        {
            return Some(format!(
                "Loss streak circuit breaker: {} consecutive losses >= {} limit",
                self.consecutive_losses, self.policy.max_consecutive_losses
            ));
        }
        None
    }

    /// Computes aggregate gross open portfolio risk as % of current `paper_equity`.
    pub fn gross_open_risk_pct(&self, mark_prices: &BTreeMap<String, f64>) -> f64 {
        let eq = self.paper_equity(mark_prices);
        if !eq.is_finite() || eq <= 1.0 {
            return 0.0;
        }
        let mut total_risk_usd = 0.0_f64;
        for (sym, pos) in &self.positions {
            if pos.net_qty.abs() <= 1e-12 {
                continue;
            }
            let ref_px = mark_prices
                .get(sym)
                .copied()
                .filter(|p| p.is_finite() && *p > 0.0)
                .unwrap_or(pos.avg_entry_price);
            let risk_per_unit = match pos.stop_loss {
                Some(sl) if sl.is_finite() && sl > 0.0 => (ref_px - sl).abs(),
                _ => ref_px * 0.02,
            };
            total_risk_usd += pos.net_qty.abs() * risk_per_unit;
        }
        (total_risk_usd / eq) * 100.0
    }

    /// Accrues perpetual funding carry for an open position over `elapsed_ms`.
    /// Positive `funding_bps_per_8h` charges longs and credits shorts.
    pub fn accrue_funding(
        &mut self,
        instrument: &InstrumentId,
        funding_bps_per_8h: f64,
        mark_price: f64,
        elapsed_ms: i64,
    ) -> f64 {
        if elapsed_ms <= 0
            || !funding_bps_per_8h.is_finite()
            || !mark_price.is_finite()
            || mark_price <= 0.0
        {
            return 0.0;
        }
        let Some(pos) = self.positions.get_mut(instrument.as_str()) else {
            return 0.0;
        };
        if pos.net_qty.abs() <= 1e-12 {
            return 0.0;
        }
        let periods_8h = (elapsed_ms as f64) / (8.0 * 3_600_000.0);
        // Signed cost: positive means paid by trader, negative means received by trader
        let cost = pos.net_qty * mark_price * (funding_bps_per_8h / 10_000.0) * periods_8h;
        if cost.is_finite() {
            pos.total_funding += cost;
            self.total_funding += cost;
            cost
        } else {
            0.0
        }
    }

    /// Returns an honest mark-to-market [`RouterSummary`] including fees, funding, unrealized PnL,
    /// drawdown throttle, and active circuit-breaker state.
    pub fn summary(&self, mark_prices: &BTreeMap<String, f64>) -> RouterSummary {
        let open_positions = self
            .positions
            .values()
            .filter(|p| p.net_qty.abs() > 1e-12)
            .count();
        RouterSummary {
            starting_equity: self.effective_starting_equity(),
            realized_pnl: self.total_realized_pnl(),
            unrealized_pnl: self.unrealized_pnl(mark_prices),
            total_fees: self.total_fees_paid(),
            total_funding: self.total_funding_paid(),
            net_equity: self.net_equity(),
            paper_equity: self.paper_equity(mark_prices),
            high_water_mark_equity: self
                .high_water_mark_equity
                .max(self.effective_starting_equity()),
            day_start_equity: if self.day_start_equity > 0.0 {
                self.day_start_equity
            } else {
                self.effective_starting_equity()
            },
            drawdown_pct: self.current_drawdown_pct(mark_prices),
            daily_loss_pct: self.current_daily_loss_pct(mark_prices),
            open_positions,
            pending_orders: self.pending_orders.len(),
            consecutive_losses: self.consecutive_losses,
            drawdown_throttle: self.drawdown_throttle_multiplier(mark_prices),
            circuit_breaker_reason: self.check_circuit_breakers(mark_prices),
        }
    }

    fn alloc_seq(&mut self) -> u64 {
        if self.next_seq == 0 {
            self.next_seq = 1;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }

    fn synthetic_route_plan_with_fee(
        &mut self,
        instrument: &InstrumentId,
        side: Side,
        quantity: f64,
        price: f64,
        venue_name: &str,
        fee_bps: f64,
    ) -> GalerResult<RoutePlan> {
        if !quantity.is_finite() || quantity <= 0.0 || !price.is_finite() || price <= 0.0 {
            return Err(GalerError::InvalidInput(
                "synthetic fill requires finite positive quantity and price".to_owned(),
            ));
        }
        let venue = VenueId::new(venue_name).or_else(|_| VenueId::new("paper"))?;
        let eff_fee = if fee_bps.is_finite() && fee_bps >= 0.0 {
            fee_bps.clamp(0.0, 500.0)
        } else {
            2.0
        };
        let total_notional = quantity * price;
        let total_fees = total_notional * (eff_fee / 10_000.0);
        let net_vwap_price = match side {
            Side::Buy => (total_notional + total_fees) / quantity,
            Side::Sell => (total_notional - total_fees) / quantity,
        };
        let seq = self.alloc_seq();
        Ok(RoutePlan {
            plan_id: format!("plan-{seq:06}"),
            instrument: instrument.clone(),
            side,
            requested_qty: quantity,
            filled_qty: quantity,
            vwap_price: price,
            net_vwap_price,
            total_notional,
            total_fees,
            estimated_slippage_bps: 0.0,
            reference_mid: price,
            legs: vec![RouteLeg {
                venue,
                quantity,
                expected_price: price,
                fee_bps: eff_fee,
                expected_fee: total_fees,
                latency_ms: 1,
            }],
            mode: self.policy.mode,
        })
    }

    fn synthetic_route_plan(
        &mut self,
        instrument: &InstrumentId,
        side: Side,
        quantity: f64,
        price: f64,
        venue_name: &str,
    ) -> GalerResult<RoutePlan> {
        let (_, default_taker) = default_venue_maker_taker_fees(venue_name);
        self.synthetic_route_plan_with_fee(instrument, side, quantity, price, venue_name, default_taker)
    }

    fn best_venue_fee_hint(
        &self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        is_maker: bool,
    ) -> (String, f64) {
        let books = aggregator.fresh_books_for(instrument);
        let best = books
            .iter()
            .filter(|b| !b.is_crossed() && b.latency_ms <= self.policy.max_venue_latency_ms)
            .filter(|b| {
                self.policy.allowed_venues.is_empty()
                    || self.policy.allowed_venues.contains(&b.venue)
            })
            .min_by(|a, b| {
                let fa = if is_maker {
                    a.effective_maker_fee_bps()
                } else {
                    a.effective_taker_fee_bps()
                };
                let fb = if is_maker {
                    b.effective_maker_fee_bps()
                } else {
                    b.effective_taker_fee_bps()
                };
                fa.total_cmp(&fb)
            });
        if let Some(book) = best {
            let fee = if is_maker {
                book.effective_maker_fee_bps()
            } else {
                book.effective_taker_fee_bps()
            };
            (book.venue.as_str().to_owned(), fee)
        } else {
            let venue_hint = instrument
                .exchange_part()
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| "paper".to_owned());
            let (m, t) = default_venue_maker_taker_fees(&venue_hint);
            (venue_hint, if is_maker { m } else { t })
        }
    }

    pub fn place_pending_order(&mut self, req: OrderRequest) -> GalerResult<PendingOrder> {
        self.place_pro_pending_order(
            ProOrderRequest {
                instrument: req.instrument,
                side: req.side,
                order_type: OrderType::from_legacy_kind(req.kind),
                quantity: req.quantity,
                trigger_price: req.trigger_price,
                limit_price: if req.kind == OrderKind::Limit {
                    Some(req.trigger_price)
                } else {
                    None
                },
                time_in_force: TimeInForce::Gtc,
                reduce_only: false,
                post_only: false,
                trailing_offset_bps: None,
                stop_loss: req.stop_loss,
                take_profit: req.take_profit,
                timestamp_ms: req.timestamp_ms,
            },
            None,
        )
    }

    /// Places a pro resting order (`Limit`, `Stop`, `StopLimit`, `TrailingStop`) with optional
    /// `reduce_only`, `post_only`, `time_in_force`, and `trailing_offset_bps` validation.
    pub fn place_pro_pending_order(
        &mut self,
        req: ProOrderRequest,
        nbbo_for_post_only: Option<(f64, f64)>,
    ) -> GalerResult<PendingOrder> {
        if !req.quantity.is_finite() || req.quantity <= 0.0 {
            return Err(GalerError::InvalidInput(
                "order quantity must be finite and > 0".to_owned(),
            ));
        }
        if !req.trigger_price.is_finite() || req.trigger_price <= 0.0 {
            return Err(GalerError::InvalidInput(
                "trigger_price must be finite and > 0".to_owned(),
            ));
        }
        if req.order_type == OrderType::Market {
            return Err(GalerError::InvalidInput(
                "pending order type must be Limit, Stop, StopLimit, or TrailingStop".to_owned(),
            ));
        }
        if req.order_type == OrderType::StopLimit {
            let lp = req.limit_price.ok_or_else(|| {
                GalerError::InvalidInput("stop-limit order requires limit_price".to_owned())
            })?;
            if !lp.is_finite() || lp <= 0.0 {
                return Err(GalerError::InvalidInput(
                    "limit_price must be finite and > 0".to_owned(),
                ));
            }
        }
        if req.order_type == OrderType::TrailingStop {
            let bps = req.trailing_offset_bps.ok_or_else(|| {
                GalerError::InvalidInput(
                    "trailing-stop order requires trailing_offset_bps > 0".to_owned(),
                )
            })?;
            if !bps.is_finite() || bps <= 0.0 || bps >= 5_000.0 {
                return Err(GalerError::InvalidInput(
                    "trailing_offset_bps must be in (0, 5000)".to_owned(),
                ));
            }
        }
        if let Some(sl) = req.stop_loss
            && (!sl.is_finite() || sl <= 0.0)
        {
            return Err(GalerError::InvalidInput(
                "stop_loss must be finite and > 0".to_owned(),
            ));
        }
        if let Some(tp) = req.take_profit
            && (!tp.is_finite() || tp <= 0.0)
        {
            return Err(GalerError::InvalidInput(
                "take_profit must be finite and > 0".to_owned(),
            ));
        }

        let mut quantity = req.quantity;
        if req.reduce_only {
            let open_qty = self
                .positions
                .get(req.instrument.as_str())
                .map_or(0.0, |p| p.net_qty);
            let reduces = match req.side {
                Side::Sell => open_qty > 1e-12,
                Side::Buy => open_qty < -1e-12,
            };
            if !reduces {
                return Err(GalerError::RiskRejected(format!(
                    "reduce-only {:?} order rejected: no opposing open position on {}",
                    req.side, req.instrument
                )));
            }
            quantity = quantity.min(open_qty.abs());
        }

        if req.post_only
            && req.order_type == OrderType::Limit
            && let Some((best_bid, best_ask)) = nbbo_for_post_only
        {
            let crosses = match req.side {
                Side::Buy => req.trigger_price >= best_ask,
                Side::Sell => req.trigger_price <= best_bid,
            };
            if crosses {
                return Err(GalerError::RiskRejected(format!(
                    "post-only {:?} limit {:.4} would cross the book (bid={best_bid:.4}, ask={best_ask:.4})",
                    req.side, req.trigger_price
                )));
            }
        }

        let notional_px = req.limit_price.unwrap_or(req.trigger_price);
        let notional = quantity * notional_px;
        if !notional.is_finite() || notional > self.policy.max_order_notional {
            return Err(GalerError::RiskRejected(format!(
                "pending order notional {:.2} exceeds max_order_notional {:.2}",
                notional, self.policy.max_order_notional
            )));
        }

        let trailing_anchor_price = if req.order_type == OrderType::TrailingStop {
            Some(req.trigger_price)
        } else {
            None
        };
        let initial_trigger = if req.order_type == OrderType::TrailingStop
            && let Some(bps) = req.trailing_offset_bps
        {
            let frac = bps / 10_000.0;
            match req.side {
                Side::Sell => (req.trigger_price * (1.0 - frac)).max(1e-8),
                Side::Buy => req.trigger_price * (1.0 + frac),
            }
        } else {
            req.trigger_price
        };

        let seq = self.alloc_seq();
        let order = PendingOrder {
            order_id: format!("ord-{seq:06}"),
            instrument: req.instrument,
            side: req.side,
            kind: req.order_type.to_legacy_kind(),
            quantity,
            trigger_price: initial_trigger,
            stop_loss: req.stop_loss,
            take_profit: req.take_profit,
            created_at_ms: req.timestamp_ms,
            order_type: req.order_type,
            limit_price: req.limit_price,
            time_in_force: req.time_in_force,
            reduce_only: req.reduce_only,
            post_only: req.post_only,
            trailing_offset_bps: req.trailing_offset_bps,
            trailing_anchor_price,
            stop_triggered: false,
            bracket_plan: None,
            max_hold_ms: None,
            expires_at_ms: None,
        };
        self.pending_orders.push(order.clone());
        Ok(order)
    }

    /// Attaches a scaled [`BracketPlan`], optional `max_hold_ms`, and optional limit TTL
    /// `expires_at_ms` onto a resting pending order by `order_id`.
    pub fn set_pending_order_bracket_plan(
        &mut self,
        order_id: &str,
        bracket_plan: Option<BracketPlan>,
        max_hold_ms: Option<i64>,
        expires_at_ms: Option<i64>,
    ) -> bool {
        let Some(order) = self.pending_orders.iter_mut().find(|o| o.order_id == order_id) else {
            return false;
        };
        order.bracket_plan = bracket_plan;
        order.max_hold_ms = max_hold_ms;
        order.expires_at_ms = expires_at_ms;
        true
    }

    /// Attaches or replaces a scaled [`BracketPlan`] and optional `max_hold_ms` on an open position.
    pub fn attach_bracket_plan(
        &mut self,
        instrument: &InstrumentId,
        mut bracket_plan: BracketPlan,
        max_hold_ms: Option<i64>,
    ) -> GalerResult<PaperPosition> {
        let pos = self
            .positions
            .get_mut(instrument.as_str())
            .filter(|p| p.net_qty.abs() > 1e-12)
            .ok_or_else(|| {
                GalerError::NotFound(format!("no open paper position for {instrument}"))
            })?;
        if bracket_plan.initial_risk_dist.is_none()
            && let Some(sl) = pos.stop_loss
            && (pos.avg_entry_price - sl).abs() > 1e-12
        {
            bracket_plan.initial_risk_dist = Some((pos.avg_entry_price - sl).abs());
        }
        pos.bracket_plan = Some(bracket_plan);
        if max_hold_ms.is_some() {
            pos.max_hold_ms = max_hold_ms;
        }
        Ok(pos.clone())
    }

    /// Modifies or clears `stop_loss` / `take_profit` on an existing open paper position.
    /// Pass `Some(Some(px))` to set, `Some(None)` to clear, or `None` to leave unchanged.
    pub fn modify_position_sl_tp(
        &mut self,
        instrument: &InstrumentId,
        stop_loss: Option<Option<f64>>,
        take_profit: Option<Option<f64>>,
    ) -> GalerResult<PaperPosition> {
        if let Some(Some(sl)) = stop_loss
            && (!sl.is_finite() || sl <= 0.0)
        {
            return Err(GalerError::InvalidInput(
                "stop_loss must be finite and > 0".to_owned(),
            ));
        }
        if let Some(Some(tp)) = take_profit
            && (!tp.is_finite() || tp <= 0.0)
        {
            return Err(GalerError::InvalidInput(
                "take_profit must be finite and > 0".to_owned(),
            ));
        }
        let pos = self
            .positions
            .get_mut(instrument.as_str())
            .filter(|p| p.net_qty.abs() > 1e-12)
            .ok_or_else(|| {
                GalerError::NotFound(format!("no open paper position for {instrument}"))
            })?;
        if let Some(sl_update) = stop_loss {
            pos.stop_loss = sl_update;
        }
        if let Some(tp_update) = take_profit {
            pos.take_profit = tp_update;
        }
        Ok(pos.clone())
    }

    /// Partially closes an open paper position by `close_qty` (clamped to open position size),
    /// preserving any remaining SL/TP brackets if the position remains open.
    pub fn partial_close_position(
        &mut self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        close_qty: f64,
        quote_fallback: Option<(f64, f64, &str)>,
        timestamp_ms: i64,
    ) -> GalerResult<ExecutionReceipt> {
        if self.policy.mode != ExecutionMode::Paper {
            return Err(GalerError::RiskRejected(
                "partial_close_position requires ExecutionMode::Paper".to_owned(),
            ));
        }
        if !close_qty.is_finite() || close_qty <= 0.0 {
            return Err(GalerError::InvalidInput(
                "partial close quantity must be finite and > 0".to_owned(),
            ));
        }
        let (close_side, effective_qty, entry_fallback) = match self.positions.get(instrument.as_str()) {
            Some(pos) if pos.net_qty.abs() > 1e-12 => {
                let side = if pos.net_qty > 0.0 {
                    Side::Sell
                } else {
                    Side::Buy
                };
                (side, close_qty.min(pos.net_qty.abs()), pos.avg_entry_price)
            }
            _ => {
                return Err(GalerError::NotFound(format!(
                    "no open paper position for {instrument}"
                )));
            }
        };

        let plan = match self.plan_order(aggregator, instrument, close_side, effective_qty) {
            Ok(p) => p,
            Err(_) => {
                if let Some((bid, ask, venue_name)) = quote_fallback {
                    self.plan_quote_order(instrument, close_side, effective_qty, bid, ask, venue_name)?
                } else {
                    let (ref_px, venue_hint) = match aggregator.nbbo(instrument) {
                        Ok(nbbo) => {
                            let v = match close_side {
                                Side::Buy => nbbo.best_ask_venue.as_str().to_owned(),
                                Side::Sell => nbbo.best_bid_venue.as_str().to_owned(),
                            };
                            (nbbo.mid_price, v)
                        }
                        Err(err) => {
                            if entry_fallback.is_finite() && entry_fallback > 0.0 {
                                (entry_fallback, "paper".to_owned())
                            } else {
                                return Err(err);
                            }
                        }
                    };
                    self.synthetic_route_plan(
                        instrument,
                        close_side,
                        effective_qty,
                        ref_px,
                        &venue_hint,
                    )?
                }
            }
        };
        self.execute_paper(&plan, timestamp_ms)
    }

    /// Atomically reverses an open paper position from `net_qty` to `-net_qty` (executes `2 * |net_qty|`).
    pub fn reverse_position(
        &mut self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        quote_fallback: Option<(f64, f64, &str)>,
        timestamp_ms: i64,
    ) -> GalerResult<ExecutionReceipt> {
        if self.policy.mode != ExecutionMode::Paper {
            return Err(GalerError::RiskRejected(
                "reverse_position requires ExecutionMode::Paper".to_owned(),
            ));
        }
        let (rev_side, rev_qty, entry_fallback) = match self.positions.get(instrument.as_str()) {
            Some(pos) if pos.net_qty.abs() > 1e-12 => {
                let side = if pos.net_qty > 0.0 {
                    Side::Sell
                } else {
                    Side::Buy
                };
                (side, pos.net_qty.abs() * 2.0, pos.avg_entry_price)
            }
            _ => {
                return Err(GalerError::NotFound(format!(
                    "no open paper position for {instrument}"
                )));
            }
        };

        let plan = match self.plan_order(aggregator, instrument, rev_side, rev_qty) {
            Ok(p) => p,
            Err(_) => {
                if let Some((bid, ask, venue_name)) = quote_fallback {
                    self.plan_quote_order(instrument, rev_side, rev_qty, bid, ask, venue_name)?
                } else {
                    let (ref_px, venue_hint) = match aggregator.nbbo(instrument) {
                        Ok(nbbo) => {
                            let v = match rev_side {
                                Side::Buy => nbbo.best_ask_venue.as_str().to_owned(),
                                Side::Sell => nbbo.best_bid_venue.as_str().to_owned(),
                            };
                            (nbbo.mid_price, v)
                        }
                        Err(err) => {
                            if entry_fallback.is_finite() && entry_fallback > 0.0 {
                                (entry_fallback, "paper".to_owned())
                            } else {
                                return Err(err);
                            }
                        }
                    };
                    self.synthetic_route_plan(instrument, rev_side, rev_qty, ref_px, &venue_hint)?
                }
            }
        };
        self.execute_paper(&plan, timestamp_ms)
    }

    pub fn cancel_order(&mut self, order_id: &str) -> bool {
        let before = self.pending_orders.len();
        self.pending_orders.retain(|o| o.order_id != order_id);
        self.pending_orders.len() < before
    }

    pub fn plan_order(
        &mut self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        side: Side,
        quantity: f64,
    ) -> GalerResult<RoutePlan> {
        if !quantity.is_finite() || quantity <= 0.0 {
            return Err(GalerError::InvalidInput(
                "order quantity must be finite and > 0".to_owned(),
            ));
        }

        let nbbo = aggregator.nbbo(instrument)?;
        if nbbo.is_crossed {
            return Err(GalerError::RiskRejected(format!(
                "crossed NBBO for {instrument}: best_bid {:.4} ({}) > best_ask {:.4} ({}) (spread {:.2} bps)",
                nbbo.best_bid,
                nbbo.best_bid_venue,
                nbbo.best_ask,
                nbbo.best_ask_venue,
                nbbo.spread_bps
            )));
        }
        let levels = aggregator.routable_levels(instrument, side)?;

        let mut remaining = quantity;
        let mut by_venue: BTreeMap<String, (VenueId, f64, f64, f64, u32)> = BTreeMap::new();

        for lvl in levels {
            if remaining <= 1e-12 {
                break;
            }
            if lvl.latency_ms > self.policy.max_venue_latency_ms {
                continue;
            }
            if !self.policy.allowed_venues.is_empty()
                && !self.policy.allowed_venues.contains(&lvl.venue)
            {
                continue;
            }
            let take = remaining.min(lvl.quantity);
            if take <= 0.0 {
                continue;
            }
            let entry = by_venue
                .entry(lvl.venue.as_str().to_owned())
                .or_insert_with(|| (lvl.venue.clone(), 0.0, 0.0, lvl.fee_bps, lvl.latency_ms));
            entry.1 += take;
            entry.2 += take * lvl.price;
            remaining -= take;
        }

        if remaining > 1e-9 {
            return Err(GalerError::RiskRejected(format!(
                "insufficient multi-venue liquidity for {instrument}: unfilled={remaining:.6}"
            )));
        }

        let mut legs = Vec::with_capacity(by_venue.len());
        let mut total_notional = 0.0_f64;
        let mut total_fees = 0.0_f64;

        for (_, (venue, qty, notional, fee_bps, latency_ms)) in by_venue {
            let avg_px = notional / qty;
            let fee = notional * (fee_bps / 10_000.0);
            total_notional += notional;
            total_fees += fee;
            legs.push(RouteLeg {
                venue,
                quantity: qty,
                expected_price: avg_px,
                fee_bps,
                expected_fee: fee,
                latency_ms,
            });
        }

        if total_notional > self.policy.max_order_notional {
            return Err(GalerError::RiskRejected(format!(
                "notional {:.2} exceeds max_order_notional {:.2}",
                total_notional, self.policy.max_order_notional
            )));
        }

        let vwap_price = total_notional / quantity;
        let net_vwap_price = match side {
            Side::Buy => (total_notional + total_fees) / quantity,
            Side::Sell => (total_notional - total_fees) / quantity,
        };
        let estimated_slippage_bps = if nbbo.mid_price > 0.0 {
            match side {
                Side::Buy => ((net_vwap_price - nbbo.mid_price) / nbbo.mid_price) * 10_000.0,
                Side::Sell => ((nbbo.mid_price - net_vwap_price) / nbbo.mid_price) * 10_000.0,
            }
        } else {
            0.0
        };

        if estimated_slippage_bps > self.policy.max_slippage_bps {
            return Err(GalerError::RiskRejected(format!(
                "estimated slippage {:.2} bps exceeds max {:.2} bps",
                estimated_slippage_bps, self.policy.max_slippage_bps
            )));
        }

        let seq = self.alloc_seq();

        Ok(RoutePlan {
            plan_id: format!("plan-{seq:06}"),
            instrument: instrument.clone(),
            side,
            requested_qty: quantity,
            filled_qty: quantity,
            vwap_price,
            net_vwap_price,
            total_notional,
            total_fees,
            estimated_slippage_bps,
            reference_mid: nbbo.mid_price,
            legs,
            mode: self.policy.mode,
        })
    }

    /// Plans a single-venue paper route from an L1 top-of-book quote (used for TradFi equities,
    /// ETFs, FX, and commodities that do not carry multi-venue crypto L2 order books).
    pub fn plan_quote_order(
        &mut self,
        instrument: &InstrumentId,
        side: Side,
        quantity: f64,
        bid: f64,
        ask: f64,
        venue_name: &str,
    ) -> GalerResult<RoutePlan> {
        if !quantity.is_finite() || quantity <= 0.0 {
            return Err(GalerError::InvalidInput(
                "order quantity must be finite and > 0".to_owned(),
            ));
        }
        if !bid.is_finite() || !ask.is_finite() || bid <= 0.0 || ask <= 0.0 {
            return Err(GalerError::InvalidInput(
                "quote bid and ask must be finite and > 0".to_owned(),
            ));
        }
        if bid > ask {
            return Err(GalerError::RiskRejected(format!(
                "crossed quote for {instrument}: bid {bid:.4} > ask {ask:.4}"
            )));
        }
        let fill_price = match side {
            Side::Buy => ask,
            Side::Sell => bid,
        };
        let total_notional = quantity * fill_price;
        if !total_notional.is_finite() || total_notional > self.policy.max_order_notional {
            return Err(GalerError::RiskRejected(format!(
                "notional {:.2} exceeds max_order_notional {:.2}",
                total_notional, self.policy.max_order_notional
            )));
        }
        let venue = VenueId::new(venue_name).or_else(|_| VenueId::new("paper"))?;
        let fee_bps = 1.0_f64;
        let total_fees = total_notional * (fee_bps / 10_000.0);
        let net_vwap_price = match side {
            Side::Buy => (total_notional + total_fees) / quantity,
            Side::Sell => (total_notional - total_fees) / quantity,
        };
        let mid_price = (bid + ask) * 0.5;
        let estimated_slippage_bps = if mid_price > 0.0 {
            match side {
                Side::Buy => ((net_vwap_price - mid_price) / mid_price) * 10_000.0,
                Side::Sell => ((mid_price - net_vwap_price) / mid_price) * 10_000.0,
            }
        } else {
            0.0
        };
        if estimated_slippage_bps > self.policy.max_slippage_bps {
            return Err(GalerError::RiskRejected(format!(
                "estimated slippage {:.2} bps exceeds max {:.2} bps",
                estimated_slippage_bps, self.policy.max_slippage_bps
            )));
        }
        let seq = self.alloc_seq();
        Ok(RoutePlan {
            plan_id: format!("plan-{seq:06}"),
            instrument: instrument.clone(),
            side,
            requested_qty: quantity,
            filled_qty: quantity,
            vwap_price: fill_price,
            net_vwap_price,
            total_notional,
            total_fees,
            estimated_slippage_bps,
            reference_mid: mid_price,
            legs: vec![RouteLeg {
                venue,
                quantity,
                expected_price: fill_price,
                fee_bps,
                expected_fee: total_fees,
                latency_ms: 15,
            }],
            mode: self.policy.mode,
        })
    }

    pub fn execute_paper(
        &mut self,
        plan: &RoutePlan,
        timestamp_ms: i64,
    ) -> GalerResult<ExecutionReceipt> {
        if plan.mode != ExecutionMode::Paper {
            return Err(GalerError::RiskRejected(
                "execute_paper requires ExecutionMode::Paper".to_owned(),
            ));
        }

        let signed_qty = match plan.side {
            Side::Buy => plan.filled_qty,
            Side::Sell => -plan.filled_qty,
        };

        let key = plan.instrument.as_str().to_owned();
        let pos = self.positions.entry(key).or_insert_with(|| PaperPosition {
            instrument: plan.instrument.clone(),
            net_qty: 0.0,
            avg_entry_price: 0.0,
            realized_pnl: 0.0,
            total_fees: 0.0,
            total_funding: 0.0,
            stop_loss: None,
            take_profit: None,
            bracket_plan: None,
            opened_at_ms: timestamp_ms,
            max_hold_ms: None,
        });

        let prev_qty = pos.net_qty;
        let new_qty = prev_qty + signed_qty;
        let mut closed_trade_net_pnl: Option<f64> = None;

        if prev_qty.abs() <= 1e-12 && new_qty.abs() > 1e-12 {
            pos.opened_at_ms = timestamp_ms;
        }

        if (prev_qty >= 0.0 && signed_qty > 0.0) || (prev_qty <= 0.0 && signed_qty < 0.0) {
            let denom = prev_qty.abs() + signed_qty.abs();
            if denom > 0.0 {
                pos.avg_entry_price = (prev_qty.abs() * pos.avg_entry_price
                    + signed_qty.abs() * plan.vwap_price)
                    / denom;
            }
        } else {
            let closed = prev_qty.abs().min(signed_qty.abs());
            let pnl_per_unit = if prev_qty > 0.0 {
                plan.vwap_price - pos.avg_entry_price
            } else {
                pos.avg_entry_price - plan.vwap_price
            };
            let leg_gross_pnl = closed * pnl_per_unit;
            pos.realized_pnl += leg_gross_pnl;
            if new_qty.abs() < 1e-12 {
                closed_trade_net_pnl = Some(leg_gross_pnl - plan.total_fees);
                pos.avg_entry_price = 0.0;
                pos.stop_loss = None;
                pos.take_profit = None;
                pos.bracket_plan = None;
                pos.max_hold_ms = None;
            } else if prev_qty.signum() != new_qty.signum() {
                closed_trade_net_pnl = Some(leg_gross_pnl - plan.total_fees);
                pos.avg_entry_price = plan.vwap_price;
                pos.stop_loss = None;
                pos.take_profit = None;
                pos.bracket_plan = None;
                pos.max_hold_ms = None;
                pos.opened_at_ms = timestamp_ms;
            }
        }
        pos.net_qty = if new_qty.abs() < 1e-12 { 0.0 } else { new_qty };
        pos.total_fees += plan.total_fees;

        if let Some(net_close) = closed_trade_net_pnl {
            if net_close < -1e-9 {
                self.consecutive_losses = self.consecutive_losses.saturating_add(1);
            } else if net_close > 1e-9 {
                self.consecutive_losses = 0;
            }
        }
        let mut mark_map = BTreeMap::new();
        mark_map.insert(plan.instrument.as_str().to_owned(), plan.vwap_price);
        self.update_equity_watermarks(&mark_map, timestamp_ms);

        let seq = self.alloc_seq();
        let receipt = ExecutionReceipt {
            receipt_id: format!("fill-{seq:06}"),
            plan_id: plan.plan_id.clone(),
            instrument: plan.instrument.clone(),
            side: plan.side,
            filled_qty: plan.filled_qty,
            avg_price: plan.vwap_price,
            total_fees: plan.total_fees,
            mode: ExecutionMode::Paper,
            timestamp_ms,
            legs: plan.legs.clone(),
        };
        self.receipts.push(receipt.clone());
        Ok(receipt)
    }

    pub fn execute_paper_with_brackets(
        &mut self,
        plan: &RoutePlan,
        stop_loss: Option<f64>,
        take_profit: Option<f64>,
        timestamp_ms: i64,
    ) -> GalerResult<ExecutionReceipt> {
        self.execute_paper_with_bracket_plan(plan, stop_loss, take_profit, None, None, timestamp_ms)
    }

    /// Executes a paper route plan and attaches SL, TP, optional scaled [`BracketPlan`], and optional
    /// `max_hold_ms` time-stop onto the resulting open position.
    pub fn execute_paper_with_bracket_plan(
        &mut self,
        plan: &RoutePlan,
        stop_loss: Option<f64>,
        take_profit: Option<f64>,
        bracket_plan: Option<BracketPlan>,
        max_hold_ms: Option<i64>,
        timestamp_ms: i64,
    ) -> GalerResult<ExecutionReceipt> {
        if let Some(sl) = stop_loss
            && (!sl.is_finite() || sl <= 0.0)
        {
            return Err(GalerError::InvalidInput(
                "stop_loss must be finite and > 0".to_owned(),
            ));
        }
        if let Some(tp) = take_profit
            && (!tp.is_finite() || tp <= 0.0)
        {
            return Err(GalerError::InvalidInput(
                "take_profit must be finite and > 0".to_owned(),
            ));
        }
        let receipt = self.execute_paper(plan, timestamp_ms)?;
        if let Some(pos) = self.positions.get_mut(plan.instrument.as_str())
            && pos.net_qty.abs() > 1e-12
        {
            if let Some(sl) = stop_loss {
                pos.stop_loss = Some(sl);
            }
            if let Some(tp) = take_profit {
                pos.take_profit = Some(tp);
            }
            if let Some(mut bp) = bracket_plan {
                if bp.initial_risk_dist.is_none()
                    && let Some(sl) = pos.stop_loss
                    && (pos.avg_entry_price - sl).abs() > 1e-12
                {
                    bp.initial_risk_dist = Some((pos.avg_entry_price - sl).abs());
                }
                pos.bracket_plan = Some(bp);
            }
            if max_hold_ms.is_some() {
                pos.max_hold_ms = max_hold_ms;
            }
        }
        Ok(receipt)
    }

    pub fn close_position_market(
        &mut self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        timestamp_ms: i64,
    ) -> GalerResult<ExecutionReceipt> {
        if self.policy.mode != ExecutionMode::Paper {
            return Err(GalerError::RiskRejected(
                "close_position_market requires ExecutionMode::Paper".to_owned(),
            ));
        }
        let (side, qty, fallback_price) = match self.positions.get(instrument.as_str()) {
            Some(pos) if pos.net_qty.abs() > 1e-12 => {
                let close_side = if pos.net_qty > 0.0 {
                    Side::Sell
                } else {
                    Side::Buy
                };
                (close_side, pos.net_qty.abs(), pos.avg_entry_price)
            }
            _ => {
                return Err(GalerError::NotFound(format!(
                    "no open paper position for {instrument}"
                )));
            }
        };

        let plan = match self.plan_order(aggregator, instrument, side, qty) {
            Ok(p) => p,
            Err(_) => {
                let (ref_price, venue_hint) = match aggregator.nbbo(instrument) {
                    Ok(nbbo) => {
                        let venue = match side {
                            Side::Buy => nbbo.best_ask_venue.as_str().to_owned(),
                            Side::Sell => nbbo.best_bid_venue.as_str().to_owned(),
                        };
                        (nbbo.mid_price, venue)
                    }
                    Err(err) => {
                        if fallback_price.is_finite() && fallback_price > 0.0 {
                            (fallback_price, "paper".to_owned())
                        } else {
                            return Err(err);
                        }
                    }
                };
                self.synthetic_route_plan(instrument, side, qty, ref_price, &venue_hint)?
            }
        };

        let receipt = self.execute_paper(&plan, timestamp_ms)?;
        if let Some(pos) = self.positions.get_mut(instrument.as_str()) {
            pos.stop_loss = None;
            pos.take_profit = None;
        }
        Ok(receipt)
    }

    /// Closes an open paper position at a live L1 quote (for TradFi equities/FX/commodities
    /// without multi-venue L2 order books) so realized P&L reflects live market prices.
    pub fn close_position_at_quote(
        &mut self,
        instrument: &InstrumentId,
        bid: f64,
        ask: f64,
        venue_name: &str,
        timestamp_ms: i64,
    ) -> GalerResult<ExecutionReceipt> {
        if self.policy.mode != ExecutionMode::Paper {
            return Err(GalerError::RiskRejected(
                "close_position_at_quote requires ExecutionMode::Paper".to_owned(),
            ));
        }
        let (side, qty) = match self.positions.get(instrument.as_str()) {
            Some(pos) if pos.net_qty.abs() > 1e-12 => {
                let close_side = if pos.net_qty > 0.0 {
                    Side::Sell
                } else {
                    Side::Buy
                };
                (close_side, pos.net_qty.abs())
            }
            _ => {
                return Err(GalerError::NotFound(format!(
                    "no open paper position for {instrument}"
                )));
            }
        };
        let plan = self.plan_quote_order(instrument, side, qty, bid, ask, venue_name)?;
        let receipt = self.execute_paper(&plan, timestamp_ms)?;
        if let Some(pos) = self.positions.get_mut(instrument.as_str()) {
            pos.stop_loss = None;
            pos.take_profit = None;
        }
        Ok(receipt)
    }

    /// Evaluates a single live price tick against pending orders and open position brackets.
    pub fn evaluate_live_price(
        &mut self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        live_price: f64,
        timestamp_ms: i64,
    ) -> Vec<ExecutionReceipt> {
        self.evaluate_live_price_range(
            aggregator,
            instrument,
            live_price,
            live_price,
            live_price,
            timestamp_ms,
        )
    }

    /// Evaluates an intrabar or 60 FPS coalesced price range `(low, high, close, timestamp_ms)`
    /// against all resting orders, scaled [`BracketPlan`] targets (TP1 partial, staged BE, +1.5R
    /// ratchet, Chandelier ATR runner trail, time-stop), and SL/TP brackets using conservative
    /// SL-first ordering so intrabar wicks never miss triggers.
    ///
    /// Resting `Limit` (and `StopLimit` post-trigger) fills execute at post-only maker fees
    /// instead of crossing the book as taker orders.
    pub fn evaluate_live_price_range(
        &mut self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        low: f64,
        high: f64,
        close: f64,
        timestamp_ms: i64,
    ) -> Vec<ExecutionReceipt> {
        if !low.is_finite()
            || !high.is_finite()
            || !close.is_finite()
            || low <= 0.0
            || high <= 0.0
            || close <= 0.0
        {
            return Vec::new();
        }
        let lo = low.min(high).min(close);
        let hi = high.max(low).max(close);
        let is_range_bar = (hi - lo) > 1e-12;

        let mut receipts = Vec::new();

        // 1. Evaluate all resting Limit, Stop, StopLimit, and TrailingStop orders for this instrument.
        let mut remaining = Vec::with_capacity(self.pending_orders.len());
        let mut triggered = Vec::new();
        for mut order in self.pending_orders.drain(..) {
            if order.instrument != *instrument {
                remaining.push(order);
                continue;
            }
            if order
                .expires_at_ms
                .is_some_and(|exp| exp > 0 && timestamp_ms >= exp)
            {
                // Order TTL expired unfilled
                continue;
            }
            let eff_type = order.effective_order_type();
            let should_trigger = match (eff_type, order.side) {
                (OrderType::Limit, Side::Buy) => lo <= order.trigger_price,
                (OrderType::Limit, Side::Sell) => hi >= order.trigger_price,
                (OrderType::Stop, Side::Buy) => hi >= order.trigger_price,
                (OrderType::Stop, Side::Sell) => lo <= order.trigger_price,
                (OrderType::StopLimit, Side::Buy) => {
                    if !order.stop_triggered && hi >= order.trigger_price {
                        order.stop_triggered = true;
                    }
                    let lim = order.limit_price.unwrap_or(order.trigger_price);
                    order.stop_triggered && lo <= lim
                }
                (OrderType::StopLimit, Side::Sell) => {
                    if !order.stop_triggered && lo <= order.trigger_price {
                        order.stop_triggered = true;
                    }
                    let lim = order.limit_price.unwrap_or(order.trigger_price);
                    order.stop_triggered && hi >= lim
                }
                (OrderType::TrailingStop, Side::Sell) => {
                    let offset_frac = order.trailing_offset_bps.unwrap_or(50.0) / 10_000.0;
                    let anchor = order
                        .trailing_anchor_price
                        .map_or(hi, |prev_hi| prev_hi.max(hi));
                    order.trailing_anchor_price = Some(anchor);
                    let dynamic_stop = (anchor * (1.0 - offset_frac)).max(1e-8);
                    order.trigger_price = order.trigger_price.max(dynamic_stop);
                    lo <= order.trigger_price
                }
                (OrderType::TrailingStop, Side::Buy) => {
                    let offset_frac = order.trailing_offset_bps.unwrap_or(50.0) / 10_000.0;
                    let anchor = order
                        .trailing_anchor_price
                        .map_or(lo, |prev_lo| prev_lo.min(lo));
                    order.trailing_anchor_price = Some(anchor);
                    let dynamic_stop = anchor * (1.0 + offset_frac);
                    order.trigger_price = order.trigger_price.min(dynamic_stop);
                    hi >= order.trigger_price
                }
                (OrderType::Market, _) => false,
            };
            if should_trigger {
                triggered.push(order);
            } else {
                remaining.push(order);
            }
        }
        self.pending_orders = remaining;

        let mut newly_opened_this_call = false;
        for order in triggered {
            let eff_qty = if order.reduce_only {
                let open_qty = self
                    .positions
                    .get(instrument.as_str())
                    .map_or(0.0, |p| p.net_qty);
                let reduces = match order.side {
                    Side::Sell => open_qty > 1e-12,
                    Side::Buy => open_qty < -1e-12,
                };
                if !reduces {
                    continue;
                }
                order.quantity.min(open_qty.abs())
            } else {
                order.quantity
            };
            let eff_type = order.effective_order_type();
            let eff_limit = order.limit_price.unwrap_or(order.trigger_price);

            // Resting Limit fills use post-only maker fees directly instead of crossing taker book!
            let plan_res = if matches!(eff_type, OrderType::Limit | OrderType::StopLimit) {
                let (venue_hint, maker_fee_bps) =
                    self.best_venue_fee_hint(aggregator, instrument, true);
                let fill_px = match order.side {
                    Side::Buy => {
                        if hi < eff_limit {
                            close
                        } else {
                            eff_limit
                        }
                    }
                    Side::Sell => {
                        if lo > eff_limit {
                            close
                        } else {
                            eff_limit
                        }
                    }
                };
                self.synthetic_route_plan_with_fee(
                    instrument,
                    order.side,
                    eff_qty,
                    fill_px,
                    &venue_hint,
                    maker_fee_bps,
                )
            } else {
                let stop_fill_px = match order.side {
                    Side::Buy => {
                        if lo > order.trigger_price {
                            close
                        } else if is_range_bar {
                            order.trigger_price
                        } else {
                            close
                        }
                    }
                    Side::Sell => {
                        if hi < order.trigger_price {
                            close
                        } else if is_range_bar {
                            order.trigger_price
                        } else {
                            close
                        }
                    }
                };
                let book_plan = self
                    .plan_order(aggregator, instrument, order.side, eff_qty)
                    .ok()
                    .filter(|plan| {
                        let rel_diff = (plan.vwap_price - stop_fill_px).abs() / stop_fill_px;
                        rel_diff <= 0.0025
                    });
                match book_plan {
                    Some(plan) => Ok(plan),
                    None => {
                        let (venue_hint, taker_fee_bps) =
                            self.best_venue_fee_hint(aggregator, instrument, false);
                        self.synthetic_route_plan_with_fee(
                            instrument,
                            order.side,
                            eff_qty,
                            stop_fill_px,
                            &venue_hint,
                            taker_fee_bps,
                        )
                    }
                }
            };

            if let Ok(plan) = plan_res
                && let Ok(receipt) = self.execute_paper_with_bracket_plan(
                    &plan,
                    order.stop_loss,
                    order.take_profit,
                    order.bracket_plan,
                    order.max_hold_ms,
                    timestamp_ms,
                )
            {
                if !order.reduce_only {
                    newly_opened_this_call = true;
                }
                receipts.push(receipt);
            }
        }

        // 2. Evaluate open position brackets with CONSERVATIVE SL-FIRST ordering:
        //    (a) Stop-Loss first (full exit at adverse SL fill, taker fee)
        //    (b) BracketPlan TP1 partial close (maker fee) -> staged BE (-0.25R) -> +1.5R BE ratchet -> Chandelier ATR trail
        //    (c) Final Take-Profit (TP2 / take_profit)
        //    (d) Vertical Time-Stop (time_stop_ms / max_hold_ms)
        let pos_snapshot = self
            .positions
            .get(instrument.as_str())
            .filter(|p| p.net_qty.abs() > 1e-12)
            .cloned();

        if let Some(pos) = pos_snapshot {
            let is_long = pos.net_qty > 0.0;
            let close_side = if is_long { Side::Sell } else { Side::Buy };
            let abs_qty = pos.net_qty.abs();

            // (a) Conservative SL-FIRST check
            let sl_hit = pos.stop_loss.filter(|sl| sl.is_finite() && *sl > 0.0).and_then(|sl| {
                let touched = if is_long { lo <= sl } else { hi >= sl };
                if !touched {
                    return None;
                }
                let fill_px = if is_long {
                    if hi < sl { close } else { sl }
                } else if lo > sl {
                    close
                } else {
                    sl
                };
                Some(fill_px)
            });

            if let Some(sl_fill_px) = sl_hit {
                let book_aligned = aggregator
                    .nbbo(instrument)
                    .ok()
                    .is_some_and(|n| (n.mid_price - sl_fill_px).abs() / sl_fill_px <= 0.0025);
                let close_res = if book_aligned && !is_range_bar {
                    self.close_position_market(aggregator, instrument, timestamp_ms)
                } else {
                    let (venue_hint, taker_fee_bps) =
                        self.best_venue_fee_hint(aggregator, instrument, false);
                    self.synthetic_route_plan_with_fee(
                        instrument,
                        close_side,
                        abs_qty,
                        sl_fill_px,
                        &venue_hint,
                        taker_fee_bps,
                    )
                    .and_then(|plan| self.execute_paper(&plan, timestamp_ms))
                };
                if let Ok(receipt) = close_res {
                    receipts.push(receipt);
                }
                return receipts;
            }

            // If this very bar/tick just opened the position, conservatively allow SL above
            // (already checked), but do NOT award TP/TP1 from the same bar's pre-entry wick.
            if newly_opened_this_call {
                let mut marks = BTreeMap::new();
                marks.insert(instrument.as_str().to_owned(), close);
                self.update_equity_watermarks(&marks, timestamp_ms);
                return receipts;
            }

            // (b) Scaled Exit BracketPlan (TP1 partial + staged BE + +1.5R ratchet + ATR trail)
            if let Some(mut bp) = pos.bracket_plan.clone() {
                let risk_dist = bp
                    .initial_risk_dist
                    .filter(|r| r.is_finite() && *r > 1e-12)
                    .or_else(|| {
                        pos.stop_loss
                            .map(|sl| (pos.avg_entry_price - sl).abs())
                            .filter(|r| r.is_finite() && *r > 1e-12)
                    });
                if bp.initial_risk_dist.is_none() {
                    bp.initial_risk_dist = risk_dist;
                }

                // TP1 partial close
                if !bp.tp1_hit && bp.tp1_price.is_finite() && bp.tp1_price > 0.0 {
                    let tp1_touched = if is_long {
                        hi >= bp.tp1_price
                    } else {
                        lo <= bp.tp1_price
                    };
                    if tp1_touched {
                        let tp1_frac = bp.tp1_pct.clamp(0.10, 0.90);
                        let partial_qty = (abs_qty * tp1_frac).min(abs_qty);
                        if partial_qty > 1e-12 {
                            let (venue_hint, maker_fee_bps) =
                                self.best_venue_fee_hint(aggregator, instrument, true);
                            if let Ok(plan) = self.synthetic_route_plan_with_fee(
                                instrument,
                                close_side,
                                partial_qty,
                                bp.tp1_price,
                                &venue_hint,
                                maker_fee_bps,
                            ) && let Ok(receipt) = self.execute_paper(&plan, timestamp_ms)
                            {
                                receipts.push(receipt);
                            }
                        }
                        bp.tp1_hit = true;
                        bp.staged_be_active = true;
                        bp.trail_anchor = Some(if is_long { hi } else { lo });
                        // Tighten SL to -0.25R (staged BE) so normal retests don't prematurely stop out runner
                        if let Some(r) = risk_dist
                            && let Some(cur_pos) = self.positions.get_mut(instrument.as_str())
                        {
                            let staged_sl = if is_long {
                                (cur_pos.avg_entry_price - 0.25 * r).max(1e-8)
                            } else {
                                cur_pos.avg_entry_price + 0.25 * r
                            };
                            cur_pos.stop_loss = Some(match cur_pos.stop_loss {
                                Some(prev) if is_long => prev.max(staged_sl),
                                Some(prev) => prev.min(staged_sl),
                                None => staged_sl,
                            });
                        }
                    }
                }

                // +1.5R breakeven ratchet (BE + round_trip_fees) + Chandelier ATR runner trail
                if bp.tp1_hit
                    && let Some(cur_pos) = self.positions.get_mut(instrument.as_str())
                    && cur_pos.net_qty.abs() > 1e-12
                {
                    if let Some(r) = risk_dist {
                        let hit_1_5r = if is_long {
                            hi >= cur_pos.avg_entry_price + 1.5 * r
                        } else {
                            lo <= cur_pos.avg_entry_price - 1.5 * r
                        };
                        if hit_1_5r {
                            let rt_bps = if bp.round_trip_fee_bps.is_finite()
                                && bp.round_trip_fee_bps > 0.0
                            {
                                bp.round_trip_fee_bps
                            } else {
                                12.0
                            };
                            let be_px = bp
                                .be_ratchet_price
                                .filter(|p| p.is_finite() && *p > 0.0)
                                .unwrap_or_else(|| {
                                    let fee_frac = rt_bps / 10_000.0;
                                    if is_long {
                                        cur_pos.avg_entry_price * (1.0 + fee_frac)
                                    } else {
                                        (cur_pos.avg_entry_price * (1.0 - fee_frac)).max(1e-8)
                                    }
                                });
                            bp.be_ratchet_price = Some(be_px);
                            cur_pos.stop_loss = Some(match cur_pos.stop_loss {
                                Some(prev) if is_long => prev.max(be_px),
                                Some(prev) => prev.min(be_px),
                                None => be_px,
                            });
                        }
                    }

                    if let Some(trail_dist) =
                        bp.trail_atr_dist.filter(|d| d.is_finite() && *d > 0.0)
                    {
                        if is_long {
                            let anchor = bp.trail_anchor.map_or(hi, |a| a.max(hi));
                            bp.trail_anchor = Some(anchor);
                            let tr = (anchor - trail_dist).max(1e-8);
                            cur_pos.stop_loss = Some(match cur_pos.stop_loss {
                                Some(prev) => prev.max(tr),
                                None => tr,
                            });
                        } else {
                            let anchor = bp.trail_anchor.map_or(lo, |a| a.min(lo));
                            bp.trail_anchor = Some(anchor);
                            let tr = anchor + trail_dist;
                            cur_pos.stop_loss = Some(match cur_pos.stop_loss {
                                Some(prev) => prev.min(tr),
                                None => tr,
                            });
                        }
                    }

                    cur_pos.bracket_plan = Some(bp.clone());
                }
            }

            // (c) Final Take-Profit check on any remaining open position
            let remaining_after_tp1 = self
                .positions
                .get(instrument.as_str())
                .filter(|p| p.net_qty.abs() > 1e-12)
                .cloned();
            if let Some(cur_pos) = remaining_after_tp1 {
                let rem_qty = cur_pos.net_qty.abs();
                let has_bp = cur_pos.bracket_plan.is_some();
                let tp_hit_px = cur_pos
                    .take_profit
                    .filter(|tp| tp.is_finite() && *tp > 0.0)
                    .and_then(|tp| {
                        let touched = if is_long { hi >= tp } else { lo <= tp };
                        if !touched {
                            return None;
                        }
                        // Exact TP fill for range bars / scaled BracketPlans; preserve legacy scalar fill when no range & no bracket_plan
                        if is_range_bar || has_bp {
                            Some(tp)
                        } else {
                            Some(close)
                        }
                    });
                if let Some(tp_fill_px) = tp_hit_px {
                    let close_res = if has_bp {
                        let (venue_hint, maker_fee_bps) =
                            self.best_venue_fee_hint(aggregator, instrument, true);
                        self.synthetic_route_plan_with_fee(
                            instrument,
                            close_side,
                            rem_qty,
                            tp_fill_px,
                            &venue_hint,
                            maker_fee_bps,
                        )
                        .and_then(|plan| self.execute_paper(&plan, timestamp_ms))
                    } else {
                        let book_aligned = aggregator
                            .nbbo(instrument)
                            .ok()
                            .is_some_and(|n| (n.mid_price - tp_fill_px).abs() / tp_fill_px <= 0.0025);
                        if book_aligned && !is_range_bar {
                            self.close_position_market(aggregator, instrument, timestamp_ms)
                        } else {
                            let (venue_hint, taker_fee_bps) =
                                self.best_venue_fee_hint(aggregator, instrument, false);
                            self.synthetic_route_plan_with_fee(
                                instrument,
                                close_side,
                                rem_qty,
                                tp_fill_px,
                                &venue_hint,
                                taker_fee_bps,
                            )
                            .and_then(|plan| self.execute_paper(&plan, timestamp_ms))
                        }
                    };
                    if let Ok(receipt) = close_res {
                        receipts.push(receipt);
                    }
                    return receipts;
                }

                // (d) Vertical Time-Stop check (`BracketPlan::time_stop_ms` or `PaperPosition::max_hold_ms`)
                let bp_expired = cur_pos
                    .bracket_plan
                    .as_ref()
                    .and_then(|bp| bp.time_stop_ms)
                    .filter(|&ts| ts > 0)
                    .is_some_and(|ts| {
                        if ts > 1_000_000_000_000 {
                            timestamp_ms >= ts
                        } else {
                            cur_pos.opened_at_ms > 0
                                && timestamp_ms.saturating_sub(cur_pos.opened_at_ms) >= ts
                        }
                    });
                let hold_expired = cur_pos
                    .max_hold_ms
                    .filter(|&dur| dur > 0)
                    .is_some_and(|dur| {
                        cur_pos.opened_at_ms > 0
                            && timestamp_ms.saturating_sub(cur_pos.opened_at_ms) >= dur
                    });
                if bp_expired || hold_expired {
                    let (venue_hint, taker_fee_bps) =
                        self.best_venue_fee_hint(aggregator, instrument, false);
                    if let Ok(plan) = self.synthetic_route_plan_with_fee(
                        instrument,
                        close_side,
                        rem_qty,
                        close,
                        &venue_hint,
                        taker_fee_bps,
                    ) && let Ok(receipt) = self.execute_paper(&plan, timestamp_ms)
                    {
                        receipts.push(receipt);
                    }
                }
            }
        }

        let mut marks = BTreeMap::new();
        marks.insert(instrument.as_str().to_owned(), close);
        self.update_equity_watermarks(&marks, timestamp_ms);

        receipts
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use galer_liquidity::{PriceLevel, VenueBook};

    fn sample_aggregator(inst: &InstrumentId, bid: f64, ask: f64) -> LiquidityAggregator {
        let mut agg = LiquidityAggregator::new();
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("coinbase").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(bid, 1.0).unwrap()],
                vec![PriceLevel::new(ask, 0.6).unwrap()],
                5.0,
                15,
                1_000,
            )
            .unwrap(),
        );
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("binance").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(bid - 2.0, 2.0).unwrap()],
                vec![PriceLevel::new(ask + 3.0, 1.5).unwrap()],
                2.0,
                10,
                1_000,
            )
            .unwrap(),
        );
        agg
    }

    #[test]
    fn splits_order_across_venues_and_executes_paper() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let agg = sample_aggregator(&inst, 95_000.0, 95_005.0);

        let mut router = SmartRouter::new(RiskPolicy::default());
        // Order 1.8 BTC: Binance (1.5 BTC @ lower fee-adjusted net ask) fills first, 0.3 BTC routes to Coinbase.
        let plan = router.plan_order(&agg, &inst, Side::Buy, 1.8).unwrap();
        assert_eq!(plan.legs.len(), 2);
        assert!((plan.filled_qty - 1.8).abs() < 1e-9);

        let receipt = router.execute_paper(&plan, 2_000).unwrap();
        assert_eq!(receipt.mode, ExecutionMode::Paper);
        assert_eq!(router.receipts.len(), 1);
    }

    #[test]
    fn resting_limit_buy_triggers_at_or_below_limit_and_attaches_brackets() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let agg = sample_aggregator(&inst, 95_000.0, 95_005.0);
        let mut router = SmartRouter::new(RiskPolicy::default());

        let pending = router
            .place_pending_order(OrderRequest {
                instrument: inst.clone(),
                side: Side::Buy,
                kind: OrderKind::Limit,
                quantity: 0.5,
                trigger_price: 92_000.0,
                stop_loss: Some(90_000.0),
                take_profit: Some(96_000.0),
                timestamp_ms: 1_000,
            })
            .unwrap();
        assert!(pending.order_id.starts_with("ord-"));
        assert_eq!(router.pending_orders.len(), 1);

        // Price above trigger does NOT fill.
        let none = router.evaluate_live_price(&agg, &inst, 92_500.0, 2_000);
        assert!(none.is_empty());
        assert_eq!(router.pending_orders.len(), 1);
        assert!(router.positions.is_empty());

        // Price drops to/below trigger -> fills and attaches SL/TP.
        let fills = router.evaluate_live_price(&agg, &inst, 91_800.0, 3_000);
        assert_eq!(fills.len(), 1);
        assert!(router.pending_orders.is_empty());
        let pos = router.positions.get(inst.as_str()).unwrap();
        assert!((pos.net_qty - 0.5).abs() < 1e-9);
        assert!((pos.avg_entry_price - 91_800.0).abs() < 1e-6);
        assert_eq!(pos.stop_loss, Some(90_000.0));
        assert_eq!(pos.take_profit, Some(96_000.0));
    }

    #[test]
    fn resting_stop_buy_triggers_on_breakout_above_stop() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let agg = sample_aggregator(&inst, 95_000.0, 95_005.0);
        let mut router = SmartRouter::new(RiskPolicy::default());

        let pending = router
            .place_pending_order(OrderRequest {
                instrument: inst.clone(),
                side: Side::Buy,
                kind: OrderKind::Stop,
                quantity: 0.4,
                trigger_price: 96_500.0,
                stop_loss: Some(95_000.0),
                take_profit: Some(99_000.0),
                timestamp_ms: 1_000,
            })
            .unwrap();
        assert_eq!(pending.kind, OrderKind::Stop);

        // Below stop does not trigger.
        assert!(
            router
                .evaluate_live_price(&agg, &inst, 96_499.0, 2_000)
                .is_empty()
        );
        assert_eq!(router.pending_orders.len(), 1);

        // Breakout above stop triggers execution.
        let fills = router.evaluate_live_price(&agg, &inst, 96_600.0, 3_000);
        assert_eq!(fills.len(), 1);
        assert!(router.pending_orders.is_empty());
        let pos = router.positions.get(inst.as_str()).unwrap();
        assert!((pos.net_qty - 0.4).abs() < 1e-9);
        assert_eq!(pos.stop_loss, Some(95_000.0));
        assert_eq!(pos.take_profit, Some(99_000.0));
    }

    #[test]
    fn long_position_auto_closes_on_take_profit_and_stop_loss_with_exact_pnl() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let agg = sample_aggregator(&inst, 95_000.0, 95_005.0);

        // Take Profit case
        let mut router_tp = SmartRouter::new(RiskPolicy::default());
        let plan_tp = router_tp.plan_order(&agg, &inst, Side::Buy, 0.5).unwrap();
        let entry_px = plan_tp.vwap_price;
        router_tp
            .execute_paper_with_brackets(&plan_tp, Some(92_000.0), Some(98_000.0), 1_000)
            .unwrap();

        // Mid-range price does not trigger SL or TP.
        assert!(
            router_tp
                .evaluate_live_price(&agg, &inst, 96_000.0, 2_000)
                .is_empty()
        );

        // Price hits TP @ 98_500 -> auto-closes with exact realized PnL.
        let tp_fills = router_tp.evaluate_live_price(&agg, &inst, 98_500.0, 3_000);
        assert_eq!(tp_fills.len(), 1);
        assert_eq!(tp_fills.first().unwrap().side, Side::Sell);
        let pos_tp = router_tp.positions.get(inst.as_str()).unwrap();
        assert!(pos_tp.net_qty.abs() < 1e-12);
        assert_eq!(pos_tp.stop_loss, None);
        assert_eq!(pos_tp.take_profit, None);
        let expected_tp_pnl = 0.5 * (98_500.0 - entry_px);
        assert!((pos_tp.realized_pnl - expected_tp_pnl).abs() < 1e-6);

        // Stop Loss case
        let mut router_sl = SmartRouter::new(RiskPolicy::default());
        let plan_sl = router_sl.plan_order(&agg, &inst, Side::Buy, 0.5).unwrap();
        let entry_sl_px = plan_sl.vwap_price;
        router_sl
            .execute_paper_with_brackets(&plan_sl, Some(92_000.0), Some(98_000.0), 1_000)
            .unwrap();

        let sl_fills = router_sl.evaluate_live_price(&agg, &inst, 91_500.0, 3_000);
        assert_eq!(sl_fills.len(), 1);
        assert_eq!(sl_fills.first().unwrap().side, Side::Sell);
        let pos_sl = router_sl.positions.get(inst.as_str()).unwrap();
        assert!(pos_sl.net_qty.abs() < 1e-12);
        assert_eq!(pos_sl.stop_loss, None);
        assert_eq!(pos_sl.take_profit, None);
        let expected_sl_pnl = 0.5 * (91_500.0 - entry_sl_px);
        assert!((pos_sl.realized_pnl - expected_sl_pnl).abs() < 1e-6);
    }

    #[test]
    fn cancel_order_and_close_position_market_work_cleanly() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let agg = sample_aggregator(&inst, 95_000.0, 95_005.0);
        let mut router = SmartRouter::new(RiskPolicy::default());

        let ord = router
            .place_pending_order(OrderRequest {
                instrument: inst.clone(),
                side: Side::Sell,
                kind: OrderKind::Limit,
                quantity: 0.25,
                trigger_price: 99_000.0,
                stop_loss: None,
                take_profit: None,
                timestamp_ms: 1_000,
            })
            .unwrap();
        assert!(router.cancel_order(&ord.order_id));
        assert!(!router.cancel_order(&ord.order_id));
        assert!(router.pending_orders.is_empty());

        // Open a long position with brackets, then flatten via close_position_market.
        let plan = router.plan_order(&agg, &inst, Side::Buy, 0.5).unwrap();
        router
            .execute_paper_with_brackets(&plan, Some(90_000.0), Some(100_000.0), 2_000)
            .unwrap();

        let close_receipt = router.close_position_market(&agg, &inst, 3_000).unwrap();
        assert_eq!(close_receipt.side, Side::Sell);
        assert!((close_receipt.filled_qty - 0.5).abs() < 1e-9);
        let pos = router.positions.get(inst.as_str()).unwrap();
        assert!(pos.net_qty.abs() < 1e-12);
        assert_eq!(pos.stop_loss, None);
        assert_eq!(pos.take_profit, None);

        // Closing again when flat returns NotFound.
        assert!(router.close_position_market(&agg, &inst, 4_000).is_err());
    }

    #[test]
    fn plan_order_rejects_crossed_fresh_nbbo_and_filters_stale_crossed_books() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // 1. Fresh crossed books -> explicit RiskRejected
        let mut crossed_agg = LiquidityAggregator::new();
        crossed_agg.upsert_book(
            VenueBook::new(
                VenueId::new("binance").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_050.0, 2.0).unwrap()],
                vec![PriceLevel::new(95_055.0, 2.0).unwrap()],
                2.0,
                10,
                5_000,
            )
            .unwrap(),
        );
        crossed_agg.upsert_book(
            VenueBook::new(
                VenueId::new("bybit").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_000.0, 2.0).unwrap()],
                vec![PriceLevel::new(95_010.0, 2.0).unwrap()],
                2.0,
                12,
                5_000,
            )
            .unwrap(),
        );
        let mut router = SmartRouter::new(RiskPolicy::default());
        let err = router.plan_order(&crossed_agg, &inst, Side::Buy, 0.5).unwrap_err();
        assert!(
            matches!(err, GalerError::RiskRejected(ref msg) if msg.contains("crossed NBBO")),
            "expected RiskRejected on crossed NBBO, got: {err}"
        );

        // 2. Stale crossed secondary book (>1.5s older) -> filtered via fresh_books_for, routes cleanly on Binance only
        let mut stale_agg = LiquidityAggregator::new();
        stale_agg.upsert_book(
            VenueBook::new(
                VenueId::new("okx").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(94_900.0, 2.0).unwrap()],
                vec![PriceLevel::new(94_910.0, 2.0).unwrap()],
                2.0,
                12,
                1_000,
            )
            .unwrap(),
        );
        stale_agg.upsert_book(
            VenueBook::new(
                VenueId::new("binance").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_000.0, 2.0).unwrap()],
                vec![PriceLevel::new(95_005.0, 2.0).unwrap()],
                2.0,
                10,
                5_000,
            )
            .unwrap(),
        );
        let plan = router.plan_order(&stale_agg, &inst, Side::Buy, 0.5).unwrap();
        assert_eq!(plan.legs.len(), 1);
        assert_eq!(plan.legs.first().unwrap().venue.as_str(), "binance");
        assert!((plan.vwap_price - 95_005.0).abs() < 1e-6);
    }

    #[test]
    fn plan_quote_order_supports_tradfi_l1_without_fake_crypto_books() {
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let mut router = SmartRouter::new(RiskPolicy::default());
        let plan = router
            .plan_quote_order(&nvda, Side::Buy, 10.0, 142.75, 142.85, "nasdaq")
            .unwrap();
        assert_eq!(plan.legs.len(), 1);
        assert_eq!(plan.legs.first().unwrap().venue.as_str(), "nasdaq");
        assert!((plan.vwap_price - 142.85).abs() < 1e-6);

        // Crossed L1 quote rejected explicitly
        assert!(
            router
                .plan_quote_order(&nvda, Side::Buy, 10.0, 143.00, 142.50, "nasdaq")
                .is_err()
        );
    }

    #[test]
    fn pro_orders_stop_limit_trailing_stop_reduce_only_post_only_partial_close_and_reverse() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let agg = sample_aggregator(&inst, 95_000.0, 95_005.0);
        let mut router = SmartRouter::new(RiskPolicy::default());

        // 1. Post-only buy limit crossing best ask (95_005) is rejected
        assert!(
            router
                .place_pro_pending_order(
                    ProOrderRequest {
                        instrument: inst.clone(),
                        side: Side::Buy,
                        order_type: OrderType::Limit,
                        quantity: 0.2,
                        trigger_price: 95_010.0,
                        limit_price: Some(95_010.0),
                        time_in_force: TimeInForce::Gtc,
                        reduce_only: false,
                        post_only: true,
                        trailing_offset_bps: None,
                        stop_loss: None,
                        take_profit: None,
                        timestamp_ms: 1_000,
                    },
                    Some((95_000.0, 95_005.0)),
                )
                .is_err()
        );

        // 2. Reduce-only sell when flat is rejected
        assert!(
            router
                .place_pro_pending_order(
                    ProOrderRequest {
                        instrument: inst.clone(),
                        side: Side::Sell,
                        order_type: OrderType::Limit,
                        quantity: 0.2,
                        trigger_price: 96_000.0,
                        limit_price: Some(96_000.0),
                        time_in_force: TimeInForce::Gtc,
                        reduce_only: true,
                        post_only: false,
                        trailing_offset_bps: None,
                        stop_loss: None,
                        take_profit: None,
                        timestamp_ms: 1_000,
                    },
                    None,
                )
                .is_err()
        );

        // 3. Stop-Limit buy: triggers at 96_000, fills only when price <= 96_100
        let _sl_ord = router
            .place_pro_pending_order(
                ProOrderRequest {
                    instrument: inst.clone(),
                    side: Side::Buy,
                    order_type: OrderType::StopLimit,
                    quantity: 0.5,
                    trigger_price: 96_000.0,
                    limit_price: Some(96_100.0),
                    time_in_force: TimeInForce::Gtc,
                    reduce_only: false,
                    post_only: false,
                    trailing_offset_bps: None,
                    stop_loss: None,
                    take_profit: None,
                    timestamp_ms: 1_000,
                },
                None,
            )
            .unwrap();
        // Gap past limit (96_250) arms stop_triggered but does NOT fill above 96_100
        assert!(router.evaluate_live_price(&agg, &inst, 96_250.0, 2_000).is_empty());
        assert!(router.pending_orders.first().unwrap().stop_triggered);
        // Pulls back to 96_050 (<= 96_100) -> fills!
        let sl_fills = router.evaluate_live_price(&agg, &inst, 96_050.0, 3_000);
        assert_eq!(sl_fills.len(), 1);
        assert!((router.positions.get(inst.as_str()).unwrap().net_qty - 0.5).abs() < 1e-9);

        // 4. Modify SL/TP on open position
        let updated_pos = router
            .modify_position_sl_tp(&inst, Some(Some(94_000.0)), Some(Some(102_000.0)))
            .unwrap();
        assert_eq!(updated_pos.stop_loss, Some(94_000.0));
        assert_eq!(updated_pos.take_profit, Some(102_000.0));

        // 5. Partial close 50% (0.25 BTC) preserves remaining 0.25 BTC + brackets
        let p_rec = router
            .partial_close_position(&agg, &inst, 0.25, None, 4_000)
            .unwrap();
        assert!((p_rec.filled_qty - 0.25).abs() < 1e-9);
        assert!((router.positions.get(inst.as_str()).unwrap().net_qty - 0.25).abs() < 1e-9);
        assert_eq!(router.positions.get(inst.as_str()).unwrap().stop_loss, Some(94_000.0));

        // 6. Trailing Stop Sell (100 bps = 1%) ratchets up as price rallies to 100_000, triggers at 98_900
        let _ts_ord = router
            .place_pro_pending_order(
                ProOrderRequest {
                    instrument: inst.clone(),
                    side: Side::Sell,
                    order_type: OrderType::TrailingStop,
                    quantity: 0.25,
                    trigger_price: 96_000.0,
                    limit_price: None,
                    time_in_force: TimeInForce::Gtc,
                    reduce_only: true,
                    post_only: false,
                    trailing_offset_bps: Some(100.0),
                    stop_loss: None,
                    take_profit: None,
                    timestamp_ms: 4_500,
                },
                None,
            )
            .unwrap();
        // Rally to 100_000 ratchets trailing stop up to 99_000 without triggering
        assert!(router.evaluate_live_price(&agg, &inst, 100_000.0, 5_000).is_empty());
        assert!((router.pending_orders.first().unwrap().trigger_price - 99_000.0).abs() < 1e-6);
        // Drop to 98_900 triggers trailing stop and closes remaining 0.25 BTC
        let ts_fills = router.evaluate_live_price(&agg, &inst, 98_900.0, 6_000);
        assert_eq!(ts_fills.len(), 1);
        assert!(router.positions.get(inst.as_str()).unwrap().net_qty.abs() < 1e-12);

        // 7. Reverse position: open +0.4 BTC then reverse -> -0.4 BTC
        let plan = router.plan_order(&agg, &inst, Side::Buy, 0.4).unwrap();
        router.execute_paper(&plan, 7_000).unwrap();
        let rev = router.reverse_position(&agg, &inst, None, 8_000).unwrap();
        assert_eq!(rev.side, Side::Sell);
        assert!((rev.filled_qty - 0.8).abs() < 1e-9);
        assert!((router.positions.get(inst.as_str()).unwrap().net_qty + 0.4).abs() < 1e-9);
    }

    #[test]
    fn honest_equity_scaled_bracket_plan_maker_limit_and_circuit_breakers_work() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut agg = LiquidityAggregator::new();
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("binance").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(99_995.0, 2.0).unwrap()],
                vec![PriceLevel::new(100_005.0, 2.0).unwrap()],
                10.0,
                8,
                1_000,
            )
            .unwrap()
            .with_maker_taker_fees(2.0, 10.0),
        );

        let mut router = SmartRouter::new(RiskPolicy::default());
        let ord = router
            .place_pro_pending_order(
                ProOrderRequest {
                    instrument: inst.clone(),
                    side: Side::Buy,
                    order_type: OrderType::Limit,
                    quantity: 1.0,
                    trigger_price: 99_500.0,
                    limit_price: Some(99_500.0),
                    time_in_force: TimeInForce::Gtc,
                    reduce_only: false,
                    post_only: true,
                    trailing_offset_bps: None,
                    stop_loss: Some(98_500.0),
                    take_profit: Some(102_000.0),
                    timestamp_ms: 1_000,
                },
                Some((99_995.0, 100_005.0)),
            )
            .unwrap();
        assert!(router.set_pending_order_bracket_plan(
            &ord.order_id,
            Some(BracketPlan {
                tp1_price: 100_500.0,
                tp1_pct: 0.50,
                tp1_hit: false,
                be_ratchet_price: None,
                staged_be_active: false,
                trail_atr_dist: Some(400.0),
                trail_anchor: None,
                time_stop_ms: Some(10_000),
                initial_risk_dist: Some(1_000.0),
                round_trip_fee_bps: 12.0,
            }),
            Some(10_000),
            None,
        ));

        // Intrabar wick touches 99_500 -> fills at exact limit with MAKER fee (2 bps, NOT 10 bps!)
        let fills = router.evaluate_live_price_range(&agg, &inst, 99_400.0, 99_800.0, 99_700.0, 2_000);
        assert_eq!(fills.len(), 1);
        let fill = fills.first().unwrap();
        assert!((fill.avg_price - 99_500.0).abs() < 1e-6);
        assert!((fill.legs.first().unwrap().fee_bps - 2.0).abs() < 1e-6);

        // Honest paper_equity includes unrealized PnL minus fees & funding!
        router.accrue_funding(&inst, 1.0, 100_000.0, 8 * 3_600_000);
        let mut marks = BTreeMap::new();
        marks.insert(inst.as_str().to_owned(), 100_000.0);
        let eq = router.paper_equity(&marks);
        let expected = 100_000.0 + 500.0 - fill.total_fees - router.total_funding_paid();
        assert!((eq - expected).abs() < 1e-6);
        assert!(router.summary(&marks).unrealized_pnl > 499.0);

        // Touch TP1 (100_500) -> partial close 50% (0.5 BTC) + staged BE to -0.25R (99_250)
        let tp1_fills =
            router.evaluate_live_price_range(&agg, &inst, 99_900.0, 100_600.0, 100_400.0, 3_000);
        assert_eq!(tp1_fills.len(), 1);
        assert!((tp1_fills.first().unwrap().filled_qty - 0.5).abs() < 1e-9);
        let pos_after_tp1 = router.positions.get(inst.as_str()).unwrap();
        assert!((pos_after_tp1.net_qty - 0.5).abs() < 1e-9);
        assert!(pos_after_tp1.bracket_plan.as_ref().unwrap().tp1_hit);
        assert!(pos_after_tp1.stop_loss.unwrap() >= 99_250.0);

        // Rally to +1.5R (101_000) -> ratchets SL to BE + round_trip_fees (> 99_500) and trails at 100_600
        let _ = router.evaluate_live_price_range(&agg, &inst, 100_500.0, 101_100.0, 101_000.0, 4_000);
        let pos_after_ratchet = router.positions.get(inst.as_str()).unwrap();
        assert!(pos_after_ratchet.stop_loss.unwrap() >= 100_700.0);

        // Time-stop triggers flat close if held past 10_000 ms
        let ts_fills =
            router.evaluate_live_price_range(&agg, &inst, 100_800.0, 101_000.0, 100_900.0, 15_000);
        assert_eq!(ts_fills.len(), 1);
        assert!(router.positions.get(inst.as_str()).unwrap().net_qty.abs() < 1e-12);

        // Circuit breakers: consecutive loss streak + daily loss + drawdown throttle
        router.consecutive_losses = 4;
        assert!(router.check_circuit_breakers(&marks).is_some());
        router.consecutive_losses = 0;
        router.high_water_mark_equity = 110_000.0;
        // ~9% DD from 110k -> 100k => 0.25x throttle
        let throttle = router.drawdown_throttle_multiplier(&BTreeMap::new());
        assert!((throttle - 0.25).abs() < 1e-6);
    }
}
