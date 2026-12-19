use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum paired shadow trade records retained in [`ShadowLedger`].
pub const MAX_SHADOW_RECORDS: usize = 2_000;

/// 95% Wilson score interval `(lower_pct, upper_pct)` in `0.0..=100.0`.
pub fn wilson_ci_95_pct(wins: usize, n: usize) -> (f64, f64) {
    if n == 0 {
        return (0.0, 0.0);
    }
    let nf = n as f64;
    let p = (wins as f64 / nf).clamp(0.0, 1.0);
    let z = 1.959_963_984_540_054_f64;
    let z2 = z * z;
    let denom = 1.0 + z2 / nf;
    let center = (p + z2 / (2.0 * nf)) / denom;
    let half = (z / denom) * ((p * (1.0 - p) / nf) + (z2 / (4.0 * nf * nf))).max(0.0).sqrt();
    let lb = ((center - half).clamp(0.0, 1.0)) * 100.0;
    let ub = ((center + half).clamp(0.0, 1.0)) * 100.0;
    (lb, ub)
}

/// Input payload for recording a paired A/B shadow forward-test trade on any non-VETO signal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowSignalInput {
    pub symbol: String,
    #[serde(default)]
    pub asset_class: String,
    #[serde(default)]
    pub timeframe: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub regime: String,
    #[serde(default)]
    pub setup_family: String,
    /// `1` for Long, `-1` for Short.
    pub direction: i8,
    pub entry_limit_px: f64,
    pub entry_market_px: f64,
    pub sl_px: f64,
    pub tp1_px: f64,
    pub tp2_px: f64,
    #[serde(default)]
    pub trail_atr: f64,
    #[serde(default)]
    pub horizon_ms: i64,
    #[serde(default)]
    pub ttl_ms: i64,
    #[serde(default = "default_predicted_p_tp")]
    pub predicted_p_tp: f64,
    #[serde(default = "default_maker_fee_bps")]
    pub maker_fee_bps: f64,
    #[serde(default = "default_taker_fee_bps")]
    pub taker_fee_bps: f64,
    #[serde(default)]
    pub funding_bps_per_8h: f64,
    #[serde(default)]
    pub is_synthetic: bool,
}

fn default_predicted_p_tp() -> f64 {
    0.5
}

fn default_maker_fee_bps() -> f64 {
    2.0
}

fn default_taker_fee_bps() -> f64 {
    10.0
}

/// Paired A/B execution methodology evaluated side-by-side on live market ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowVariant {
    /// Variant A: Post-only pullback limit entry (with TTL) + TP1 partial + staged BE + ATR trail.
    PullbackLimitScaled,
    /// Variant B: Immediate market entry + taker fees + fixed SL/TP baseline.
    MarketFixedBaseline,
}

/// Terminal outcome reason for a closed [`ShadowTradeRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowCloseReason {
    TpHit,
    Tp1ThenBe,
    Tp1ThenTrail,
    Tp1ThenTimeStop,
    SlHit,
    TimeStop,
    ExpiredUnfilled,
}

/// Lifecycle state of a single shadow forward-test trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowTradeStatus {
    PendingLimit,
    Open,
    Tp1Partial,
    Closed(ShadowCloseReason),
}

impl ShadowTradeStatus {
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Closed(_))
    }

    pub const fn is_closed(self) -> bool {
        matches!(self, Self::Closed(_))
    }
}

/// Individual shadow trade record tracked live tick-by-tick inside [`ShadowLedger`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowTradeRecord {
    pub id: String,
    pub pair_id: String,
    pub variant: ShadowVariant,
    pub symbol: String,
    #[serde(default)]
    pub asset_class: String,
    #[serde(default)]
    pub timeframe: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub regime: String,
    #[serde(default)]
    pub setup_family: String,
    pub direction: i8,
    pub created_at_ms: i64,
    #[serde(default)]
    pub filled_at_ms: Option<i64>,
    #[serde(default)]
    pub closed_at_ms: Option<i64>,
    pub expires_at_ms: i64,
    pub horizon_ms: i64,
    pub horizon_end_ms: i64,
    pub entry_px: f64,
    pub sl_px: f64,
    pub active_sl_px: f64,
    pub tp1_px: f64,
    pub tp2_px: f64,
    #[serde(default)]
    pub trail_atr: f64,
    #[serde(default)]
    pub trail_anchor: Option<f64>,
    #[serde(default)]
    pub be_ratcheted: bool,
    pub risk_dist: f64,
    #[serde(default = "default_predicted_p_tp")]
    pub predicted_p_tp: f64,
    #[serde(default = "default_maker_fee_bps")]
    pub maker_fee_bps: f64,
    #[serde(default = "default_taker_fee_bps")]
    pub taker_fee_bps: f64,
    #[serde(default)]
    pub funding_bps_per_8h: f64,
    #[serde(default)]
    pub is_synthetic: bool,
    pub status: ShadowTradeStatus,
    pub remaining_frac: f64,
    #[serde(default)]
    pub realized_gross_r: f64,
    #[serde(default)]
    pub realized_net_r: f64,
    #[serde(default)]
    pub friction_r: f64,
    #[serde(default)]
    pub funding_accrued_r: f64,
    #[serde(default)]
    pub last_funding_ms: i64,
    #[serde(default)]
    pub mfe_r: f64,
    #[serde(default)]
    pub mae_r: f64,
}

/// Aggregated statistical scorecard metrics for one variant, regime, or overall pool.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ShadowVariantMetrics {
    pub n_signals: usize,
    pub n_filled: usize,
    pub n_closed: usize,
    pub n_open: usize,
    pub n_pending: usize,
    pub n_expired: usize,
    pub fill_rate_pct: f64,
    pub win_rate_pct: f64,
    pub wilson_lb_pct: f64,
    pub wilson_ub_pct: f64,
    pub net_expectancy_r: f64,
    pub profit_factor: Option<f64>,
    pub avg_win_r: f64,
    pub avg_loss_r: f64,
    pub max_drawdown_r: f64,
    pub mfe_capture_pct: f64,
    pub winner_mae_p90_r: f64,
    pub avg_friction_r: f64,
    pub brier_score: Option<f64>,
}

/// Complete live Strategy Scorecard comparing paired A/B variants and regime slices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ShadowScorecard {
    pub total_records: usize,
    pub aggregate: ShadowVariantMetrics,
    pub pullback_limit_scaled: ShadowVariantMetrics,
    pub market_fixed_baseline: ShadowVariantMetrics,
    /// Expectancy uplift in R (`PullbackLimitScaled - MarketFixedBaseline`).
    pub ev_delta_r: f64,
    /// Average friction saved in R (`MarketFixedBaseline - PullbackLimitScaled`).
    pub friction_saved_r: f64,
    pub by_regime: BTreeMap<String, ShadowVariantMetrics>,
}

/// Paired A/B live shadow forward-testing ledger (bounded 2,000-record ring buffer).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShadowLedger {
    #[serde(default)]
    pub records: Vec<ShadowTradeRecord>,
    #[serde(default)]
    next_seq: u64,
}

impl ShadowLedger {
    pub fn new() -> Self {
        Self {
            records: Vec::new(),
            next_seq: 1,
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

    fn normalize_symbol(sym: &str) -> String {
        sym.trim().to_ascii_uppercase()
    }

    fn symbols_match(record_sym: &str, incoming_sym: &str) -> bool {
        if record_sym.eq_ignore_ascii_case(incoming_sym) {
            return true;
        }
        let r_short = record_sym
            .split_once(':')
            .map_or(record_sym, |(_, s)| s);
        let i_short = incoming_sym
            .split_once(':')
            .map_or(incoming_sym, |(_, s)| s);
        r_short.eq_ignore_ascii_case(i_short)
    }

    /// Returns `true` if there is at least one non-synthetic active (pending or open) shadow trade
    /// watching `symbol`.
    pub fn has_active_for(&self, symbol: &str) -> bool {
        let norm = Self::normalize_symbol(symbol);
        if norm.is_empty() {
            return false;
        }
        self.records
            .iter()
            .any(|r| !r.is_synthetic && r.status.is_active() && Self::symbols_match(&r.symbol, &norm))
    }

    /// Clears all shadow trade records.
    pub fn reset(&mut self) {
        self.records.clear();
        self.next_seq = 1;
    }

    fn enforce_ring_cap(&mut self) {
        while self.records.len() > MAX_SHADOW_RECORDS {
            if let Some(pos) = self.records.iter().position(|r| r.status.is_closed()) {
                let _ = self.records.remove(pos);
            } else {
                let _ = self.records.remove(0);
            }
        }
    }

    /// Records a paired A/B shadow forward-test (`PullbackLimitScaled` + `MarketFixedBaseline`)
    /// for a non-VETO signal. Ignores synthetic signals (`input.is_synthetic == true`) or invalid geometry.
    pub fn record_signal(&mut self, input: ShadowSignalInput, ts_ms: i64) -> Option<(String, String)> {
        if input.is_synthetic {
            return None;
        }
        if input.direction != 1 && input.direction != -1 {
            return None;
        }
        let sym = Self::normalize_symbol(&input.symbol);
        if sym.is_empty() {
            return None;
        }
        if !input.entry_market_px.is_finite()
            || input.entry_market_px <= 0.0
            || !input.sl_px.is_finite()
            || input.sl_px <= 0.0
        {
            return None;
        }
        let is_long = input.direction > 0;
        let market_valid = if is_long {
            input.sl_px < input.entry_market_px
        } else {
            input.sl_px > input.entry_market_px
        };
        if !market_valid {
            return None;
        }

        let limit_entry = if input.entry_limit_px.is_finite()
            && input.entry_limit_px > 0.0
            && ((is_long && input.sl_px < input.entry_limit_px)
                || (!is_long && input.sl_px > input.entry_limit_px))
        {
            input.entry_limit_px
        } else {
            input.entry_market_px
        };

        let risk_a = (limit_entry - input.sl_px).abs();
        let risk_b = (input.entry_market_px - input.sl_px).abs();
        if !risk_a.is_finite() || risk_a <= 1e-12 || !risk_b.is_finite() || risk_b <= 1e-12 {
            return None;
        }

        let eff_tp1 = if input.tp1_px.is_finite()
            && input.tp1_px > 0.0
            && ((is_long && input.tp1_px > limit_entry) || (!is_long && input.tp1_px < limit_entry))
        {
            input.tp1_px
        } else if is_long {
            limit_entry + risk_a * 1.1
        } else {
            (limit_entry - risk_a * 1.1).max(1e-8)
        };
        let eff_tp2 = if input.tp2_px.is_finite()
            && input.tp2_px > 0.0
            && ((is_long && input.tp2_px > eff_tp1) || (!is_long && input.tp2_px < eff_tp1))
        {
            input.tp2_px
        } else if is_long {
            limit_entry + risk_a * 2.2
        } else {
            (limit_entry - risk_a * 2.2).max(1e-8)
        };

        let horizon_ms = if input.horizon_ms > 0 {
            input.horizon_ms
        } else {
            14_400_000 // default 4h
        };
        let ttl_ms = if input.ttl_ms > 0 {
            input.ttl_ms
        } else {
            3_600_000 // default 1h limit TTL
        };
        let maker_fee = if input.maker_fee_bps.is_finite() && input.maker_fee_bps >= 0.0 {
            input.maker_fee_bps.clamp(0.0, 500.0)
        } else {
            2.0
        };
        let taker_fee = if input.taker_fee_bps.is_finite() && input.taker_fee_bps >= 0.0 {
            input.taker_fee_bps.clamp(0.0, 500.0)
        } else {
            10.0
        };
        let funding_bps = if input.funding_bps_per_8h.is_finite() {
            input.funding_bps_per_8h.clamp(-200.0, 200.0)
        } else {
            0.0
        };
        let trail_atr = if input.trail_atr.is_finite() && input.trail_atr > 0.0 {
            input.trail_atr
        } else {
            0.0
        };
        let pred_p = if input.predicted_p_tp.is_finite() {
            input.predicted_p_tp.clamp(0.01, 0.99)
        } else {
            0.5
        };
        let regime = if input.regime.trim().is_empty() {
            "UNKNOWN".to_owned()
        } else {
            input.regime.trim().to_owned()
        };

        let pair_seq = self.alloc_seq();
        let pair_id = format!("shpair-{pair_seq:06}");
        let id_a = format!("sh-{pair_seq:06}-a");
        let id_b = format!("sh-{pair_seq:06}-b");

        let rec_a = ShadowTradeRecord {
            id: id_a.clone(),
            pair_id: pair_id.clone(),
            variant: ShadowVariant::PullbackLimitScaled,
            symbol: sym.clone(),
            asset_class: input.asset_class.clone(),
            timeframe: input.timeframe.clone(),
            source: input.source.clone(),
            regime: regime.clone(),
            setup_family: input.setup_family.clone(),
            direction: input.direction,
            created_at_ms: ts_ms,
            filled_at_ms: None,
            closed_at_ms: None,
            expires_at_ms: ts_ms.saturating_add(ttl_ms),
            horizon_ms,
            horizon_end_ms: ts_ms.saturating_add(horizon_ms),
            entry_px: limit_entry,
            sl_px: input.sl_px,
            active_sl_px: input.sl_px,
            tp1_px: eff_tp1,
            tp2_px: eff_tp2,
            trail_atr,
            trail_anchor: None,
            be_ratcheted: false,
            risk_dist: risk_a,
            predicted_p_tp: pred_p,
            maker_fee_bps: maker_fee,
            taker_fee_bps: taker_fee,
            funding_bps_per_8h: funding_bps,
            is_synthetic: false,
            status: ShadowTradeStatus::PendingLimit,
            remaining_frac: 1.0,
            realized_gross_r: 0.0,
            realized_net_r: 0.0,
            friction_r: 0.0,
            funding_accrued_r: 0.0,
            last_funding_ms: ts_ms,
            mfe_r: 0.0,
            mae_r: 0.0,
        };

        // Variant B opens immediately at market price paying taker entry fee
        let entry_fee_b_r = (taker_fee / 10_000.0) * (input.entry_market_px / risk_b);
        let rec_b = ShadowTradeRecord {
            id: id_b.clone(),
            pair_id,
            variant: ShadowVariant::MarketFixedBaseline,
            symbol: sym,
            asset_class: input.asset_class,
            timeframe: input.timeframe,
            source: input.source,
            regime,
            setup_family: input.setup_family,
            direction: input.direction,
            created_at_ms: ts_ms,
            filled_at_ms: Some(ts_ms),
            closed_at_ms: None,
            expires_at_ms: ts_ms,
            horizon_ms,
            horizon_end_ms: ts_ms.saturating_add(horizon_ms),
            entry_px: input.entry_market_px,
            sl_px: input.sl_px,
            active_sl_px: input.sl_px,
            tp1_px: eff_tp1,
            tp2_px: eff_tp2,
            trail_atr: 0.0,
            trail_anchor: None,
            be_ratcheted: false,
            risk_dist: risk_b,
            predicted_p_tp: pred_p,
            maker_fee_bps: maker_fee,
            taker_fee_bps: taker_fee,
            funding_bps_per_8h: funding_bps,
            is_synthetic: false,
            status: ShadowTradeStatus::Open,
            remaining_frac: 1.0,
            realized_gross_r: 0.0,
            realized_net_r: 0.0,
            friction_r: entry_fee_b_r,
            funding_accrued_r: 0.0,
            last_funding_ms: ts_ms,
            mfe_r: 0.0,
            mae_r: 0.0,
        };

        self.records.push(rec_a);
        self.records.push(rec_b);
        self.enforce_ring_cap();
        Some((id_a, id_b))
    }

    /// Evaluates live intrabar/coalesced tick range `(low, high, close, ts_ms)` against all
    /// active non-synthetic shadow trades for `symbol`.
    ///
    /// Returns the number of state transitions (limit fills, TP1 partials, closes, expirations)
    /// so the engine can mark durable storage dirty only when meaningful progress occurs.
    pub fn on_price_range(
        &mut self,
        symbol: &str,
        low: f64,
        high: f64,
        close: f64,
        ts_ms: i64,
    ) -> usize {
        if !low.is_finite()
            || !high.is_finite()
            || !close.is_finite()
            || low <= 0.0
            || high <= 0.0
            || close <= 0.0
        {
            return 0;
        }
        let norm_sym = Self::normalize_symbol(symbol);
        if norm_sym.is_empty() {
            return 0;
        }
        let lo = low.min(high).min(close);
        let hi = high.max(low).max(close);
        let mut transitions = 0_usize;

        for rec in &mut self.records {
            if rec.is_synthetic || rec.status.is_closed() || !Self::symbols_match(&rec.symbol, &norm_sym) {
                continue;
            }
            if rec.risk_dist <= 1e-12 || !rec.risk_dist.is_finite() {
                continue;
            }
            let is_long = rec.direction > 0;
            let dir_sign = if is_long { 1.0_f64 } else { -1.0_f64 };

            // 1. Handle PendingLimit entry (Variant A)
            if rec.status == ShadowTradeStatus::PendingLimit {
                if ts_ms >= rec.expires_at_ms && rec.expires_at_ms > 0 {
                    rec.status = ShadowTradeStatus::Closed(ShadowCloseReason::ExpiredUnfilled);
                    rec.closed_at_ms = Some(ts_ms);
                    rec.remaining_frac = 0.0;
                    transitions = transitions.saturating_add(1);
                    continue;
                }
                let limit_filled = if is_long {
                    lo <= rec.entry_px
                } else {
                    hi >= rec.entry_px
                };
                if !limit_filled {
                    continue;
                }
                rec.status = ShadowTradeStatus::Open;
                rec.filled_at_ms = Some(ts_ms);
                rec.last_funding_ms = ts_ms;
                rec.horizon_end_ms = ts_ms.saturating_add(rec.horizon_ms);
                let entry_fee_r = (rec.maker_fee_bps / 10_000.0) * (rec.entry_px / rec.risk_dist);
                rec.friction_r += entry_fee_r;
                transitions = transitions.saturating_add(1);

                // Conservative same-bar adverse check: if SL was also pierced on the fill tick/bar
                let sl_breached_on_fill = if is_long {
                    lo <= rec.active_sl_px
                } else {
                    hi >= rec.active_sl_px
                };
                let adv = if is_long {
                    ((rec.entry_px - lo) / rec.risk_dist).max(0.0)
                } else {
                    ((hi - rec.entry_px) / rec.risk_dist).max(0.0)
                };
                rec.mae_r = rec.mae_r.max(adv);
                if sl_breached_on_fill {
                    let sl_fill = if is_long {
                        rec.active_sl_px.min(hi)
                    } else {
                        rec.active_sl_px.max(lo)
                    };
                    let leg_r = dir_sign * ((sl_fill - rec.entry_px) / rec.risk_dist) * rec.remaining_frac;
                    let exit_fee_r =
                        (rec.taker_fee_bps / 10_000.0) * (sl_fill / rec.risk_dist) * rec.remaining_frac;
                    rec.realized_gross_r += leg_r;
                    rec.friction_r += exit_fee_r;
                    rec.realized_net_r = rec.realized_gross_r - rec.friction_r;
                    rec.remaining_frac = 0.0;
                    rec.status = ShadowTradeStatus::Closed(ShadowCloseReason::SlHit);
                    rec.closed_at_ms = Some(ts_ms);
                }
                continue;
            }

            // 2. Accrue 8h perpetual funding carry on open exposure
            let dt_ms = ts_ms.saturating_sub(rec.last_funding_ms);
            if dt_ms > 0 && rec.funding_bps_per_8h.abs() > 1e-12 {
                let periods_8h = (dt_ms as f64) / (8.0 * 3_600_000.0);
                // Positive funding rate costs longs (+dir_sign) and pays shorts (-dir_sign)
                let funding_r = dir_sign
                    * (rec.funding_bps_per_8h / 10_000.0)
                    * periods_8h
                    * (close / rec.risk_dist)
                    * rec.remaining_frac;
                rec.funding_accrued_r += funding_r;
                rec.friction_r += funding_r;
                rec.last_funding_ms = ts_ms;
            } else if ts_ms > rec.last_funding_ms {
                rec.last_funding_ms = ts_ms;
            }

            // 3. Update live MFE / MAE excursions in R
            let (fav_r, adv_r) = if is_long {
                (
                    ((hi - rec.entry_px) / rec.risk_dist).max(0.0),
                    ((rec.entry_px - lo) / rec.risk_dist).max(0.0),
                )
            } else {
                (
                    ((rec.entry_px - lo) / rec.risk_dist).max(0.0),
                    ((hi - rec.entry_px) / rec.risk_dist).max(0.0),
                )
            };
            rec.mfe_r = rec.mfe_r.max(fav_r);
            rec.mae_r = rec.mae_r.max(adv_r);

            // 4. Conservative SL-FIRST check
            let sl_hit = if is_long {
                lo <= rec.active_sl_px
            } else {
                hi >= rec.active_sl_px
            };
            if sl_hit {
                let sl_fill = if is_long {
                    if hi < rec.active_sl_px {
                        close
                    } else {
                        rec.active_sl_px
                    }
                } else if lo > rec.active_sl_px {
                    close
                } else {
                    rec.active_sl_px
                };
                let leg_r = dir_sign * ((sl_fill - rec.entry_px) / rec.risk_dist) * rec.remaining_frac;
                let exit_fee_r =
                    (rec.taker_fee_bps / 10_000.0) * (sl_fill / rec.risk_dist) * rec.remaining_frac;
                rec.realized_gross_r += leg_r;
                rec.friction_r += exit_fee_r;
                rec.realized_net_r = rec.realized_gross_r - rec.friction_r;
                rec.remaining_frac = 0.0;
                let reason = if rec.status == ShadowTradeStatus::Tp1Partial {
                    let trailed_beyond_entry = if is_long {
                        rec.active_sl_px > rec.entry_px * (1.0 + (rec.maker_fee_bps + rec.taker_fee_bps) / 10_000.0 + 1e-6)
                    } else {
                        rec.active_sl_px < rec.entry_px * (1.0 - (rec.maker_fee_bps + rec.taker_fee_bps) / 10_000.0 - 1e-6)
                    };
                    if trailed_beyond_entry {
                        ShadowCloseReason::Tp1ThenTrail
                    } else {
                        ShadowCloseReason::Tp1ThenBe
                    }
                } else {
                    ShadowCloseReason::SlHit
                };
                rec.status = ShadowTradeStatus::Closed(reason);
                rec.closed_at_ms = Some(ts_ms);
                transitions = transitions.saturating_add(1);
                continue;
            }

            // 5. Variant-specific TP / Scaled-Exit management
            match rec.variant {
                ShadowVariant::PullbackLimitScaled => {
                    // TP1 partial close (50%) + staged BE (-0.25R)
                    if rec.status == ShadowTradeStatus::Open {
                        let tp1_hit = if is_long {
                            hi >= rec.tp1_px
                        } else {
                            lo <= rec.tp1_px
                        };
                        if tp1_hit {
                            let partial_frac = 0.50_f64;
                            let leg_r = dir_sign
                                * ((rec.tp1_px - rec.entry_px) / rec.risk_dist)
                                * partial_frac;
                            let exit_fee_r = (rec.maker_fee_bps / 10_000.0)
                                * (rec.tp1_px / rec.risk_dist)
                                * partial_frac;
                            rec.realized_gross_r += leg_r;
                            rec.friction_r += exit_fee_r;
                            rec.remaining_frac = (rec.remaining_frac - partial_frac).max(0.0);
                            // Staged BE to -0.25R so normal retests don't prematurely clip runner
                            if is_long {
                                let staged = rec.entry_px - 0.25 * rec.risk_dist;
                                rec.active_sl_px = rec.active_sl_px.max(staged);
                                rec.trail_anchor = Some(hi);
                            } else {
                                let staged = rec.entry_px + 0.25 * rec.risk_dist;
                                rec.active_sl_px = rec.active_sl_px.min(staged);
                                rec.trail_anchor = Some(lo);
                            }
                            rec.status = ShadowTradeStatus::Tp1Partial;
                            transitions = transitions.saturating_add(1);
                        }
                    }

                    if rec.status == ShadowTradeStatus::Tp1Partial {
                        // +1.5R ratchet -> BE + round-trip fees
                        let rt_fee_frac = (rec.maker_fee_bps + rec.taker_fee_bps) / 10_000.0;
                        let hit_1_5r = if is_long {
                            hi >= rec.entry_px + 1.5 * rec.risk_dist
                        } else {
                            lo <= rec.entry_px - 1.5 * rec.risk_dist
                        };
                        if hit_1_5r {
                            rec.be_ratcheted = true;
                            if is_long {
                                let be_px = rec.entry_px * (1.0 + rt_fee_frac);
                                rec.active_sl_px = rec.active_sl_px.max(be_px);
                            } else {
                                let be_px = rec.entry_px * (1.0 - rt_fee_frac);
                                rec.active_sl_px = rec.active_sl_px.min(be_px);
                            }
                        }

                        // Chandelier ATR runner trail
                        if rec.trail_atr > 0.0 {
                            if is_long {
                                let anchor = rec.trail_anchor.map_or(hi, |a| a.max(hi));
                                rec.trail_anchor = Some(anchor);
                                let tr = (anchor - rec.trail_atr).max(1e-8);
                                rec.active_sl_px = rec.active_sl_px.max(tr);
                            } else {
                                let anchor = rec.trail_anchor.map_or(lo, |a| a.min(lo));
                                rec.trail_anchor = Some(anchor);
                                let tr = anchor + rec.trail_atr;
                                rec.active_sl_px = rec.active_sl_px.min(tr);
                            }
                        }

                        // Final TP2 hit on remaining runner (exact TP fill, maker fee)
                        let tp2_hit = if is_long {
                            hi >= rec.tp2_px
                        } else {
                            lo <= rec.tp2_px
                        };
                        if tp2_hit {
                            let leg_r = dir_sign
                                * ((rec.tp2_px - rec.entry_px) / rec.risk_dist)
                                * rec.remaining_frac;
                            let exit_fee_r = (rec.maker_fee_bps / 10_000.0)
                                * (rec.tp2_px / rec.risk_dist)
                                * rec.remaining_frac;
                            rec.realized_gross_r += leg_r;
                            rec.friction_r += exit_fee_r;
                            rec.realized_net_r = rec.realized_gross_r - rec.friction_r;
                            rec.remaining_frac = 0.0;
                            rec.status = ShadowTradeStatus::Closed(ShadowCloseReason::TpHit);
                            rec.closed_at_ms = Some(ts_ms);
                            transitions = transitions.saturating_add(1);
                            continue;
                        }
                    }
                }
                ShadowVariant::MarketFixedBaseline => {
                    let fixed_tp = if rec.tp2_px.is_finite() && rec.tp2_px > 0.0 {
                        rec.tp2_px
                    } else {
                        rec.tp1_px
                    };
                    let tp_hit = if is_long {
                        hi >= fixed_tp
                    } else {
                        lo <= fixed_tp
                    };
                    if tp_hit {
                        let leg_r = dir_sign
                            * ((fixed_tp - rec.entry_px) / rec.risk_dist)
                            * rec.remaining_frac;
                        let exit_fee_r = (rec.taker_fee_bps / 10_000.0)
                            * (fixed_tp / rec.risk_dist)
                            * rec.remaining_frac;
                        rec.realized_gross_r += leg_r;
                        rec.friction_r += exit_fee_r;
                        rec.realized_net_r = rec.realized_gross_r - rec.friction_r;
                        rec.remaining_frac = 0.0;
                        rec.status = ShadowTradeStatus::Closed(ShadowCloseReason::TpHit);
                        rec.closed_at_ms = Some(ts_ms);
                        transitions = transitions.saturating_add(1);
                        continue;
                    }
                }
            }

            // 6. Vertical Time-Stop expiry
            if rec.horizon_end_ms > 0 && ts_ms >= rec.horizon_end_ms {
                let leg_r = dir_sign * ((close - rec.entry_px) / rec.risk_dist) * rec.remaining_frac;
                let exit_fee_r =
                    (rec.taker_fee_bps / 10_000.0) * (close / rec.risk_dist) * rec.remaining_frac;
                rec.realized_gross_r += leg_r;
                rec.friction_r += exit_fee_r;
                rec.realized_net_r = rec.realized_gross_r - rec.friction_r;
                rec.remaining_frac = 0.0;
                let reason = if rec.status == ShadowTradeStatus::Tp1Partial {
                    ShadowCloseReason::Tp1ThenTimeStop
                } else {
                    ShadowCloseReason::TimeStop
                };
                rec.status = ShadowTradeStatus::Closed(reason);
                rec.closed_at_ms = Some(ts_ms);
                transitions = transitions.saturating_add(1);
            }
        }

        transitions
    }

    /// Computes live [`ShadowScorecard`] across aggregate, paired A/B variants, and per-regime slices.
    pub fn scorecard(&self) -> ShadowScorecard {
        let live_records: Vec<&ShadowTradeRecord> =
            self.records.iter().filter(|r| !r.is_synthetic).collect();
        let variant_a: Vec<&ShadowTradeRecord> = live_records
            .iter()
            .copied()
            .filter(|r| r.variant == ShadowVariant::PullbackLimitScaled)
            .collect();
        let variant_b: Vec<&ShadowTradeRecord> = live_records
            .iter()
            .copied()
            .filter(|r| r.variant == ShadowVariant::MarketFixedBaseline)
            .collect();

        let aggregate = compute_variant_metrics(&live_records);
        let pullback_limit_scaled = compute_variant_metrics(&variant_a);
        let market_fixed_baseline = compute_variant_metrics(&variant_b);

        let mut regime_groups: BTreeMap<String, Vec<&ShadowTradeRecord>> = BTreeMap::new();
        for rec in &live_records {
            let key = if rec.regime.trim().is_empty() {
                "UNKNOWN".to_owned()
            } else {
                rec.regime.clone()
            };
            regime_groups.entry(key).or_default().push(*rec);
        }
        let by_regime: BTreeMap<String, ShadowVariantMetrics> = regime_groups
            .into_iter()
            .map(|(k, recs)| (k, compute_variant_metrics(&recs)))
            .collect();

        let ev_delta_r =
            pullback_limit_scaled.net_expectancy_r - market_fixed_baseline.net_expectancy_r;
        let friction_saved_r =
            market_fixed_baseline.avg_friction_r - pullback_limit_scaled.avg_friction_r;

        ShadowScorecard {
            total_records: live_records.len(),
            aggregate,
            pullback_limit_scaled,
            market_fixed_baseline,
            ev_delta_r,
            friction_saved_r,
            by_regime,
        }
    }
}

fn compute_variant_metrics(records: &[&ShadowTradeRecord]) -> ShadowVariantMetrics {
    let n_signals = records.len();
    if n_signals == 0 {
        return ShadowVariantMetrics::default();
    }

    let mut n_filled = 0_usize;
    let mut n_open = 0_usize;
    let mut n_pending = 0_usize;
    let mut n_expired = 0_usize;
    let mut closed_filled: Vec<&ShadowTradeRecord> = Vec::new();

    for &rec in records {
        match rec.status {
            ShadowTradeStatus::PendingLimit => {
                n_pending = n_pending.saturating_add(1);
            }
            ShadowTradeStatus::Open | ShadowTradeStatus::Tp1Partial => {
                n_filled = n_filled.saturating_add(1);
                n_open = n_open.saturating_add(1);
            }
            ShadowTradeStatus::Closed(ShadowCloseReason::ExpiredUnfilled) => {
                n_expired = n_expired.saturating_add(1);
            }
            ShadowTradeStatus::Closed(_) => {
                n_filled = n_filled.saturating_add(1);
                closed_filled.push(rec);
            }
        }
    }

    let fill_rate_pct = (n_filled as f64 / n_signals as f64) * 100.0;
    let n_closed = closed_filled.len();
    if n_closed == 0 {
        return ShadowVariantMetrics {
            n_signals,
            n_filled,
            n_closed: 0,
            n_open,
            n_pending,
            n_expired,
            fill_rate_pct,
            ..ShadowVariantMetrics::default()
        };
    }

    closed_filled.sort_by_key(|r| r.closed_at_ms.unwrap_or(r.created_at_ms));

    let mut wins = 0_usize;
    let mut losses = 0_usize;
    let mut sum_win_r = 0.0_f64;
    let mut sum_loss_abs_r = 0.0_f64;
    let mut sum_net_r = 0.0_f64;
    let mut sum_friction_r = 0.0_f64;
    let mut sum_brier = 0.0_f64;
    let mut mfe_capture_sum = 0.0_f64;
    let mut mfe_capture_n = 0_usize;
    let mut winner_maes: Vec<f64> = Vec::new();

    let mut cum_r = 0.0_f64;
    let mut peak_r = 0.0_f64;
    let mut max_dd_r = 0.0_f64;

    for &rec in &closed_filled {
        let net_r = if rec.realized_net_r.is_finite() {
            rec.realized_net_r
        } else {
            0.0
        };
        sum_net_r += net_r;
        sum_friction_r += if rec.friction_r.is_finite() {
            rec.friction_r
        } else {
            0.0
        };

        cum_r += net_r;
        peak_r = peak_r.max(cum_r);
        max_dd_r = max_dd_r.max(peak_r - cum_r);

        let outcome_y = if net_r > 0.0 {
            wins = wins.saturating_add(1);
            sum_win_r += net_r;
            winner_maes.push(rec.mae_r.max(0.0));
            1.0
        } else {
            losses = losses.saturating_add(1);
            sum_loss_abs_r += net_r.abs();
            0.0
        };

        let pred_p = rec.predicted_p_tp.clamp(0.0, 1.0);
        let diff = pred_p - outcome_y;
        sum_brier += diff * diff;

        if rec.mfe_r > 0.05 {
            mfe_capture_sum += (net_r / rec.mfe_r).clamp(-1.0, 1.0) * 100.0;
            mfe_capture_n = mfe_capture_n.saturating_add(1);
        }
    }

    let win_rate_pct = (wins as f64 / n_closed as f64) * 100.0;
    let (wilson_lb_pct, wilson_ub_pct) = wilson_ci_95_pct(wins, n_closed);
    let net_expectancy_r = sum_net_r / n_closed as f64;
    let avg_win_r = if wins > 0 {
        sum_win_r / wins as f64
    } else {
        0.0
    };
    let avg_loss_r = if losses > 0 {
        sum_loss_abs_r / losses as f64
    } else {
        0.0
    };
    let profit_factor = if sum_loss_abs_r > 1e-12 {
        Some(sum_win_r / sum_loss_abs_r)
    } else if sum_win_r > 1e-12 {
        Some(99.99)
    } else {
        None
    };
    let mfe_capture_pct = if mfe_capture_n > 0 {
        mfe_capture_sum / mfe_capture_n as f64
    } else {
        0.0
    };
    let winner_mae_p90_r = percentile_sorted(&mut winner_maes, 0.90);
    let avg_friction_r = sum_friction_r / n_closed as f64;
    let brier_score = Some(sum_brier / n_closed as f64);

    ShadowVariantMetrics {
        n_signals,
        n_filled,
        n_closed,
        n_open,
        n_pending,
        n_expired,
        fill_rate_pct,
        win_rate_pct,
        wilson_lb_pct,
        wilson_ub_pct,
        net_expectancy_r,
        profit_factor,
        avg_win_r,
        avg_loss_r,
        max_drawdown_r: max_dd_r,
        mfe_capture_pct,
        winner_mae_p90_r,
        avg_friction_r,
        brier_score,
    }
}

fn percentile_sorted(values: &mut [f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let idx_f = p.clamp(0.0, 1.0) * (values.len().saturating_sub(1) as f64);
    let lo_idx = (idx_f.floor() as usize).min(values.len().saturating_sub(1));
    let hi_idx = (idx_f.ceil() as usize).min(values.len().saturating_sub(1));
    let frac = idx_f - (lo_idx as f64);
    let lo_v = values.get(lo_idx).copied().unwrap_or(0.0);
    let hi_v = values.get(hi_idx).copied().unwrap_or(lo_v);
    lo_v + (hi_v - lo_v) * frac
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn sample_long_signal(is_synthetic: bool) -> ShadowSignalInput {
        ShadowSignalInput {
            symbol: "BINANCE:BTCUSDT".to_owned(),
            asset_class: "crypto".to_owned(),
            timeframe: "15m".to_owned(),
            source: "swarm".to_owned(),
            regime: "TREND_UP".to_owned(),
            setup_family: "PULLBACK_OB".to_owned(),
            direction: 1,
            entry_limit_px: 99_500.0,
            entry_market_px: 100_000.0,
            sl_px: 98_500.0,
            tp1_px: 100_600.0, // +1.1R on limit entry (risk=1000)
            tp2_px: 102_000.0, // +2.5R on limit entry, +1.33R on market entry (risk=1500)
            trail_atr: 500.0,
            horizon_ms: 14_400_000,
            ttl_ms: 3_600_000,
            predicted_p_tp: 0.55,
            maker_fee_bps: 2.0,
            taker_fee_bps: 10.0,
            funding_bps_per_8h: 1.0,
            is_synthetic,
        }
    }

    #[test]
    fn ignores_synthetic_signals_and_tracks_paired_ab_pullback_vs_market() {
        let mut ledger = ShadowLedger::new();
        assert!(ledger.record_signal(sample_long_signal(true), 1_000).is_none());
        assert!(ledger.records.is_empty());

        let (id_a, id_b) = ledger.record_signal(sample_long_signal(false), 1_000).unwrap();
        assert_eq!(ledger.records.len(), 2);
        assert!(ledger.has_active_for("BINANCE:BTCUSDT"));

        // Pullback dips to 99_400 -> fills Variant A limit @ 99_500, Variant B sees MAE
        let t1 = ledger.on_price_range("BINANCE:BTCUSDT", 99_400.0, 100_100.0, 99_800.0, 61_000);
        assert_eq!(t1, 1);

        // Rally hits TP1 (100_600) and +1.5R (101_000) -> Variant A takes 50% partial & ratchets SL to BE+fees
        let t2 = ledger.on_price_range("BINANCE:BTCUSDT", 99_900.0, 101_100.0, 100_900.0, 121_000);
        assert_eq!(t2, 1);
        let rec_a = ledger.records.iter().find(|r| r.id == id_a).unwrap();
        assert_eq!(rec_a.status, ShadowTradeStatus::Tp1Partial);
        assert!(rec_a.be_ratcheted);
        assert!(rec_a.active_sl_px > rec_a.entry_px);

        // Final push hits TP2 (102_000) -> closes BOTH Variant A and Variant B
        let t3 = ledger.on_price_range("BINANCE:BTCUSDT", 100_800.0, 102_200.0, 102_100.0, 181_000);
        assert_eq!(t3, 2);
        assert!(!ledger.has_active_for("BINANCE:BTCUSDT"));

        let rec_a = ledger.records.iter().find(|r| r.id == id_a).unwrap();
        let rec_b = ledger.records.iter().find(|r| r.id == id_b).unwrap();
        assert_eq!(rec_a.status, ShadowTradeStatus::Closed(ShadowCloseReason::TpHit));
        assert_eq!(rec_b.status, ShadowTradeStatus::Closed(ShadowCloseReason::TpHit));
        assert!(rec_a.realized_net_r > rec_b.realized_net_r);
        assert!(rec_a.friction_r < rec_b.friction_r);

        let sc = ledger.scorecard();
        assert_eq!(sc.total_records, 2);
        assert_eq!(sc.pullback_limit_scaled.n_closed, 1);
        assert_eq!(sc.market_fixed_baseline.n_closed, 1);
        assert!((sc.pullback_limit_scaled.win_rate_pct - 100.0).abs() < 1e-6);
        assert!(sc.ev_delta_r > 0.0);
        assert!(sc.friction_saved_r > 0.0);
        assert!(sc.aggregate.brier_score.is_some());
        assert!(sc.by_regime.contains_key("TREND_UP"));
    }

    #[test]
    fn conservative_sl_first_and_limit_ttl_expiry() {
        let mut ledger = ShadowLedger::new();
        let (id_a, id_b) = ledger.record_signal(sample_long_signal(false), 1_000).unwrap();

        // Price never pulls back to 99_500 and expires TTL after 1h, while Variant B hits SL & TP on same wild candle -> SL FIRST!
        let transitions = ledger.on_price_range(
            "BINANCE:BTCUSDT",
            98_000.0,
            103_000.0,
            102_500.0,
            4_000_000,
        );
        assert_eq!(transitions, 2);

        let rec_a = ledger.records.iter().find(|r| r.id == id_a).unwrap();
        let rec_b = ledger.records.iter().find(|r| r.id == id_b).unwrap();
        assert_eq!(
            rec_a.status,
            ShadowTradeStatus::Closed(ShadowCloseReason::ExpiredUnfilled)
        );
        assert_eq!(rec_b.status, ShadowTradeStatus::Closed(ShadowCloseReason::SlHit));
        assert!(rec_b.realized_net_r < -1.0);
    }

    #[test]
    fn ring_buffer_caps_at_2000_records() {
        let mut ledger = ShadowLedger::new();
        for i in 0..1_050_i64 {
            let _ = ledger.record_signal(sample_long_signal(false), i * 1_000);
        }
        assert_eq!(ledger.records.len(), MAX_SHADOW_RECORDS);
    }
}
