use galer_types::{GalerError, GalerResult, InstrumentId, Side, VenueId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
        Ok(Self {
            venue,
            instrument,
            bids,
            asks,
            fee_bps,
            latency_ms,
            timestamp_ms,
            quote_currency,
        })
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
}

/// Tagged level preserving venue provenance inside an aggregated multi-venue book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VenuePriceLevel {
    pub venue: VenueId,
    pub price: f64,
    pub quantity: f64,
    pub fee_bps: f64,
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

/// Real per-instrument DOM trade volume delta tracker backed by live exchange trade prints.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DomDeltaTracker {
    /// Fine-grained map: `instrument -> (price_micro_key -> (price, PriceLevelDelta))`.
    levels: BTreeMap<String, BTreeMap<i64, (f64, PriceLevelDelta)>>,
}

impl DomDeltaTracker {
    const MAX_LEVELS_PER_INSTRUMENT: usize = 2_048;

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

    /// Clears all accumulated DOM trade volume deltas for `instrument`.
    pub fn reset(&mut self, instrument: &InstrumentId) {
        self.levels.remove(instrument.as_str());
    }

    /// Clears all accumulated DOM deltas across all instruments.
    pub fn clear_all(&mut self) {
        self.levels.clear();
    }
}

/// Multi-venue liquidity aggregator.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiquidityAggregator {
    books: BTreeMap<(String, String), VenueBook>,
}

impl LiquidityAggregator {
    pub fn new() -> Self {
        Self {
            books: BTreeMap::new(),
        }
    }

    pub fn upsert_book(&mut self, book: VenueBook) {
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
        } else if let Ok(venue) = VenueId::new(venue_name)
            && let Ok(book) = VenueBook::new(
                venue,
                instrument.clone(),
                vec![bid],
                vec![ask],
                2.0,
                4,
                timestamp_ms,
            )
        {
            self.books.insert(key, book);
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
            for lvl in &book.bids {
                bids.push(VenuePriceLevel {
                    venue: book.venue.clone(),
                    price: lvl.price,
                    quantity: lvl.quantity,
                    fee_bps: book.fee_bps,
                    latency_ms: book.latency_ms,
                });
            }
            for lvl in &book.asks {
                asks.push(VenuePriceLevel {
                    venue: book.venue.clone(),
                    price: lvl.price,
                    quantity: lvl.quantity,
                    fee_bps: book.fee_bps,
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
            let source = match side {
                Side::Buy => &book.asks,
                Side::Sell => &book.bids,
            };
            for lvl in source {
                levels.push(VenuePriceLevel {
                    venue: book.venue.clone(),
                    price: lvl.price,
                    quantity: lvl.quantity,
                    fee_bps: book.fee_bps,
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
}
