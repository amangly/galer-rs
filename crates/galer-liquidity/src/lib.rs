use galer_types::{GalerError, GalerResult, InstrumentId, Side, VenueId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// Default realistic Tier-0 `(maker_fee_bps, taker_fee_bps)` schedule per venue.
pub fn default_venue_maker_taker_fees(venue: &str) -> (f64, f64) {
    match venue.trim().to_ascii_lowercase().as_str() {
        "binance-perp" | "binance_perp" | "binancef" | "binance_futures" => (2.0, 5.0),
        "binance" => (2.0, 10.0),
        "bybit" => (2.0, 10.0),
        "okx" => (2.0, 8.0),
        "kraken" => (16.0, 26.0),
        "coinbase" => (40.0, 60.0),
        "yahoo" => (0.0, 0.0),
        "nasdaq" | "nyse" | "amex" | "arca" | "fx" | "oanda" | "lmax" => (0.0, 1.0),
        _ => (2.0, 5.0),
    }
}

/// Single price level on a venue's L2 orderbook.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PriceLevel {
    pub price: f64,
    pub quantity: f64,
}

impl PriceLevel {
    pub fn new(price: f64, quantity: f64) -> GalerResult<Self> {
        if !price.is_finite() || !quantity.is_finite() || price <= 0.0 || quantity < 0.0 {
            return Err(GalerError::InvalidInput(
                "price must be > 0 and quantity >= 0".to_owned(),
            ));
        }
        Ok(Self { price, quantity })
    }
}

/// Infers the canonical quote currency from an [`InstrumentId`] while keeping fiat `USD`,
/// `USDT`, and `USDC` strictly distinct so cross-currency books are never merged.
pub fn infer_quote_currency(instrument: &InstrumentId) -> Option<String> {
    let raw_sym = instrument.symbol_part().trim().to_ascii_uppercase();
    if raw_sym.is_empty() {
        return None;
    }
    let cleaned = raw_sym.replace(['-', '/', '_'], "");
    let cleaned = cleaned.strip_suffix("PERP").unwrap_or(&cleaned);
    for suffix in ["USDT", "USDC", "BUSD", "USD", "EUR", "GBP", "JPY", "BTC", "ETH"] {
        if let Some(base) = cleaned.strip_suffix(suffix)
            && !base.is_empty()
        {
            return Some(suffix.to_owned());
        }
    }
    None
}

/// Venue-level L2 orderbook snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VenueBook {
    pub venue: VenueId,
    pub instrument: InstrumentId,
    pub bids: Vec<PriceLevel>,
    pub asks: Vec<PriceLevel>,
    pub fee_bps: f64,
    /// Post-only / resting limit maker fee in basis points.
    #[serde(default)]
    pub maker_fee_bps: f64,
    /// Crossing / aggressive market taker fee in basis points.
    #[serde(default)]
    pub taker_fee_bps: f64,
    pub latency_ms: u32,
    pub timestamp_ms: i64,
    /// Canonical quote currency of this book's prices (e.g. `"USDT"`, `"USD"`, `"USDC"`).
    #[serde(default)]
    pub quote_currency: Option<String>,
}

impl VenueBook {
    pub fn new(
        venue: VenueId,
        instrument: InstrumentId,
        mut bids: Vec<PriceLevel>,
        mut asks: Vec<PriceLevel>,
        fee_bps: f64,
        latency_ms: u32,
        timestamp_ms: i64,
    ) -> GalerResult<Self> {
        if !fee_bps.is_finite() || fee_bps < 0.0 || fee_bps > 500.0 {
            return Err(GalerError::InvalidInput(
                "fee_bps must be in 0..=500".to_owned(),
            ));
        }
        bids.retain(|l| l.quantity > 0.0 && l.price > 0.0);
        asks.retain(|l| l.quantity > 0.0 && l.price > 0.0);
        bids.sort_by(|a, b| b.price.total_cmp(&a.price));
        asks.sort_by(|a, b| a.price.total_cmp(&b.price));
        let quote_currency = infer_quote_currency(&instrument);
        let maker_fee_bps = (fee_bps * 0.4).clamp(0.0, fee_bps);
        Ok(Self {
            venue,
            instrument,
            bids,
            asks,
            fee_bps,
            maker_fee_bps,
            taker_fee_bps: fee_bps,
            latency_ms,
            timestamp_ms,
            quote_currency,
        })
    }

    /// Sets explicit maker and taker fees in basis points (also syncing legacy `fee_bps` to
    /// `taker_fee_bps` so taker-routing cost displays stay honest).
    pub fn with_maker_taker_fees(mut self, maker_fee_bps: f64, taker_fee_bps: f64) -> Self {
        let maker = if maker_fee_bps.is_finite() {
            maker_fee_bps.clamp(0.0, 500.0)
        } else {
            self.maker_fee_bps
        };
        let taker = if taker_fee_bps.is_finite() {
            taker_fee_bps.clamp(0.0, 500.0)
        } else {
            self.taker_fee_bps
        };
        self.maker_fee_bps = maker;
        self.taker_fee_bps = taker;
        self.fee_bps = taker;
        self
    }

    /// Effective maker fee in bps (falls back to `fee_bps` for legacy deserialized snapshots).
    pub fn effective_maker_fee_bps(&self) -> f64 {
        if self.maker_fee_bps > 0.0 || self.taker_fee_bps > 0.0 {
            self.maker_fee_bps
        } else {
            self.fee_bps
        }
    }

    /// Effective taker fee in bps (falls back to `fee_bps` for legacy deserialized snapshots).
    pub fn effective_taker_fee_bps(&self) -> f64 {
        if self.taker_fee_bps > 0.0 || self.maker_fee_bps > 0.0 {
            self.taker_fee_bps
        } else {
            self.fee_bps
        }
    }

    /// Tags this venue book with an explicit canonical quote currency (e.g. `"USD"` vs `"USDT"`).
    pub fn with_quote_currency(mut self, quote: impl Into<String>) -> Self {
        let trimmed = quote.into().trim().to_ascii_uppercase();
        self.quote_currency = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        self
    }

    pub fn best_bid(&self) -> Option<PriceLevel> {
        self.bids.first().copied()
    }

    pub fn best_ask(&self) -> Option<PriceLevel> {
        self.asks.first().copied()
    }

    /// Signed top-of-book spread (`best_ask - best_bid`); negative indicates an internally crossed book.
    pub fn spread(&self) -> Option<f64> {
        Some(self.best_ask()?.price - self.best_bid()?.price)
    }

    /// Returns `true` when this single venue book has `best_bid > best_ask`.
    pub fn is_crossed(&self) -> bool {
        matches!(
            (self.best_bid(), self.best_ask()),
            (Some(b), Some(a)) if b.price > a.price
        )
    }
}

/// Consolidated National Best Bid & Offer across all connected liquidity venues.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Nbbo {
    pub instrument: InstrumentId,
    pub best_bid: f64,
    pub best_bid_qty: f64,
    pub best_bid_venue: VenueId,
    pub best_ask: f64,
    pub best_ask_qty: f64,
    pub best_ask_venue: VenueId,
    pub mid_price: f64,
    pub spread_bps: f64,
    #[serde(default)]
    pub is_crossed: bool,
    pub venue_count: usize,
}

impl Nbbo {
    /// Signed spread (`best_ask - best_bid`); negative when [`Self::is_crossed`] is `true`.
    pub fn spread(&self) -> f64 {
        self.best_ask - self.best_bid
    }

    /// Returns `true` when best bid equals best ask (zero spread).
    pub fn is_locked(&self) -> bool {
        (self.best_ask - self.best_bid).abs() <= 1e-12
    }

    /// Stoikov top-of-book microprice: `(q_b * p_a + q_a * p_b) / (q_b + q_a)`.
    /// Falls back to `mid_price` when queue sizes are zero or non-finite.
    pub fn microprice(&self) -> f64 {
        let qb = if self.best_bid_qty.is_finite() && self.best_bid_qty > 0.0 {
            self.best_bid_qty
        } else {
            0.0
        };
        let qa = if self.best_ask_qty.is_finite() && self.best_ask_qty > 0.0 {
            self.best_ask_qty
        } else {
            0.0
        };
        let denom = qb + qa;
        if denom > 1e-12 {
            (qb * self.best_ask + qa * self.best_bid) / denom
        } else {
            self.mid_price
        }
    }

    /// Normalized microprice skew in `[-1.0, +1.0]` relative to half-spread (`>0` = buy pressure).
    pub fn microprice_skew(&self) -> f64 {
        let half_spread = (self.best_ask - self.best_bid) * 0.5;
        if !half_spread.is_finite() || half_spread <= 1e-12 {
            return 0.0;
        }
        ((self.microprice() - self.mid_price) / half_spread).clamp(-1.0, 1.0)
    }
}

/// Tagged level preserving venue provenance inside an aggregated multi-venue book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VenuePriceLevel {
    pub venue: VenueId,
    pub price: f64,
    pub quantity: f64,
    pub fee_bps: f64,
    #[serde(default)]
    pub maker_fee_bps: f64,
    #[serde(default)]
    pub taker_fee_bps: f64,
    pub latency_ms: u32,
}

/// Consolidated depth view across multiple liquidity venues.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsolidatedDepth {
    pub instrument: InstrumentId,
    pub bids: Vec<VenuePriceLevel>,
    pub asks: Vec<VenuePriceLevel>,
    pub total_bid_notional: f64,
    pub total_ask_notional: f64,
    pub imbalance: f64,
}

/// Real executed taker-buy vs taker-sell volume at one DOM price bucket.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PriceLevelDelta {
    pub bought_qty: f64,
    pub sold_qty: f64,
}

impl PriceLevelDelta {
    /// Accumulates a live trade tick (`is_buyer_maker == true` => seller lifted bid => `sold_qty`).
    pub fn record_trade(&mut self, quantity: f64, is_buyer_maker: bool) {
        if !quantity.is_finite() || quantity <= 0.0 {
            return;
        }
        if is_buyer_maker {
            self.sold_qty += quantity;
        } else {
            self.bought_qty += quantity;
        }
    }

    /// Signed net orderflow delta (`bought_qty - sold_qty`).
    pub fn net_delta(&self) -> f64 {
        self.bought_qty - self.sold_qty
    }

    /// Total executed volume at this price bucket (`bought_qty + sold_qty`).
    pub fn total_volume(&self) -> f64 {
        self.bought_qty + self.sold_qty
    }
}

/// One-second taker volume bucket for rolling CVD time-window queries (`1m`, `5m`, `15m`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CvdTimeBucket {
    pub bucket_sec: i64,
    pub buy_vol: f64,
    pub sell_vol: f64,
}

/// Real per-instrument DOM trade volume delta tracker backed by live exchange trade prints,
/// plus a 1-second rolling time-window ring buffer covering `1m`, `5m`, and `15m` taker CVD.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DomDeltaTracker {
    /// Fine-grained map: `instrument -> (price_micro_key -> (price, PriceLevelDelta))`.
    levels: BTreeMap<String, BTreeMap<i64, (f64, PriceLevelDelta)>>,
    /// Rolling 1-second time buckets (`<= 960` seconds = 16m) for `1m` / `5m` / `15m` CVD.
    #[serde(default)]
    time_buckets: BTreeMap<String, VecDeque<CvdTimeBucket>>,
}

impl DomDeltaTracker {
    const MAX_LEVELS_PER_INSTRUMENT: usize = 2_048;
    const MAX_TIME_BUCKETS: usize = 960;

    fn micro_key(price: f64) -> i64 {
        (price * 10_000.0).round() as i64
    }

    /// Creates an empty DOM trade delta tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a real trade execution into the instrument's DOM delta ladder.
    pub fn record_trade(
        &mut self,
        instrument: &InstrumentId,
        price: f64,
        quantity: f64,
        is_buyer_maker: bool,
    ) {
        if !price.is_finite() || price <= 0.0 || !quantity.is_finite() || quantity <= 0.0 {
            return;
        }
        let map = self
            .levels
            .entry(instrument.as_str().to_owned())
            .or_default();
        let key = Self::micro_key(price);
        let entry = map
            .entry(key)
            .or_insert_with(|| (price, PriceLevelDelta::default()));
        entry.1.record_trade(quantity, is_buyer_maker);
        if map.len() > Self::MAX_LEVELS_PER_INSTRUMENT {
            // Trim farthest price level from current trade price to keep memory bounded
            let farthest_key = map
                .keys()
                .max_by_key(|k| k.saturating_sub(key).unsigned_abs())
                .copied();
            if let Some(fk) = farthest_key {
                map.remove(&fk);
            }
        }
    }

    /// Records a timestamped real trade execution into BOTH the DOM price ladder and the rolling
    /// `1m` / `5m` / `15m` CVD time-window ring buffer.
    pub fn record_trade_at(
        &mut self,
        instrument: &InstrumentId,
        price: f64,
        quantity: f64,
        is_buyer_maker: bool,
        timestamp_ms: i64,
    ) {
        if !price.is_finite() || price <= 0.0 || !quantity.is_finite() || quantity <= 0.0 {
            return;
        }
        self.record_trade(instrument, price, quantity, is_buyer_maker);
        if timestamp_ms <= 0 {
            return;
        }
        let sec = timestamp_ms.div_euclid(1_000);
        let ring = self
            .time_buckets
            .entry(instrument.as_str().to_owned())
            .or_default();
        let (add_buy, add_sell) = if is_buyer_maker {
            (0.0, quantity)
        } else {
            (quantity, 0.0)
        };
        if let Some(last) = ring.back_mut() {
            if sec == last.bucket_sec {
                last.buy_vol += add_buy;
                last.sell_vol += add_sell;
                return;
            }
            if sec < last.bucket_sec {
                let oldest_allowed = last.bucket_sec.saturating_sub(Self::MAX_TIME_BUCKETS as i64);
                if sec < oldest_allowed {
                    return;
                }
                for bucket in ring.iter_mut().rev() {
                    if bucket.bucket_sec == sec {
                        bucket.buy_vol += add_buy;
                        bucket.sell_vol += add_sell;
                        return;
                    }
                    if bucket.bucket_sec < sec {
                        break;
                    }
                }
                // Insert out-of-order second cleanly while maintaining ascending order
                let pos = ring
                    .iter()
                    .position(|b| b.bucket_sec > sec)
                    .unwrap_or(ring.len());
                ring.insert(
                    pos,
                    CvdTimeBucket {
                        bucket_sec: sec,
                        buy_vol: add_buy,
                        sell_vol: add_sell,
                    },
                );
                while ring.len() > Self::MAX_TIME_BUCKETS {
                    let _ = ring.pop_front();
                }
                return;
            }
        }
        ring.push_back(CvdTimeBucket {
            bucket_sec: sec,
            buy_vol: add_buy,
            sell_vol: add_sell,
        });
        let cutoff = sec.saturating_sub(Self::MAX_TIME_BUCKETS as i64);
        while ring.len() > Self::MAX_TIME_BUCKETS
            || ring.front().is_some_and(|b| b.bucket_sec < cutoff)
        {
            let _ = ring.pop_front();
        }
    }

    /// Computes normalized rolling taker CVD over the trailing `window_ms` relative to the
    /// instrument's freshest recorded trade print: `Some((norm_cvd in -1..=1, buy_vol, sell_vol))`.
    pub fn rolling_cvd_normalized(
        &self,
        instrument: &InstrumentId,
        window_ms: i64,
    ) -> Option<(f64, f64, f64)> {
        let ring = self.time_buckets.get(instrument.as_str())?;
        let latest_sec = ring.back()?.bucket_sec;
        let window_secs = window_ms.max(1_000).saturating_add(999) / 1_000;
        let cutoff_sec = latest_sec.saturating_sub(window_secs.saturating_sub(1));
        let mut buy_vol = 0.0_f64;
        let mut sell_vol = 0.0_f64;
        for bucket in ring.iter().rev() {
            if bucket.bucket_sec < cutoff_sec {
                break;
            }
            buy_vol += bucket.buy_vol;
            sell_vol += bucket.sell_vol;
        }
        let total = buy_vol + sell_vol;
        if !total.is_finite() || total <= 1e-12 {
            return None;
        }
        let norm_cvd = ((buy_vol - sell_vol) / total).clamp(-1.0, 1.0);
        Some((norm_cvd, buy_vol, sell_vol))
    }

    /// Convenience 1-minute (`60_000 ms`) rolling taker CVD `(norm_cvd, buy_vol, sell_vol)`.
    pub fn rolling_cvd_1m(&self, instrument: &InstrumentId) -> Option<(f64, f64, f64)> {
        self.rolling_cvd_normalized(instrument, 60_000)
    }

    /// Convenience 5-minute (`300_000 ms`) rolling taker CVD `(norm_cvd, buy_vol, sell_vol)`.
    pub fn rolling_cvd_5m(&self, instrument: &InstrumentId) -> Option<(f64, f64, f64)> {
        self.rolling_cvd_normalized(instrument, 300_000)
    }

    /// Convenience 15-minute (`900_000 ms`) rolling taker CVD `(norm_cvd, buy_vol, sell_vol)`.
    pub fn rolling_cvd_15m(&self, instrument: &InstrumentId) -> Option<(f64, f64, f64)> {
        self.rolling_cvd_normalized(instrument, 900_000)
    }

    /// Returns raw fine-grained `(price_micro_key -> PriceLevelDelta)` entries for `instrument`.
    pub fn deltas_for(&self, instrument: &InstrumentId) -> BTreeMap<i64, PriceLevelDelta> {
        let Some(map) = self.levels.get(instrument.as_str()) else {
            return BTreeMap::new();
        };
        map.iter().map(|(&k, &(_, d))| (k, d)).collect()
    }

    /// Aggregates accumulated live trade deltas into tick-grouped buckets matching `tick_group`
    /// (`bucket_idx = (price / eff_tick).round() as i64`).
    pub fn bucketed_deltas(
        &self,
        instrument: &InstrumentId,
        tick_group: f64,
    ) -> BTreeMap<i64, PriceLevelDelta> {
        let Some(map) = self.levels.get(instrument.as_str()) else {
            return BTreeMap::new();
        };
        let eff_tick = tick_group.max(0.0001);
        let mut out: BTreeMap<i64, PriceLevelDelta> = BTreeMap::new();
        for &(price, delta) in map.values() {
            let bucket_idx = (price / eff_tick).round() as i64;
            let acc = out.entry(bucket_idx).or_default();
            acc.bought_qty += delta.bought_qty;
            acc.sold_qty += delta.sold_qty;
        }
        out
    }

    /// Returns the summed real `PriceLevelDelta` within half a tick of `bucket_price`.
    pub fn delta_at_level(
        &self,
        instrument: &InstrumentId,
        bucket_price: f64,
        tick_group: f64,
    ) -> PriceLevelDelta {
        let Some(map) = self.levels.get(instrument.as_str()) else {
            return PriceLevelDelta::default();
        };
        if !bucket_price.is_finite() || bucket_price <= 0.0 {
            return PriceLevelDelta::default();
        }
        let eff_tick = tick_group.max(0.0001);
        let half = eff_tick * 0.5;
        let lo_key = Self::micro_key((bucket_price - half).max(0.0));
        let hi_key = Self::micro_key(bucket_price + half);
        let mut total = PriceLevelDelta::default();
        for (_, &(px, delta)) in map.range(lo_key..=hi_key) {
            if (px - bucket_price).abs() <= half + 1e-9 {
                total.bought_qty += delta.bought_qty;
                total.sold_qty += delta.sold_qty;
            }
        }
        total
    }

    /// Clears all accumulated DOM trade volume deltas and rolling CVD buckets for `instrument`.
    pub fn reset(&mut self, instrument: &InstrumentId) {
        self.levels.remove(instrument.as_str());
        self.time_buckets.remove(instrument.as_str());
    }

    /// Clears all accumulated DOM deltas and rolling CVD buckets across all instruments.
    pub fn clear_all(&mut self) {
        self.levels.clear();
        self.time_buckets.clear();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct OfiBookSnapshot {
    bids: Vec<PriceLevel>,
    asks: Vec<PriceLevel>,
    timestamp_ms: i64,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct OfiSample {
    timestamp_ms: i64,
    signed_flow: f64,
    abs_flow: f64,
}

/// Spoof-resistant multi-level Order Flow Imbalance (`delta L2`) tracker across live book snapshots.
///
/// Implements Cont–Kukanov–Stoikov level-by-level L2 flow deltas with single-update winsorization
/// so flash spoof walls that appear and cancel quickly net out instead of dominating the signal.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OfiTracker {
    prev_books: BTreeMap<(String, String), OfiBookSnapshot>,
    history: BTreeMap<String, VecDeque<OfiSample>>,
}

impl OfiTracker {
    const MAX_LEVELS: usize = 5;
    const MAX_SAMPLES: usize = 120;
    const MAX_WINDOW_MS: i64 = 60_000;

    pub fn new() -> Self {
        Self::default()
    }

    fn winsorize_delta(raw_delta: f64, prev_qty: f64) -> f64 {
        let cap = (prev_qty.max(1e-6)) * 3.0;
        raw_delta.clamp(-cap, cap)
    }

    /// Updates OFI state from a fresh [`VenueBook`] snapshot.
    pub fn record_book(&mut self, book: &VenueBook) {
        if book.is_crossed() {
            return;
        }
        let (Some(best_bid), Some(best_ask)) = (book.best_bid(), book.best_ask()) else {
            return;
        };
        let mid = (best_bid.price + best_ask.price) * 0.5;
        if !mid.is_finite() || mid <= 0.0 {
            return;
        }
        let inst_key = book.instrument.as_str().to_owned();
        let venue_key = (inst_key.clone(), book.venue.as_str().to_owned());
        let cur_bids: Vec<PriceLevel> = book.bids.iter().take(Self::MAX_LEVELS).copied().collect();
        let cur_asks: Vec<PriceLevel> = book.asks.iter().take(Self::MAX_LEVELS).copied().collect();

        if let Some(prev) = self.prev_books.get(&venue_key) {
            let mut signed_notional = 0.0_f64;
            let mut abs_notional = 0.0_f64;
            let depth = cur_bids
                .len()
                .min(prev.bids.len())
                .max(cur_asks.len().min(prev.asks.len()))
                .min(Self::MAX_LEVELS);
            for lvl in 0..depth {
                let weight = 0.5_f64.powi(lvl as i32);
                if let (Some(cb), Some(pb)) = (cur_bids.get(lvl), prev.bids.get(lvl)) {
                    let raw_bid_flow = if cb.price > pb.price + 1e-12 {
                        cb.quantity
                    } else if (cb.price - pb.price).abs() <= 1e-12 {
                        cb.quantity - pb.quantity
                    } else {
                        -pb.quantity
                    };
                    let flow_qty = Self::winsorize_delta(raw_bid_flow, pb.quantity.max(cb.quantity));
                    let flow_usd = weight * flow_qty * mid;
                    signed_notional += flow_usd;
                    abs_notional += flow_usd.abs();
                }
                if let (Some(ca), Some(pa)) = (cur_asks.get(lvl), prev.asks.get(lvl)) {
                    let raw_ask_flow = if ca.price < pa.price - 1e-12 {
                        ca.quantity
                    } else if (ca.price - pa.price).abs() <= 1e-12 {
                        ca.quantity - pa.quantity
                    } else {
                        -pa.quantity
                    };
                    let flow_qty = Self::winsorize_delta(raw_ask_flow, pa.quantity.max(ca.quantity));
                    let flow_usd = weight * flow_qty * mid;
                    // Ask replenishment / ask price lowering is selling pressure -> subtract
                    signed_notional -= flow_usd;
                    abs_notional += flow_usd.abs();
                }
            }
            if abs_notional.is_finite() && abs_notional > 1e-12 {
                let ring = self.history.entry(inst_key).or_default();
                ring.push_back(OfiSample {
                    timestamp_ms: book.timestamp_ms,
                    signed_flow: signed_notional,
                    abs_flow: abs_notional,
                });
                let cutoff = book.timestamp_ms.saturating_sub(Self::MAX_WINDOW_MS);
                while ring.len() > Self::MAX_SAMPLES
                    || ring.front().is_some_and(|s| s.timestamp_ms < cutoff)
                {
                    let _ = ring.pop_front();
                }
            }
        }

        self.prev_books.insert(
            venue_key,
            OfiBookSnapshot {
                bids: cur_bids,
                asks: cur_asks,
                timestamp_ms: book.timestamp_ms,
            },
        );
    }

    /// Returns spoof-resistant normalized OFI score in `[-1.0, +1.0]` over the trailing window.
    /// Positive = net bid-side liquidity pressure; negative = net ask-side pressure.
    pub fn ofi_score(&self, instrument: &InstrumentId) -> f64 {
        self.ofi_score_window(instrument, Self::MAX_WINDOW_MS)
            .unwrap_or(0.0)
    }

    /// Returns time-decayed normalized OFI score in `[-1.0, +1.0]` over `window_ms`.
    pub fn ofi_score_window(&self, instrument: &InstrumentId, window_ms: i64) -> Option<f64> {
        let ring = self.history.get(instrument.as_str())?;
        let latest_ts = ring.back()?.timestamp_ms;
        let eff_win = window_ms.max(1_000);
        let cutoff = latest_ts.saturating_sub(eff_win);
        let half_life_ms = (eff_win as f64 * 0.35).max(5_000.0);
        let decay_k = std::f64::consts::LN_2 / half_life_ms;

        let mut num = 0.0_f64;
        let mut den = 0.0_f64;
        for sample in ring.iter().rev() {
            if sample.timestamp_ms < cutoff {
                break;
            }
            let age_ms = latest_ts.saturating_sub(sample.timestamp_ms).max(0) as f64;
            let w = (-decay_k * age_ms).exp();
            num += w * sample.signed_flow;
            den += w * sample.abs_flow;
        }
        if !den.is_finite() || den <= 1e-12 {
            return None;
        }
        Some((num / den).clamp(-1.0, 1.0))
    }

    /// Clears OFI state for `instrument`.
    pub fn reset(&mut self, instrument: &InstrumentId) {
        let target = instrument.as_str();
        self.history.remove(target);
        self.prev_books.retain(|(inst, _), _| inst != target);
    }

    /// Clears OFI state across all instruments.
    pub fn clear_all(&mut self) {
        self.prev_books.clear();
        self.history.clear();
    }
}

/// Multi-venue liquidity aggregator.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiquidityAggregator {
    books: BTreeMap<(String, String), VenueBook>,
    #[serde(default)]
    ofi: OfiTracker,
}

impl LiquidityAggregator {
    pub fn new() -> Self {
        Self {
            books: BTreeMap::new(),
            ofi: OfiTracker::new(),
        }
    }

    pub fn upsert_book(&mut self, book: VenueBook) {
        self.ofi.record_book(&book);
        let key = (
            book.instrument.as_str().to_owned(),
            book.venue.as_str().to_owned(),
        );
        self.books.insert(key, book);
    }

    /// Inserts a venue book after verifying its quote currency (if specified) matches the
    /// instrument's canonical quote currency so fiat `USD` and `USDT` books are never mixed.
    pub fn upsert_book_checked(&mut self, book: VenueBook) -> GalerResult<()> {
        if let (Some(expected), Some(actual)) = (
            infer_quote_currency(&book.instrument),
            book.quote_currency.as_deref(),
        ) && !expected.eq_ignore_ascii_case(actual)
        {
            return Err(GalerError::InvalidInput(format!(
                "quote currency mismatch for {}: instrument expects {expected} but venue {} book is quoted in {actual}",
                book.instrument, book.venue
            )));
        }
        self.upsert_book(book);
        Ok(())
    }

    /// Low-latency O(1) top-of-book patch from real-time `@bookTicker` pushes without
    /// rebuilding the entire L2 orderbook vector.
    pub fn update_top_of_book(
        &mut self,
        instrument: &InstrumentId,
        venue_name: &str,
        bid: PriceLevel,
        ask: PriceLevel,
        timestamp_ms: i64,
    ) {
        let key = (instrument.as_str().to_owned(), venue_name.to_owned());
        if let Some(book) = self.books.get_mut(&key) {
            book.timestamp_ms = timestamp_ms;
            if let Some(top_bid) = book.bids.first_mut() {
                *top_bid = bid;
            } else {
                book.bids.push(bid);
            }
            if let Some(top_ask) = book.asks.first_mut() {
                *top_ask = ask;
            } else {
                book.asks.push(ask);
            }
            // Keep secondary levels strictly ordered beneath the fresh top-of-book
            if book.bids.len() > 1 {
                let b_px = bid.price;
                let mut i = 1;
                while i < book.bids.len() {
                    if book.bids.get(i).is_some_and(|lvl| lvl.price >= b_px) {
                        let _ = book.bids.remove(i);
                    } else {
                        i = i.saturating_add(1);
                    }
                }
            }
            if book.asks.len() > 1 {
                let a_px = ask.price;
                let mut i = 1;
                while i < book.asks.len() {
                    if book.asks.get(i).is_some_and(|lvl| lvl.price <= a_px) {
                        let _ = book.asks.remove(i);
                    } else {
                        i = i.saturating_add(1);
                    }
                }
            }
            let updated_clone = book.clone();
            self.ofi.record_book(&updated_clone);
        } else if let Ok(venue) = VenueId::new(venue_name)
            && let Ok(book) = VenueBook::new(
                venue,
                instrument.clone(),
                vec![bid],
                vec![ask],
                default_venue_maker_taker_fees(venue_name).1,
                4,
                timestamp_ms,
            )
        {
            let (maker, taker) = default_venue_maker_taker_fees(venue_name);
            let book = book.with_maker_taker_fees(maker, taker);
            self.ofi.record_book(&book);
            self.books.insert(key, book);
        }
    }

    /// Returns a reference to the embedded spoof-resistant multi-venue [`OfiTracker`].
    pub fn ofi_tracker(&self) -> &OfiTracker {
        &self.ofi
    }

    /// Returns the spoof-resistant Order Flow Imbalance (`delta L2`) score in `[-1.0, +1.0]`.
    pub fn ofi_score(&self, instrument: &InstrumentId) -> f64 {
        self.ofi.ofi_score(instrument)
    }

    /// Distance-decayed multi-venue L2 orderbook imbalance over `±max_bps` around NBBO mid:
    /// `w_i = exp(-lambda * bps_i)`, returning a score in `[-1.0, +1.0]`.
    pub fn weighted_obi_bps(
        &self,
        instrument: &InstrumentId,
        lambda: f64,
        max_bps: f64,
    ) -> f64 {
        let Ok(nbbo) = self.nbbo(instrument) else {
            return 0.0;
        };
        let mid = nbbo.mid_price;
        if !mid.is_finite() || mid <= 0.0 {
            return 0.0;
        }
        let eff_lambda = if lambda.is_finite() && lambda >= 0.0 {
            lambda
        } else {
            0.10
        };
        let eff_max_bps = if max_bps.is_finite() && max_bps > 0.0 {
            max_bps
        } else {
            25.0
        };
        let books = self.fresh_books_for(instrument);
        let mut weighted_bid = 0.0_f64;
        let mut weighted_ask = 0.0_f64;
        for book in &books {
            if book.is_crossed() {
                continue;
            }
            for lvl in &book.bids {
                let bps = ((mid - lvl.price) / mid) * 10_000.0;
                let dist = bps.abs();
                if dist <= eff_max_bps {
                    let w = (-eff_lambda * dist).exp();
                    weighted_bid += w * lvl.quantity * lvl.price;
                }
            }
            for lvl in &book.asks {
                let bps = ((lvl.price - mid) / mid) * 10_000.0;
                let dist = bps.abs();
                if dist <= eff_max_bps {
                    let w = (-eff_lambda * dist).exp();
                    weighted_ask += w * lvl.quantity * lvl.price;
                }
            }
        }
        let denom = weighted_bid + weighted_ask;
        if !denom.is_finite() || denom <= 1e-12 {
            0.0
        } else {
            ((weighted_bid - weighted_ask) / denom).clamp(-1.0, 1.0)
        }
    }

    /// Removes all cached venue books for an instrument before replacing with fresh live exchange books.
    pub fn clear_instrument(&mut self, instrument: &InstrumentId) {
        self.books.retain(|_, b| b.instrument != *instrument);
    }

    pub fn books_for(&self, instrument: &InstrumentId) -> Vec<&VenueBook> {
        self.books
            .values()
            .filter(|b| b.instrument == *instrument)
            .collect()
    }

    /// Returns active venue books for NBBO / consolidated depth / routing / UI display:
    /// - Strictly excludes books whose `quote_currency` conflicts with the instrument's canonical
    ///   quote currency (so fiat `USD` books are never mixed with `USDT` books).
    /// - Excludes internally crossed single-venue books (`best_bid > best_ask`) when valid books exist.
    /// - Excludes stale secondary snapshots (`>1.5s` older than the freshest live venue) whose
    ///   prices cross the freshest real-time book.
    pub fn fresh_books_for(&self, instrument: &InstrumentId) -> Vec<&VenueBook> {
        let expected_quote = infer_quote_currency(instrument);
        let quote_matched: Vec<&VenueBook> = self
            .books_for(instrument)
            .into_iter()
            .filter(|b| match (expected_quote.as_deref(), b.quote_currency.as_deref()) {
                (Some(exp), Some(actual)) => exp.eq_ignore_ascii_case(actual),
                _ => true,
            })
            .collect();
        if quote_matched.is_empty() {
            return Vec::new();
        }
        let non_self_crossed: Vec<&VenueBook> = quote_matched
            .iter()
            .copied()
            .filter(|b| !b.is_crossed())
            .collect();
        let candidates = if non_self_crossed.is_empty() {
            quote_matched
        } else {
            non_self_crossed
        };
        if candidates.len() <= 1 {
            return candidates;
        }
        let Some(freshest) = candidates.iter().max_by_key(|b| b.timestamp_ms).copied() else {
            return candidates;
        };
        let (Some(f_bid), Some(f_ask)) = (freshest.best_bid(), freshest.best_ask()) else {
            return candidates;
        };
        let filtered: Vec<&VenueBook> = candidates
            .iter()
            .copied()
            .filter(|b| {
                let stale = freshest.timestamp_ms.saturating_sub(b.timestamp_ms) > 1_500;
                if !stale {
                    return true;
                }
                let crossed = b.best_ask().is_some_and(|a| a.price < f_bid.price)
                    || b.best_bid().is_some_and(|bid| bid.price > f_ask.price);
                !crossed
            })
            .collect();
        if filtered.is_empty() {
            vec![freshest]
        } else {
            filtered
        }
    }

    /// Returns fresh quote-compatible venue books further filtered so no venue crosses the
    /// freshest venue's top-of-book (useful when isolating an uncrossed quote during venue divergence).
    pub fn uncrossed_books_for(&self, instrument: &InstrumentId) -> Vec<&VenueBook> {
        let fresh = self.fresh_books_for(instrument);
        if fresh.len() <= 1 {
            return fresh;
        }
        let Some(freshest) = fresh.iter().max_by_key(|b| b.timestamp_ms).copied() else {
            return fresh;
        };
        let (Some(f_bid), Some(f_ask)) = (freshest.best_bid(), freshest.best_ask()) else {
            return fresh;
        };
        let mut kept: Vec<&VenueBook> = fresh
            .into_iter()
            .filter(|b| {
                if std::ptr::eq(*b, freshest) {
                    return true;
                }
                if b.is_crossed() {
                    return false;
                }
                let crosses_freshest = b.best_ask().is_some_and(|a| a.price < f_bid.price)
                    || b.best_bid().is_some_and(|bid| bid.price > f_ask.price);
                !crosses_freshest
            })
            .collect();
        if kept.is_empty() {
            kept.push(freshest);
        }
        kept
    }

    pub fn nbbo(&self, instrument: &InstrumentId) -> GalerResult<Nbbo> {
        let books = self.fresh_books_for(instrument);
        if books.is_empty() {
            return Err(GalerError::NotFound(format!(
                "no liquidity books for {instrument}"
            )));
        }

        let mut best_bid: Option<(VenueId, PriceLevel)> = None;
        let mut best_ask: Option<(VenueId, PriceLevel)> = None;

        for book in &books {
            if let Some(bid) = book.best_bid() {
                let replace = best_bid.as_ref().is_none_or(|(_, cur)| bid.price > cur.price);
                if replace {
                    best_bid = Some((book.venue.clone(), bid));
                }
            }
            if let Some(ask) = book.best_ask() {
                let replace = best_ask.as_ref().is_none_or(|(_, cur)| ask.price < cur.price);
                if replace {
                    best_ask = Some((book.venue.clone(), ask));
                }
            }
        }

        let (best_bid_venue, bid) = best_bid
            .ok_or_else(|| GalerError::NotFound(format!("no bids for {instrument}")))?;
        let (best_ask_venue, ask) = best_ask
            .ok_or_else(|| GalerError::NotFound(format!("no asks for {instrument}")))?;

        let mid_price = (bid.price + ask.price) * 0.5;
        // Signed spread: NEVER apply `.abs()` so negative/crossed spreads remain explicit.
        let raw_spread = ask.price - bid.price;
        let is_crossed = bid.price > ask.price;
        let spread_bps = if mid_price > 0.0 {
            (raw_spread / mid_price) * 10_000.0
        } else {
            0.0
        };

        Ok(Nbbo {
            instrument: instrument.clone(),
            best_bid: bid.price,
            best_bid_qty: bid.quantity,
            best_bid_venue,
            best_ask: ask.price,
            best_ask_qty: ask.quantity,
            best_ask_venue,
            mid_price,
            spread_bps,
            is_crossed,
            venue_count: books.len(),
        })
    }

    pub fn consolidated_depth(
        &self,
        instrument: &InstrumentId,
        max_levels: usize,
    ) -> GalerResult<ConsolidatedDepth> {
        let books = self.fresh_books_for(instrument);
        if books.is_empty() {
            return Err(GalerError::NotFound(format!(
                "no liquidity books for {instrument}"
            )));
        }
        let mut bids = Vec::new();
        let mut asks = Vec::new();
        for book in &books {
            let taker_fee = book.effective_taker_fee_bps();
            let maker_fee = book.effective_maker_fee_bps();
            for lvl in &book.bids {
                bids.push(VenuePriceLevel {
                    venue: book.venue.clone(),
                    price: lvl.price,
                    quantity: lvl.quantity,
                    fee_bps: taker_fee,
                    maker_fee_bps: maker_fee,
                    taker_fee_bps: taker_fee,
                    latency_ms: book.latency_ms,
                });
            }
            for lvl in &book.asks {
                asks.push(VenuePriceLevel {
                    venue: book.venue.clone(),
                    price: lvl.price,
                    quantity: lvl.quantity,
                    fee_bps: taker_fee,
                    maker_fee_bps: maker_fee,
                    taker_fee_bps: taker_fee,
                    latency_ms: book.latency_ms,
                });
            }
        }
        bids.sort_by(|a, b| b.price.total_cmp(&a.price));
        asks.sort_by(|a, b| a.price.total_cmp(&b.price));
        bids.truncate(max_levels);
        asks.truncate(max_levels);

        let total_bid_notional: f64 = bids.iter().map(|l| l.price * l.quantity).sum();
        let total_ask_notional: f64 = asks.iter().map(|l| l.price * l.quantity).sum();
        let denom = total_bid_notional + total_ask_notional;
        let imbalance = if denom > 0.0 {
            (total_bid_notional - total_ask_notional) / denom
        } else {
            0.0
        };

        Ok(ConsolidatedDepth {
            instrument: instrument.clone(),
            bids,
            asks,
            total_bid_notional,
            total_ask_notional,
            imbalance,
        })
    }

    /// Returns all fresh, quote-compatible venue levels sorted by effective net price
    /// (including fee bps) for smart order routing.
    pub fn routable_levels(
        &self,
        instrument: &InstrumentId,
        side: Side,
    ) -> GalerResult<Vec<VenuePriceLevel>> {
        let books = self.fresh_books_for(instrument);
        if books.is_empty() {
            return Err(GalerError::NotFound(format!(
                "no liquidity books for {instrument}"
            )));
        }
        let mut levels = Vec::new();
        for book in &books {
            if book.is_crossed() {
                continue;
            }
            let taker_fee = book.effective_taker_fee_bps();
            let maker_fee = book.effective_maker_fee_bps();
            let source = match side {
                Side::Buy => &book.asks,
                Side::Sell => &book.bids,
            };
            for lvl in source {
                levels.push(VenuePriceLevel {
                    venue: book.venue.clone(),
                    price: lvl.price,
                    quantity: lvl.quantity,
                    fee_bps: taker_fee,
                    maker_fee_bps: maker_fee,
                    taker_fee_bps: taker_fee,
                    latency_ms: book.latency_ms,
                });
            }
        }
        match side {
            Side::Buy => levels.sort_by(|a, b| {
                let eff_a = a.price * (1.0 + a.fee_bps / 10_000.0);
                let eff_b = b.price * (1.0 + b.fee_bps / 10_000.0);
                eff_a.total_cmp(&eff_b)
            }),
            Side::Sell => levels.sort_by(|a, b| {
                let eff_a = a.price * (1.0 - a.fee_bps / 10_000.0);
                let eff_b = b.price * (1.0 - b.fee_bps / 10_000.0);
                eff_b.total_cmp(&eff_a)
            }),
        }
        Ok(levels)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_nbbo_across_venues() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut agg = LiquidityAggregator::new();
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("binance").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_000.0, 1.5).unwrap()],
                vec![PriceLevel::new(95_010.0, 1.0).unwrap()],
                4.0,
                12,
                1_000,
            )
            .unwrap(),
        );
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("coinbase").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_002.0, 0.8).unwrap()],
                vec![PriceLevel::new(95_008.0, 0.5).unwrap()],
                6.0,
                18,
                1_000,
            )
            .unwrap(),
        );

        let nbbo = agg.nbbo(&inst).unwrap();
        assert_eq!(nbbo.best_bid_venue.as_str(), "coinbase");
        assert_eq!(nbbo.best_ask_venue.as_str(), "coinbase");
        assert!((nbbo.best_bid - 95_002.0).abs() < 1e-6);
        assert!((nbbo.best_ask - 95_008.0).abs() < 1e-6);
        assert!(!nbbo.is_crossed);
        assert!(nbbo.spread() > 0.0);
        assert!(nbbo.spread_bps > 0.0);
        assert_eq!(nbbo.venue_count, 2);
    }

    #[test]
    fn fresh_books_for_and_routable_levels_exclude_stale_crossed_book() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut agg = LiquidityAggregator::new();
        // Stale secondary book (3s older) whose ask crosses the fresher live bid
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("okx").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(94_900.0, 2.0).unwrap()],
                vec![PriceLevel::new(94_910.0, 2.0).unwrap()],
                2.5,
                15,
                1_000,
            )
            .unwrap(),
        );
        // Fresh live streaming book
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("binance").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_000.0, 1.5).unwrap()],
                vec![PriceLevel::new(95_005.0, 1.5).unwrap()],
                2.0,
                8,
                4_000,
            )
            .unwrap(),
        );

        let fresh = agg.fresh_books_for(&inst);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh.first().unwrap().venue.as_str(), "binance");

        let nbbo = agg.nbbo(&inst).unwrap();
        assert!(!nbbo.is_crossed);
        assert!((nbbo.best_ask - 95_005.0).abs() < 1e-6);
        assert!(nbbo.spread_bps > 0.0);

        let routable = agg.routable_levels(&inst, Side::Buy).unwrap();
        assert_eq!(routable.len(), 1);
        assert_eq!(routable.first().unwrap().venue.as_str(), "binance");
        assert!((routable.first().unwrap().price - 95_005.0).abs() < 1e-6);
    }

    #[test]
    fn nbbo_explicitly_flags_crossed_fresh_books_with_negative_spread() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut agg = LiquidityAggregator::new();
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("binance").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_050.0, 1.0).unwrap()],
                vec![PriceLevel::new(95_055.0, 1.0).unwrap()],
                2.0,
                10,
                5_000,
            )
            .unwrap(),
        );
        // Equally fresh venue whose ask is below Binance's bid (crossed market)
        agg.upsert_book(
            VenueBook::new(
                VenueId::new("bybit").unwrap(),
                inst.clone(),
                vec![PriceLevel::new(95_000.0, 1.0).unwrap()],
                vec![PriceLevel::new(95_010.0, 1.0).unwrap()],
                2.0,
                12,
                5_000,
            )
            .unwrap(),
        );

        let nbbo = agg.nbbo(&inst).unwrap();
        assert!(nbbo.is_crossed, "crossed fresh books must set is_crossed = true");
        assert!(nbbo.spread() < 0.0, "spread must be negative, never hidden with abs()");
        assert!(nbbo.spread_bps < 0.0, "spread_bps must be negative when crossed");

        let uncrossed = agg.uncrossed_books_for(&inst);
        assert_eq!(uncrossed.len(), 1);
    }

    #[test]
    fn quote_currency_separation_never_mixes_fiat_usd_with_usdt() {
        let usdt_inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let usd_inst = InstrumentId::new("KRAKEN:BTCUSD").unwrap();
        assert_eq!(infer_quote_currency(&usdt_inst).as_deref(), Some("USDT"));
        assert_eq!(infer_quote_currency(&usd_inst).as_deref(), Some("USD"));

        let mut agg = LiquidityAggregator::new();
        let binance_usdt = VenueBook::new(
            VenueId::new("binance").unwrap(),
            usdt_inst.clone(),
            vec![PriceLevel::new(95_050.0, 1.0).unwrap()],
            vec![PriceLevel::new(95_055.0, 1.0).unwrap()],
            2.0,
            8,
            5_000,
        )
        .unwrap()
        .with_quote_currency("USDT");
        let kraken_fiat_usd = VenueBook::new(
            VenueId::new("kraken").unwrap(),
            usdt_inst.clone(),
            vec![PriceLevel::new(94_980.0, 1.0).unwrap()],
            vec![PriceLevel::new(94_990.0, 1.0).unwrap()],
            3.5,
            20,
            5_000,
        )
        .unwrap()
        .with_quote_currency("USD");

        assert!(agg.upsert_book_checked(binance_usdt).is_ok());
        assert!(
            agg.upsert_book_checked(kraken_fiat_usd.clone()).is_err(),
            "upsert_book_checked must reject USD book on USDT instrument"
        );

        // Even if inserted via unchecked upsert_book, fresh_books_for / nbbo / routable_levels exclude it
        agg.upsert_book(kraken_fiat_usd);
        let fresh = agg.fresh_books_for(&usdt_inst);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh.first().unwrap().venue.as_str(), "binance");
        let nbbo = agg.nbbo(&usdt_inst).unwrap();
        assert!(!nbbo.is_crossed);
        assert_eq!(nbbo.venue_count, 1);
    }

    #[test]
    fn dom_delta_tracker_accumulates_real_buy_sell_volume_and_resets() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut tracker = DomDeltaTracker::default();
        // Buyer aggressor (is_buyer_maker = false) -> bought_qty
        tracker.record_trade(&btc, 95_000.25, 1.5, false);
        tracker.record_trade(&btc, 95_000.40, 0.5, false);
        // Seller aggressor (is_buyer_maker = true) -> sold_qty
        tracker.record_trade(&btc, 95_000.10, 0.8, true);

        let at_95k = tracker.delta_at_level(&btc, 95_000.0, 1.0);
        assert!((at_95k.bought_qty - 2.0).abs() < 1e-9);
        assert!((at_95k.sold_qty - 0.8).abs() < 1e-9);
        assert!((at_95k.net_delta() - 1.2).abs() < 1e-9);
        assert!((at_95k.total_volume() - 2.8).abs() < 1e-9);

        let bucketed = tracker.bucketed_deltas(&btc, 1.0);
        assert_eq!(bucketed.len(), 1);
        assert!((bucketed.get(&95_000).unwrap().net_delta() - 1.2).abs() < 1e-9);

        tracker.reset(&btc);
        assert!(tracker.deltas_for(&btc).is_empty());
        assert!((tracker.delta_at_level(&btc, 95_000.0, 1.0).total_volume()).abs() < 1e-9);
    }

    #[test]
    fn microprice_weighted_obi_ofi_and_rolling_cvd_work() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut agg = LiquidityAggregator::new();
        let b1 = VenueBook::new(
            VenueId::new("binance").unwrap(),
            btc.clone(),
            vec![
                PriceLevel::new(100_000.0, 4.0).unwrap(),
                PriceLevel::new(99_900.0, 2.0).unwrap(),
                PriceLevel::new(99_000.0, 50.0).unwrap(), // 100 bps away -> excluded by ±25 bps
            ],
            vec![
                PriceLevel::new(100_010.0, 1.0).unwrap(),
                PriceLevel::new(100_110.0, 1.0).unwrap(),
            ],
            10.0,
            8,
            10_000,
        )
        .unwrap()
        .with_maker_taker_fees(2.0, 10.0);
        assert!((b1.maker_fee_bps - 2.0).abs() < 1e-9);
        assert!((b1.taker_fee_bps - 10.0).abs() < 1e-9);
        agg.upsert_book(b1);

        let nbbo = agg.nbbo(&btc).unwrap();
        // Stoikov microprice: (4*100_010 + 1*100_000) / 5 = 100_008.0
        assert!((nbbo.microprice() - 100_008.0).abs() < 1e-6);
        assert!(nbbo.microprice_skew() > 0.5);

        let obi = agg.weighted_obi_bps(&btc, 0.12, 25.0);
        assert!(obi > 0.4 && obi <= 1.0, "expected positive weighted OBI, got {obi}");

        // Second snapshot strengthens bids and lifts asks -> positive OFI
        let b2 = VenueBook::new(
            VenueId::new("binance").unwrap(),
            btc.clone(),
            vec![
                PriceLevel::new(100_002.0, 5.0).unwrap(),
                PriceLevel::new(99_900.0, 2.5).unwrap(),
            ],
            vec![
                PriceLevel::new(100_012.0, 0.8).unwrap(),
                PriceLevel::new(100_110.0, 1.0).unwrap(),
            ],
            10.0,
            8,
            11_000,
        )
        .unwrap();
        agg.upsert_book(b2);
        assert!(
            agg.ofi_score(&btc) > 0.3,
            "expected positive OFI, got {}",
            agg.ofi_score(&btc)
        );

        // Rolling CVD windows (1m, 5m, 15m)
        let mut dom = DomDeltaTracker::new();
        // 10 minutes ago: heavy selling
        dom.record_trade_at(&btc, 99_900.0, 10.0, true, 1_000_000);
        // 30 seconds before latest: strong buying
        dom.record_trade_at(&btc, 100_000.0, 6.0, false, 1_570_000);
        dom.record_trade_at(&btc, 100_005.0, 2.0, true, 1_595_000);

        let (cvd_1m, buy_1m, sell_1m) = dom.rolling_cvd_normalized(&btc, 60_000).unwrap();
        assert!((buy_1m - 6.0).abs() < 1e-9);
        assert!((sell_1m - 2.0).abs() < 1e-9);
        assert!((cvd_1m - 0.5).abs() < 1e-9);

        let (cvd_15m, buy_15m, sell_15m) = dom.rolling_cvd_normalized(&btc, 900_000).unwrap();
        assert!((buy_15m - 6.0).abs() < 1e-9);
        assert!((sell_15m - 12.0).abs() < 1e-9);
        assert!(cvd_15m < -0.3);
    }
}
