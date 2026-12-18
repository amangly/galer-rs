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
        Ok(Self {
            venue,
            instrument,
            bids,
            asks,
            fee_bps,
            latency_ms,
            timestamp_ms,
        })
    }

    pub fn best_bid(&self) -> Option<PriceLevel> {
        self.bids.first().copied()
    }

    pub fn best_ask(&self) -> Option<PriceLevel> {
        self.asks.first().copied()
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
    pub venue_count: usize,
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

    /// Returns active venue books for NBBO / consolidated depth, filtering out stale secondary
    /// snapshots (`>1.5s` older than the live streaming venue) whose prices are crossed against
    /// the freshest real-time book.
    fn fresh_books_for(&self, instrument: &InstrumentId) -> Vec<&VenueBook> {
        let all = self.books_for(instrument);
        if all.len() <= 1 {
            return all;
        }
        let Some(freshest) = all.iter().max_by_key(|b| b.timestamp_ms).copied() else {
            return all;
        };
        let (Some(f_bid), Some(f_ask)) = (freshest.best_bid(), freshest.best_ask()) else {
            return all;
        };
        let filtered: Vec<&VenueBook> = all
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
        if filtered.is_empty() { all } else { filtered }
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
        let spread_bps = if mid_price > 0.0 {
            ((ask.price - bid.price) / mid_price) * 10_000.0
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

    /// Returns all venue levels sorted by effective net price (including fee bps) for routing.
    pub fn routable_levels(
        &self,
        instrument: &InstrumentId,
        side: Side,
    ) -> GalerResult<Vec<VenuePriceLevel>> {
        let books = self.books_for(instrument);
        if books.is_empty() {
            return Err(GalerError::NotFound(format!(
                "no liquidity books for {instrument}"
            )));
        }
        let mut levels = Vec::new();
        for book in &books {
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
        assert_eq!(nbbo.venue_count, 2);
    }
}
