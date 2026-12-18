use galer_liquidity::LiquidityAggregator;
use galer_types::{ExecutionMode, GalerError, GalerResult, InstrumentId, OrderKind, Side, VenueId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Pre-trade safety & agentic execution guardrails.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiskPolicy {
    pub mode: ExecutionMode,
    pub max_order_notional: f64,
    pub max_slippage_bps: f64,
    pub max_venue_latency_ms: u32,
    pub allowed_venues: Vec<VenueId>,
}

impl Default for RiskPolicy {
    fn default() -> Self {
        Self {
            mode: ExecutionMode::Paper,
            max_order_notional: 250_000.0,
            max_slippage_bps: 35.0,
            max_venue_latency_ms: 250,
            allowed_venues: Vec::new(),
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

/// Live paper position tracked per instrument.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperPosition {
    pub instrument: InstrumentId,
    pub net_qty: f64,
    pub avg_entry_price: f64,
    pub realized_pnl: f64,
    pub total_fees: f64,
    #[serde(default)]
    pub stop_loss: Option<f64>,
    #[serde(default)]
    pub take_profit: Option<f64>,
}

/// Resting conditional order (Limit or Stop) tracked by the smart router.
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

/// Smart multi-venue order router + deterministic paper execution engine.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SmartRouter {
    pub policy: RiskPolicy,
    next_seq: u64,
    pub positions: BTreeMap<String, PaperPosition>,
    pub receipts: Vec<ExecutionReceipt>,
    #[serde(default)]
    pub pending_orders: Vec<PendingOrder>,
}

impl SmartRouter {
    pub fn new(policy: RiskPolicy) -> Self {
        Self {
            policy,
            next_seq: 1,
            positions: BTreeMap::new(),
            receipts: Vec::new(),
            pending_orders: Vec::new(),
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

    fn synthetic_route_plan(
        &mut self,
        instrument: &InstrumentId,
        side: Side,
        quantity: f64,
        price: f64,
        venue_name: &str,
    ) -> GalerResult<RoutePlan> {
        if !quantity.is_finite() || quantity <= 0.0 || !price.is_finite() || price <= 0.0 {
            return Err(GalerError::InvalidInput(
                "synthetic fill requires finite positive quantity and price".to_owned(),
            ));
        }
        let venue = VenueId::new(venue_name).or_else(|_| VenueId::new("paper"))?;
        let fee_bps = 2.0_f64;
        let total_notional = quantity * price;
        let total_fees = total_notional * (fee_bps / 10_000.0);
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
                fee_bps,
                expected_fee: total_fees,
                latency_ms: 1,
            }],
            mode: self.policy.mode,
        })
    }

    pub fn place_pending_order(&mut self, req: OrderRequest) -> GalerResult<PendingOrder> {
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
        if req.kind == OrderKind::Market {
            return Err(GalerError::InvalidInput(
                "pending order kind must be Limit or Stop".to_owned(),
            ));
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
        let notional = req.quantity * req.trigger_price;
        if !notional.is_finite() || notional > self.policy.max_order_notional {
            return Err(GalerError::RiskRejected(format!(
                "pending order notional {:.2} exceeds max_order_notional {:.2}",
                notional, self.policy.max_order_notional
            )));
        }

        let seq = self.alloc_seq();
        let order = PendingOrder {
            order_id: format!("ord-{seq:06}"),
            instrument: req.instrument,
            side: req.side,
            kind: req.kind,
            quantity: req.quantity,
            trigger_price: req.trigger_price,
            stop_loss: req.stop_loss,
            take_profit: req.take_profit,
            created_at_ms: req.timestamp_ms,
        };
        self.pending_orders.push(order.clone());
        Ok(order)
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
            stop_loss: None,
            take_profit: None,
        });

        let prev_qty = pos.net_qty;
        let new_qty = prev_qty + signed_qty;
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
            pos.realized_pnl += closed * pnl_per_unit;
            if new_qty.abs() < 1e-12 {
                pos.avg_entry_price = 0.0;
                pos.stop_loss = None;
                pos.take_profit = None;
            } else if prev_qty.signum() != new_qty.signum() {
                pos.avg_entry_price = plan.vwap_price;
                pos.stop_loss = None;
                pos.take_profit = None;
            }
        }
        pos.net_qty = if new_qty.abs() < 1e-12 { 0.0 } else { new_qty };
        pos.total_fees += plan.total_fees;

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

    pub fn evaluate_live_price(
        &mut self,
        aggregator: &LiquidityAggregator,
        instrument: &InstrumentId,
        live_price: f64,
        timestamp_ms: i64,
    ) -> Vec<ExecutionReceipt> {
        if !live_price.is_finite() || live_price <= 0.0 {
            return Vec::new();
        }

        let mut receipts = Vec::new();

        // 1. Evaluate all resting Limit/Stop orders for this instrument.
        let mut remaining = Vec::with_capacity(self.pending_orders.len());
        let mut triggered = Vec::new();
        for order in self.pending_orders.drain(..) {
            let should_trigger = order.instrument == *instrument
                && match (order.kind, order.side) {
                    (OrderKind::Limit, Side::Buy) => live_price <= order.trigger_price,
                    (OrderKind::Limit, Side::Sell) => live_price >= order.trigger_price,
                    (OrderKind::Stop, Side::Buy) => live_price >= order.trigger_price,
                    (OrderKind::Stop, Side::Sell) => live_price <= order.trigger_price,
                    (OrderKind::Market, _) => false,
                };
            if should_trigger {
                triggered.push(order);
            } else {
                remaining.push(order);
            }
        }
        self.pending_orders = remaining;

        for order in triggered {
            let book_plan = self
                .plan_order(aggregator, instrument, order.side, order.quantity)
                .ok()
                .filter(|plan| {
                    let rel_diff = (plan.vwap_price - live_price).abs() / live_price;
                    let respects_limit = match (order.kind, order.side) {
                        (OrderKind::Limit, Side::Buy) => plan.vwap_price <= order.trigger_price,
                        (OrderKind::Limit, Side::Sell) => plan.vwap_price >= order.trigger_price,
                        _ => true,
                    };
                    rel_diff <= 0.0025 && respects_limit
                });
            let plan_res = match book_plan {
                Some(plan) => Ok(plan),
                None => {
                    let venue_hint = aggregator
                        .nbbo(instrument)
                        .ok()
                        .map(|n| match order.side {
                            Side::Buy => n.best_ask_venue.as_str().to_owned(),
                            Side::Sell => n.best_bid_venue.as_str().to_owned(),
                        })
                        .unwrap_or_else(|| "paper".to_owned());
                    self.synthetic_route_plan(
                        instrument,
                        order.side,
                        order.quantity,
                        live_price,
                        &venue_hint,
                    )
                }
            };
            if let Ok(plan) = plan_res
                && let Ok(receipt) = self.execute_paper_with_brackets(
                    &plan,
                    order.stop_loss,
                    order.take_profit,
                    timestamp_ms,
                )
            {
                receipts.push(receipt);
            }
        }

        // 2. Evaluate Stop Loss / Take Profit brackets on any open position for this instrument.
        let bracket_close = self.positions.get(instrument.as_str()).and_then(|pos| {
            if pos.net_qty > 1e-12 {
                let hit_sl = pos.stop_loss.is_some_and(|sl| live_price <= sl);
                let hit_tp = pos.take_profit.is_some_and(|tp| live_price >= tp);
                (hit_sl || hit_tp).then_some((Side::Sell, pos.net_qty.abs()))
            } else if pos.net_qty < -1e-12 {
                let hit_sl = pos.stop_loss.is_some_and(|sl| live_price >= sl);
                let hit_tp = pos.take_profit.is_some_and(|tp| live_price <= tp);
                (hit_sl || hit_tp).then_some((Side::Buy, pos.net_qty.abs()))
            } else {
                None
            }
        });

        if let Some((close_side, close_qty)) = bracket_close {
            let book_aligned = aggregator
                .nbbo(instrument)
                .ok()
                .is_some_and(|n| (n.mid_price - live_price).abs() / live_price <= 0.0025);
            let close_res = if book_aligned {
                self.close_position_market(aggregator, instrument, timestamp_ms)
            } else {
                let venue_hint = aggregator
                    .nbbo(instrument)
                    .ok()
                    .map(|n| match close_side {
                        Side::Buy => n.best_ask_venue.as_str().to_owned(),
                        Side::Sell => n.best_bid_venue.as_str().to_owned(),
                    })
                    .unwrap_or_else(|| "paper".to_owned());
                self.synthetic_route_plan(
                    instrument,
                    close_side,
                    close_qty,
                    live_price,
                    &venue_hint,
                )
                .and_then(|plan| self.execute_paper(&plan, timestamp_ms))
            };
            if let Ok(receipt) = close_res {
                if let Some(pos) = self.positions.get_mut(instrument.as_str())
                    && pos.net_qty.abs() <= 1e-12
                {
                    pos.stop_loss = None;
                    pos.take_profit = None;
                }
                receipts.push(receipt);
            }
        }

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
}
