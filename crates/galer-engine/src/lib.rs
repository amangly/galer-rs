pub mod commands;

use galer_alerts::{AlertCondition, AlertEvent, AlertStore};
use galer_backtest::{BacktestConfig, BacktestResult, run_ema_crossover, run_pine_script};
use galer_data::{
    LiveTradeTick, LiveVenueFeedSnapshot, TradeBatchSummary, default_symbol_directory,
    fetch_live_instrument_snapshot, generate_deterministic_series, quote_from_series,
    seed_multi_venue_liquidity,
};
use galer_drawings::{ChartPoint, DrawingKind, DrawingStore, catalog as drawing_catalog};
use galer_indicators::{IndicatorPlot, evaluate_slug, library_catalog};
use galer_liquidity::{LiquidityAggregator, PriceLevel, VenueBook};
use galer_router::{ExecutionReceipt, OrderRequest, RiskPolicy, RoutePlan, SmartRouter};
use galer_series::BarSeries;
use galer_storage::GalerStorage;
use galer_types::{
    Bar, ColorScheme, DrawingMode, GalerError, GalerResult, InstrumentId, OrderKind, PriceStyle,
    QuoteTick, Side, SnapMode, Timeframe, ViewMode,
};
use galer_workspace::{
    BottomTab, GridLayout, InspectorTab, OrderBookSubTab, WatchlistFilter, WorkspaceDocument,
    WorkspaceTab,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Saved strategy descriptor matching `/api/strategies/saved`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedStrategy {
    pub id: String,
    pub name: String,
    pub config: BacktestConfig,
    pub run_token: Option<String>,
    pub net_profit: Option<f64>,
}

/// Active tab-drag state matching `tabs:dragStart/End/release`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabDragState {
    pub drag_id: String,
    pub tab_id: String,
    pub title: String,
}

/// Undoable snapshot of workspace + drawings.
#[derive(Debug, Clone)]
struct HistorySnapshot {
    workspace: WorkspaceDocument,
    drawings: DrawingStore,
}

/// Sendable in-memory persistence snapshot so GPUI can flush `redb` off-thread
/// with zero UI-thread frame blocking.
#[derive(Debug, Clone)]
pub struct PersistSnapshot {
    pub workspace: WorkspaceDocument,
    pub drawings: DrawingStore,
    pub alerts: AlertStore,
    pub router: SmartRouter,
}

impl PersistSnapshot {
    pub fn write_to_storage(&self, storage: &GalerStorage) -> GalerResult<()> {
        storage.save_workspace(&self.workspace)?;
        storage.save_settings(&self.workspace.settings)?;
        storage.save_watchlists(&self.workspace.watchlists)?;
        storage.save_drawings(&self.drawings)?;
        storage.save_alerts(&self.alerts)?;
        storage.save_router(&self.router)?;
        Ok(())
    }
}

/// Snapshot payload for live external market feed ingestion (candles, L2 books, quote, tape).
#[derive(Debug, Clone)]
pub struct LiveFeedIngest {
    pub instrument: InstrumentId,
    pub timeframe: Timeframe,
    pub series: Option<BarSeries>,
    pub books: Vec<galer_liquidity::VenueBook>,
    pub quote: Option<QuoteTick>,
    pub live_trades: Vec<Value>,
    pub source_label: String,
}

/// Live engine state orchestrating all GALER pure-data domain crates.
#[derive(Debug)]
pub struct GalerEngine {
    pub workspace: WorkspaceDocument,
    pub drawings: DrawingStore,
    pub alerts: AlertStore,
    pub liquidity: LiquidityAggregator,
    pub router: SmartRouter,
    pub series_cache: BTreeMap<(String, u32), BarSeries>,
    pub quotes: BTreeMap<String, QuoteTick>,
    pub last_backtest: Option<BacktestResult>,
    pub saved_strategies: Vec<SavedStrategy>,
    pub cached_plans: BTreeMap<String, RoutePlan>,
    pub active_settings_section: Option<String>,
    pub active_tab_drag: Option<TabDragState>,
    pub detached_windows: Vec<String>,
    pub command_log: Vec<String>,
    pub live_feed_source: String,
    pub recent_trades: BTreeMap<String, Vec<Value>>,
    pub fired_alert_toasts: Vec<AlertEvent>,
    pub live_news: BTreeMap<String, Vec<galer_data::TickerHeadline>>,
    pub recent_fills: Vec<ExecutionReceipt>,
    live_depth_instruments: BTreeSet<String>,
    undo_stack: Vec<HistorySnapshot>,
    redo_stack: Vec<HistorySnapshot>,
    sim_clock_ms: i64,
    tick_counter: u64,
    next_run_seq: u64,
}

impl GalerEngine {
    pub fn new_seeded() -> GalerResult<Self> {
        let workspace = WorkspaceDocument::default_seeded()?;
        // 2025-12-18 09:34:44 UTC (matches Vela reference session clock cleanly)
        let sim_clock_ms = 1_766_050_484_000_i64;
        let mut engine = Self {
            workspace,
            drawings: DrawingStore::default(),
            alerts: AlertStore::default(),
            liquidity: LiquidityAggregator::new(),
            router: SmartRouter::new(RiskPolicy::default()),
            series_cache: BTreeMap::new(),
            quotes: BTreeMap::new(),
            last_backtest: None,
            saved_strategies: Vec::new(),
            cached_plans: BTreeMap::new(),
            active_settings_section: None,
            active_tab_drag: None,
            detached_windows: vec!["win-primary".to_owned()],
            command_log: Vec::new(),
            live_feed_source: "Deterministic Offline Seed".to_owned(),
            recent_trades: BTreeMap::new(),
            fired_alert_toasts: Vec::new(),
            live_news: BTreeMap::new(),
            recent_fills: Vec::new(),
            live_depth_instruments: BTreeSet::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            sim_clock_ms,
            tick_counter: 0,
            next_run_seq: 1,
        };

        // Seed bars & multi-venue liquidity for the entire default symbol directory.
        let dir = default_symbol_directory()?;
        for sym in dir {
            let series =
                generate_deterministic_series(&sym.id, Timeframe::M15, 240, engine.sim_clock_ms)?;
            if let Some(q) = quote_from_series(&series) {
                seed_multi_venue_liquidity(&mut engine.liquidity, &sym.id, q.last, q.timestamp_ms)?;
                engine.quotes.insert(sym.id.as_str().to_owned(), q);
            }
            engine
                .series_cache
                .insert((sym.id.as_str().to_owned(), Timeframe::M15.seconds), series);
        }

        // Seed one initial alert rule and an initial backtest so panels are rich on first paint.
        if let Some(cell) = engine.workspace.active_cell().cloned() {
            if let Some(q) = engine.quotes.get(cell.symbol.as_str()).cloned() {
                engine.alerts.add_rule(
                    format!("{} Breakout Alert", cell.symbol.symbol_part()),
                    cell.symbol.clone(),
                    cell.timeframe,
                    AlertCondition::PriceAbove(q.last * 1.005),
                    false,
                );
            }
            let _ = engine.dispatch("quant:backtest", json!({}));
        }

        Ok(engine)
    }

    /// Loads persisted workspace/drawings/alerts/router state if available in `GalerStorage`.
    pub fn hydrate_from_storage(&mut self, storage: &GalerStorage) -> GalerResult<()> {
        if let Some(ws) = storage.load_workspace()? {
            self.workspace = ws;
        }
        if let Some(drw) = storage.load_drawings()? {
            self.drawings = drw;
        }
        if let Some(alr) = storage.load_alerts()? {
            self.alerts = alr;
        }
        if let Some(rtr) = storage.load_router()? {
            self.router = rtr;
        }
        Ok(())
    }

    /// Persists workspace, settings, watchlists, drawings, alerts, and router state.
    pub fn persist_snapshot(&self) -> PersistSnapshot {
        PersistSnapshot {
            workspace: self.workspace.clone(),
            drawings: self.drawings.clone(),
            alerts: self.alerts.clone(),
            router: self.router.clone(),
        }
    }

    pub fn persist_to_storage(&self, storage: &GalerStorage) -> GalerResult<()> {
        storage.save_workspace(&self.workspace)?;
        storage.save_settings(&self.workspace.settings)?;
        storage.save_watchlists(&self.workspace.watchlists)?;
        storage.save_drawings(&self.drawings)?;
        storage.save_alerts(&self.alerts)?;
        storage.save_router(&self.router)?;
        Ok(())
    }

    pub fn active_symbol(&self) -> Option<InstrumentId> {
        self.workspace.active_cell().map(|c| c.symbol.clone())
    }

    pub fn active_timeframe(&self) -> Timeframe {
        self.workspace
            .active_cell()
            .map_or(Timeframe::M15, |c| c.timeframe)
    }

    pub fn ensure_series(
        &mut self,
        instrument: &InstrumentId,
        timeframe: Timeframe,
    ) -> GalerResult<&BarSeries> {
        let key = (instrument.as_str().to_owned(), timeframe.seconds);
        if !self.series_cache.contains_key(&key) {
            let series =
                generate_deterministic_series(instrument, timeframe, 240, self.sim_clock_ms)?;
            if let Some(q) = quote_from_series(&series) {
                let _ = seed_multi_venue_liquidity(
                    &mut self.liquidity,
                    instrument,
                    q.last,
                    q.timestamp_ms,
                );
                self.quotes.insert(instrument.as_str().to_owned(), q);
            }
            self.series_cache.insert(key.clone(), series);
        }
        self.series_cache
            .get(&key)
            .ok_or_else(|| GalerError::NotFound(format!("series missing for {instrument}")))
    }

    pub fn active_series(&mut self) -> GalerResult<BarSeries> {
        let sym = self
            .active_symbol()
            .ok_or_else(|| GalerError::NotFound("no active chart cell".to_owned()))?;
        let tf = self.active_timeframe();
        Ok(self.ensure_series(&sym, tf)?.clone())
    }

    pub fn active_indicator_plots(&mut self) -> GalerResult<Vec<IndicatorPlot>> {
        let slugs = self
            .workspace
            .active_cell()
            .map(|c| c.indicators.clone())
            .unwrap_or_default();
        let series = self.active_series()?;
        let mut plots = Vec::new();
        for slug in &slugs {
            plots.extend(evaluate_slug(&series, slug));
        }
        Ok(plots)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(HistorySnapshot {
            workspace: self.workspace.clone(),
            drawings: self.drawings.clone(),
        });
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.workspace.revision = self.workspace.revision.saturating_add(1);
    }

    fn record_log(&mut self, id: &str) {
        self.command_log.push(id.to_owned());
        if self.command_log.len() > 200 {
            self.command_log.remove(0);
        }
    }

    fn is_offline_feed(&self) -> bool {
        let lower = self.live_feed_source.to_ascii_lowercase();
        lower.contains("offline") || lower.contains("seed") || lower.is_empty()
    }

    fn push_alert_toasts(&mut self, fired: &[AlertEvent]) {
        if fired.is_empty() {
            return;
        }
        self.fired_alert_toasts.extend(fired.iter().cloned());
        if self.fired_alert_toasts.len() > 20 {
            let overflow = self.fired_alert_toasts.len().saturating_sub(20);
            self.fired_alert_toasts.drain(0..overflow);
        }
    }

    fn push_recent_fills(&mut self, fills: &[ExecutionReceipt]) {
        if fills.is_empty() {
            return;
        }
        self.recent_fills.extend(fills.iter().cloned());
        if self.recent_fills.len() > 100 {
            let overflow = self.recent_fills.len().saturating_sub(100);
            self.recent_fills.drain(0..overflow);
        }
    }

    /// Ingests a live external market feed snapshot (candles, L2 venue books, quote, tape),
    /// evaluates active alert rules against the updated series, triggers resting orders / SL-TP,
    /// and queues fired alert toasts.
    pub fn ingest_live_feed(&mut self, ingest: LiveFeedIngest) -> Vec<AlertEvent> {
        let key = (ingest.instrument.as_str().to_owned(), ingest.timeframe.seconds);
        let updated_series = ingest.series.is_some();
        let was_ws_live = self.live_feed_source.starts_with("WS");
        let existing_tail = if was_ws_live {
            self.series_cache.get(&key).and_then(BarSeries::last)
        } else {
            None
        };
        if let Some(mut series) = ingest.series {
            // Preserve fresher real-time WebSocket forming candle ticks when HTTP history backfills
            let tf_ms = i64::from(ingest.timeframe.seconds)
                .saturating_mul(1_000)
                .max(1_000);
            if let Some(ws_bar) = existing_tail
                && let Some(http_tail) = series.last()
            {
                if ws_bar.time_ms == http_tail.time_ms {
                    let merged_high = http_tail.high.max(ws_bar.high).max(ws_bar.close);
                    let merged_low = http_tail.low.min(ws_bar.low).min(ws_bar.close);
                    let merged_vol = http_tail.volume.max(ws_bar.volume);
                    if let Ok(merged) = Bar::new(
                        http_tail.time_ms,
                        http_tail.open,
                        merged_high,
                        merged_low,
                        ws_bar.close,
                        merged_vol,
                    ) {
                        let _ = series.push(merged);
                    }
                } else if ws_bar.time_ms > http_tail.time_ms
                    && ws_bar.time_ms - http_tail.time_ms <= tf_ms.saturating_mul(2)
                {
                    let _ = series.push(ws_bar);
                }
            }
            self.series_cache.insert(key.clone(), series);
        }
        if !ingest.books.is_empty() {
            // Evict stale offline-seeded venue books (e.g. Coinbase @ 91k) so consolidated NBBO
            // reflects ONLY the live multi-venue books from real exchanges.
            self.liquidity.clear_instrument(&ingest.instrument);
            self.live_depth_instruments
                .insert(ingest.instrument.as_str().to_owned());
            for book in ingest.books {
                self.liquidity.upsert_book(book);
            }
        }
        if let Some(quote) = ingest.quote {
            self.quotes
                .insert(ingest.instrument.as_str().to_owned(), quote);
        } else if let Some(series) = self.series_cache.get(&key)
            && let Some(q) = quote_from_series(series)
        {
            self.quotes.insert(ingest.instrument.as_str().to_owned(), q);
        }
        if !ingest.live_trades.is_empty() && !was_ws_live {
            self.recent_trades
                .insert(ingest.instrument.as_str().to_owned(), ingest.live_trades);
        }
        if !was_ws_live {
            self.live_feed_source = ingest.source_label;
        }

        // Keep Strategy Backtester synchronized with live candles when the active series refreshes.
        if updated_series
            && self.last_backtest.as_ref().is_some_and(|bt| {
                bt.symbol == ingest.instrument && bt.timeframe == ingest.timeframe
            })
            && let Some(series) = self.series_cache.get(&key).cloned()
        {
            let run_token = format!("run-{:05}", self.next_run_seq);
            self.next_run_seq = self.next_run_seq.saturating_add(1);
            let cfg = BacktestConfig::default();
            let refreshed = if !self.workspace.pine_script_source.trim().is_empty() {
                run_pine_script(&series, &self.workspace.pine_script_source, &cfg, run_token)
            } else {
                run_ema_crossover(&series, &cfg, run_token)
            };
            if let Ok(bt) = refreshed {
                self.last_backtest = Some(bt);
            }
        }

        let fired = if let Some(series) = self.series_cache.get(&key) {
            self.alerts.evaluate_series(series)
        } else {
            Vec::new()
        };
        self.push_alert_toasts(&fired);

        let eval_price_ts = self
            .quotes
            .get(ingest.instrument.as_str())
            .map(|q| (q.last, q.timestamp_ms))
            .or_else(|| {
                self.series_cache
                    .get(&key)
                    .and_then(BarSeries::last)
                    .map(|b| (b.close, b.time_ms))
            });
        if let Some((live_px, ts)) = eval_price_ts {
            let fills =
                self.router
                    .evaluate_live_price(&self.liquidity, &ingest.instrument, live_px, ts);
            self.push_recent_fills(&fills);
        }

        fired
    }

    /// Ingests a single live WebSocket kline/bar update, refreshes quotes & alerts,
    /// and evaluates resting orders and position SL/TP brackets at `bar.close`.
    pub fn ingest_ws_bar(
        &mut self,
        instrument: &InstrumentId,
        timeframe: Timeframe,
        bar: Bar,
    ) -> (Vec<AlertEvent>, Vec<ExecutionReceipt>) {
        let key = (instrument.as_str().to_owned(), timeframe.seconds);
        let was_offline = self.is_offline_feed();
        {
            let series = self
                .series_cache
                .entry(key.clone())
                .or_insert_with(|| BarSeries::new(instrument.clone(), timeframe));
            if series.push(bar).is_err() && was_offline {
                let mut fresh = BarSeries::new(instrument.clone(), timeframe);
                let _ = fresh.push(bar);
                *series = fresh;
            }
        }

        if let Some(q) = self.quotes.get_mut(instrument.as_str()) {
            let half_spread = (q.ask - q.bid).abs().max(bar.close * 0.0001) * 0.5;
            q.last = bar.close;
            if let Ok(nbbo) = self.liquidity.nbbo(instrument)
                && bar.close > 0.0
                && (nbbo.mid_price - bar.close).abs() / bar.close <= 0.01
            {
                q.bid = nbbo.best_bid;
                q.ask = nbbo.best_ask;
            } else {
                q.bid = (bar.close - half_spread).max(0.0);
                q.ask = bar.close + half_spread;
            }
            q.timestamp_ms = bar.time_ms;
        } else if let Some(series) = self.series_cache.get(&key)
            && let Some(q) = quote_from_series(series)
        {
            self.quotes.insert(instrument.as_str().to_owned(), q);
        }

        if was_offline {
            self.live_feed_source = "Live · WebSocket Stream".to_owned();
        }

        let fired = if let Some(series) = self.series_cache.get(&key) {
            self.alerts.evaluate_series(series)
        } else {
            Vec::new()
        };
        self.push_alert_toasts(&fired);

        let fills =
            self.router
                .evaluate_live_price(&self.liquidity, instrument, bar.close, bar.time_ms);
        self.push_recent_fills(&fills);
        (fired, fills)
    }

    /// Ingests a live WebSocket trade print, caps tape to 60 prints per instrument,
    /// updates the quote `last` price, and evaluates resting orders / SL-TP brackets.
    pub fn ingest_ws_trade(&mut self, instrument: &InstrumentId, trade_val: Value) {
        let price = trade_val.get("price").and_then(Value::as_f64);
        let ts = trade_val
            .get("timestamp_ms")
            .or_else(|| trade_val.get("time_ms"))
            .or_else(|| trade_val.get("ts"))
            .and_then(Value::as_i64)
            .unwrap_or(self.sim_clock_ms);

        let tape = self
            .recent_trades
            .entry(instrument.as_str().to_owned())
            .or_default();
        tape.push(trade_val);
        if tape.len() > 60 {
            let overflow = tape.len().saturating_sub(60);
            tape.drain(0..overflow);
        }

        if self.is_offline_feed() {
            self.live_feed_source = "Live · WebSocket Stream".to_owned();
        }

        if let Some(px) = price
            && px.is_finite()
            && px > 0.0
        {
            if let Some(q) = self.quotes.get_mut(instrument.as_str()) {
                q.last = px;
                q.timestamp_ms = ts;
            } else {
                let spread = px * 0.0002;
                self.quotes.insert(
                    instrument.as_str().to_owned(),
                    QuoteTick {
                        id: instrument.clone(),
                        last: px,
                        bid: px - spread * 0.5,
                        ask: px + spread * 0.5,
                        change_pct: 0.0,
                        volume_24h: 0.0,
                        timestamp_ms: ts,
                    },
                );
            }
            let fills = self
                .router
                .evaluate_live_price(&self.liquidity, instrument, px, ts);
            self.push_recent_fills(&fills);
        }
    }

    /// Upserts secondary live exchange books (OKX, Bybit, Kraken) without clearing
    /// Binance's real-time 100ms WebSocket order book.
    pub fn ingest_ws_secondary_books(&mut self, books: Vec<VenueBook>) {
        for book in books {
            let inst_key = book.instrument.as_str().to_owned();
            if self.is_offline_feed() || !self.live_depth_instruments.contains(&inst_key) {
                self.liquidity.clear_instrument(&book.instrument);
                self.live_depth_instruments.insert(inst_key);
            }
            self.liquidity.upsert_book(book);
        }
    }

    /// Low-latency 0ms `@bookTicker` ingestion: updates Binance top-of-book & quote NBBO in O(1).
    pub fn ingest_ws_book_ticker(
        &mut self,
        instrument: &InstrumentId,
        best_bid: f64,
        best_bid_qty: f64,
        best_ask: f64,
        best_ask_qty: f64,
        timestamp_ms: i64,
    ) {
        if !best_bid.is_finite()
            || !best_ask.is_finite()
            || best_bid <= 0.0
            || best_ask <= 0.0
            || best_ask < best_bid
        {
            return;
        }
        let inst_key = instrument.as_str().to_owned();
        if self.is_offline_feed() || !self.live_depth_instruments.contains(&inst_key) {
            self.liquidity.clear_instrument(instrument);
            self.live_depth_instruments.insert(inst_key.clone());
        }
        if self.is_offline_feed() {
            self.live_feed_source = "WS · Binance".to_owned();
        }
        if let (Ok(bid_lvl), Ok(ask_lvl)) = (
            PriceLevel::new(best_bid, best_bid_qty.max(1e-6)),
            PriceLevel::new(best_ask, best_ask_qty.max(1e-6)),
        ) {
            self.liquidity
                .update_top_of_book(instrument, "binance", bid_lvl, ask_lvl, timestamp_ms);
        }
        if let Some(q) = self.quotes.get_mut(instrument.as_str()) {
            if let Ok(nbbo) = self.liquidity.nbbo(instrument) {
                q.bid = nbbo.best_bid;
                q.ask = nbbo.best_ask;
            } else {
                q.bid = best_bid;
                q.ask = best_ask;
            }
            q.timestamp_ms = q.timestamp_ms.max(timestamp_ms);
        } else {
            let mid = (best_bid + best_ask) * 0.5;
            self.quotes.insert(
                inst_key,
                QuoteTick {
                    id: instrument.clone(),
                    last: mid,
                    bid: best_bid,
                    ask: best_ask,
                    change_pct: 0.0,
                    volume_24h: 0.0,
                    timestamp_ms,
                },
            );
        }
    }

    /// Low-latency coalesced trade-batch ingestion:
    /// - Immediately updates the live forming candle (close, high, low, volume, & bar rollover!)
    ///   so the chart moves tick-by-tick at 60 FPS instead of freezing 1–2s between `@kline_` pushes.
    /// - Appends newest tape prints cleanly (capped at 60) without wasteful JSON re-parsing.
    /// - Evaluates real-time alerts and resting/bracket orders at the live execution price.
    pub fn ingest_ws_trade_batch(
        &mut self,
        instrument: &InstrumentId,
        timeframe: Timeframe,
        trades: &[LiveTradeTick],
        summary: Option<&TradeBatchSummary>,
        record_tape: bool,
    ) -> (Vec<AlertEvent>, Vec<ExecutionReceipt>) {
        if record_tape && !trades.is_empty() {
            let tape = self
                .recent_trades
                .entry(instrument.as_str().to_owned())
                .or_default();
            for t in trades {
                tape.push(json!({
                    "id": t.id,
                    "price": t.price,
                    "quantity": t.quantity,
                    "is_buyer_maker": t.is_buyer_maker,
                    "timestamp_ms": t.timestamp_ms,
                    "venue": t.venue,
                }));
            }
            if tape.len() > 60 {
                let overflow = tape.len().saturating_sub(60);
                tape.drain(0..overflow);
            }
        }

        let Some(sum) = summary else {
            return (Vec::new(), Vec::new());
        };
        if !sum.close.is_finite() || sum.close <= 0.0 {
            return (Vec::new(), Vec::new());
        }

        if self.is_offline_feed() {
            self.live_feed_source = "WS · Binance".to_owned();
        }

        // 1. Update live forming candlestick in-place (tick-by-tick real-time chart motion!)
        let key = (instrument.as_str().to_owned(), timeframe.seconds);
        let tf_ms = i64::from(timeframe.seconds).saturating_mul(1_000).max(1_000);
        let mut candle_updated = false;
        if let Some(series) = self.series_cache.get_mut(&key)
            && let Some(last) = series.last()
        {
            let bucket_ms = (sum.last_timestamp_ms / tf_ms) * tf_ms;
            if bucket_ms > last.time_ms && bucket_ms - last.time_ms <= tf_ms.saturating_mul(4) {
                // Seamless rollover into the next live timeframe candle!
                let open = last.close;
                let hi = open.max(sum.high).max(sum.close);
                let lo = open.min(sum.low).min(sum.close);
                if let Ok(next_bar) =
                    Bar::new(bucket_ms, open, hi, lo, sum.close, sum.total_volume.max(0.0))
                {
                    let _ = series.push(next_bar);
                    candle_updated = true;
                }
            } else if bucket_ms >= last.time_ms.saturating_sub(tf_ms) {
                // In-place update of the active forming candle
                let hi = last.high.max(sum.high).max(sum.close);
                let lo = last.low.min(sum.low).min(sum.close);
                let vol = (last.volume + sum.total_volume.max(0.0)).max(0.0);
                if let Ok(updated) = Bar::new(last.time_ms, last.open, hi, lo, sum.close, vol) {
                    let _ = series.push(updated);
                    candle_updated = true;
                }
            }
        }

        // 2. Refresh quote last price immediately
        if let Some(q) = self.quotes.get_mut(instrument.as_str()) {
            q.last = sum.close;
            q.timestamp_ms = q.timestamp_ms.max(sum.last_timestamp_ms);
        } else {
            let spread = sum.close * 0.0002;
            self.quotes.insert(
                instrument.as_str().to_owned(),
                QuoteTick {
                    id: instrument.clone(),
                    last: sum.close,
                    bid: sum.close - spread * 0.5,
                    ask: sum.close + spread * 0.5,
                    change_pct: 0.0,
                    volume_24h: 0.0,
                    timestamp_ms: sum.last_timestamp_ms,
                },
            );
        }

        // 3. Evaluate real-time alerts & resting/bracket execution at the exact trade price
        let fired = if candle_updated
            && !self.alerts.rules.is_empty()
            && let Some(series) = self.series_cache.get(&key)
        {
            let evs = self.alerts.evaluate_series(series);
            self.push_alert_toasts(&evs);
            evs
        } else {
            Vec::new()
        };
        let fills = self.router.evaluate_live_price(
            &self.liquidity,
            instrument,
            sum.close,
            sum.last_timestamp_ms,
        );
        self.push_recent_fills(&fills);
        (fired, fills)
    }

    /// Upserts a live WebSocket L2 orderbook snapshot into the liquidity aggregator,
    /// clearing stale offline synthetic books for the instrument on first live update.
    pub fn ingest_ws_depth(&mut self, book: galer_liquidity::VenueBook) {
        let inst = book.instrument.clone();
        let inst_key = inst.as_str().to_owned();
        if self.is_offline_feed() || !self.live_depth_instruments.contains(&inst_key) {
            self.liquidity.clear_instrument(&inst);
            self.live_depth_instruments.insert(inst_key);
        }
        if self.is_offline_feed() {
            self.live_feed_source = "Live · WebSocket Stream".to_owned();
        }
        self.liquidity.upsert_book(book);
        if let Ok(nbbo) = self.liquidity.nbbo(&inst)
            && let Some(q) = self.quotes.get_mut(inst.as_str())
        {
            q.bid = nbbo.best_bid;
            q.ask = nbbo.best_ask;
        }
    }

    /// Convenience bridge ingesting a [`LiveVenueFeedSnapshot`] fetched directly from public exchanges.
    pub fn ingest_live_snapshot(&mut self, snap: LiveVenueFeedSnapshot) -> Vec<AlertEvent> {
        let had_live_books = !snap.books.is_empty();
        let sym = snap.instrument.clone();
        let live_trades: Vec<Value> = snap
            .trades
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect();
        let live_last = snap
            .quote
            .as_ref()
            .map(|q| q.last)
            .or_else(|| snap.series.as_ref().and_then(|s| s.last()).map(|b| b.close));
        let live_ts = snap
            .quote
            .as_ref()
            .map(|q| q.timestamp_ms)
            .or_else(|| snap.series.as_ref().and_then(|s| s.last()).map(|b| b.time_ms))
            .unwrap_or(self.sim_clock_ms);

        let fired = self.ingest_live_feed(LiveFeedIngest {
            instrument: snap.instrument,
            timeframe: snap.timeframe,
            series: snap.series,
            books: snap.books,
            quote: snap.quote,
            live_trades,
            source_label: snap.source_label,
        });
        // For TradFi instruments (stocks/FX/commodities) without public L2 depth feeds,
        // keep multi-venue liquidity anchored to the real live Yahoo Finance price.
        if !had_live_books
            && let Some(px) = live_last
            && px.is_finite()
            && px > 0.0
        {
            let _ = seed_multi_venue_liquidity(&mut self.liquidity, &sym, px, live_ts);
        }
        fired
    }

    /// Unified engine command dispatcher shared by GPUI, REST/WS server, CLI, and MCP.
    pub fn dispatch(&mut self, command_id: &str, payload: Value) -> GalerResult<Value> {
        let spec = commands::find_command(command_id)
            .ok_or_else(|| GalerError::CommandUnknown(command_id.to_owned()))?;
        self.record_log(spec.id);

        match spec.id {
            "chart:setSymbol" => {
                let raw_sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'symbol'".to_owned()))?;
                let sym = InstrumentId::new(raw_sym)?;
                let tf_opt = payload
                    .get("timeframe")
                    .and_then(Value::as_str)
                    .map(Timeframe::parse)
                    .transpose()?;
                self.push_undo();
                let sync_symbol = self.workspace.layout_sync.symbol;
                let sync_interval = self.workspace.layout_sync.interval;
                let mut pairs_to_ensure: Vec<(InstrumentId, Timeframe)> = Vec::new();
                let tf = if sync_symbol {
                    let mut active_tf = Timeframe::M15;
                    if let Some(tab) = self.workspace.active_tab_mut() {
                        let active_idx = tab.active_cell;
                        let cell_len = tab.cells.len();
                        for (idx, cell) in tab.cells.iter_mut().enumerate() {
                            cell.symbol = sym.clone();
                            if let Some(t) = tf_opt {
                                cell.timeframe = t;
                            }
                            cell.goto_range_ms = None;
                            if idx == active_idx || (idx == 0 && active_idx >= cell_len) {
                                active_tf = cell.timeframe;
                            }
                            pairs_to_ensure.push((cell.symbol.clone(), cell.timeframe));
                        }
                    }
                    active_tf
                } else {
                    let active_tf = if let Some(cell) = self.workspace.active_cell_mut() {
                        cell.symbol = sym.clone();
                        if let Some(t) = tf_opt {
                            cell.timeframe = t;
                        }
                        cell.goto_range_ms = None;
                        cell.timeframe
                    } else {
                        Timeframe::M15
                    };
                    pairs_to_ensure.push((sym.clone(), active_tf));
                    if let Some(t) = tf_opt
                        && sync_interval
                        && let Some(tab) = self.workspace.active_tab_mut()
                    {
                        for cell in &mut tab.cells {
                            cell.timeframe = t;
                            pairs_to_ensure.push((cell.symbol.clone(), t));
                        }
                    }
                    active_tf
                };
                if let Some(tab) = self.workspace.active_tab_mut() {
                    tab.title = format!("{} · {}", sym.symbol_part(), tf.label());
                }
                for (s, t) in pairs_to_ensure {
                    let _ = self.ensure_series(&s, t)?;
                }
                Ok(json!({ "ok": true, "symbol": sym.as_str(), "timeframe": tf.label() }))
            }
            "chart:setTimeframe" => {
                let raw_tf = payload
                    .get("timeframe")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'timeframe'".to_owned()))?;
                let tf = Timeframe::parse(raw_tf)?;
                self.push_undo();
                let sync_interval = self.workspace.layout_sync.interval;
                let mut syms_to_ensure: Vec<InstrumentId> = Vec::new();
                let sym = if sync_interval {
                    let active_sym = self
                        .active_symbol()
                        .ok_or_else(|| GalerError::NotFound("no active cell".to_owned()))?;
                    if let Some(tab) = self.workspace.active_tab_mut() {
                        for cell in &mut tab.cells {
                            cell.timeframe = tf;
                            syms_to_ensure.push(cell.symbol.clone());
                        }
                    }
                    active_sym
                } else if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.timeframe = tf;
                    syms_to_ensure.push(cell.symbol.clone());
                    cell.symbol.clone()
                } else {
                    return Err(GalerError::NotFound("no active cell".to_owned()));
                };
                if let Some(tab) = self.workspace.active_tab_mut() {
                    tab.title = format!("{} · {}", sym.symbol_part(), tf.label());
                }
                for s in syms_to_ensure {
                    let _ = self.ensure_series(&s, tf)?;
                }
                Ok(json!({ "ok": true, "timeframe": tf.label() }))
            }
            "chart:goTo" => {
                let from_ms = payload
                    .get("fromMs")
                    .and_then(Value::as_i64)
                    .unwrap_or(self.sim_clock_ms.saturating_sub(86_400_000));
                let to_ms = payload
                    .get("toMs")
                    .and_then(Value::as_i64)
                    .unwrap_or(self.sim_clock_ms);
                let mark_time = payload.get("markTime").and_then(Value::as_i64);
                let mark_label = payload
                    .get("markLabel")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let opt_sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?;
                self.push_undo();
                let sync_time =
                    self.workspace.layout_sync.time || self.workspace.layout_sync.date_range;
                let sync_symbol = self.workspace.layout_sync.symbol;
                let mut pairs_to_ensure: Vec<(InstrumentId, Timeframe)> = Vec::new();
                if let Some(cell) = self.workspace.active_cell_mut() {
                    if let Some(ref s) = opt_sym {
                        cell.symbol = s.clone();
                        pairs_to_ensure.push((s.clone(), cell.timeframe));
                    }
                    cell.goto_range_ms = Some((from_ms, to_ms));
                    cell.mark_time_ms = mark_time;
                    cell.mark_label = mark_label;
                }
                if (sync_time || (sync_symbol && opt_sym.is_some()))
                    && let Some(tab) = self.workspace.active_tab_mut()
                {
                    for cell in &mut tab.cells {
                        if sync_symbol
                            && let Some(ref s) = opt_sym
                        {
                            cell.symbol = s.clone();
                            pairs_to_ensure.push((s.clone(), cell.timeframe));
                        }
                        if sync_time {
                            cell.goto_range_ms = Some((from_ms, to_ms));
                        }
                    }
                }
                for (s, t) in pairs_to_ensure {
                    let _ = self.ensure_series(&s, t)?;
                }
                Ok(json!({ "ok": true, "fromMs": from_ms, "toMs": to_ms }))
            }
            "chart:zoom" => {
                let delta = payload.get("delta").and_then(Value::as_i64).unwrap_or(-16);
                let sync_time =
                    self.workspace.layout_sync.time || self.workspace.layout_sync.date_range;
                let visible = if let Some(cell) = self.workspace.active_cell_mut() {
                    let next = (cell.visible_bars as i64).saturating_add(delta).clamp(20, 400);
                    cell.visible_bars = next as usize;
                    cell.visible_bars
                } else {
                    120
                };
                if sync_time
                    && let Some(tab) = self.workspace.active_tab_mut()
                {
                    for cell in &mut tab.cells {
                        cell.visible_bars = visible;
                    }
                }
                Ok(json!({ "ok": true, "visibleBars": visible }))
            }
            "chart:pan" => {
                let delta = payload
                    .get("delta")
                    .or_else(|| payload.get("bars"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let sync_time =
                    self.workspace.layout_sync.time || self.workspace.layout_sync.date_range;
                let offset = if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.right_offset = cell
                        .right_offset
                        .saturating_add(delta as i32)
                        .clamp(-400, 120);
                    cell.right_offset
                } else {
                    0
                };
                if sync_time
                    && let Some(tab) = self.workspace.active_tab_mut()
                {
                    for cell in &mut tab.cells {
                        cell.right_offset = offset;
                    }
                }
                Ok(json!({ "ok": true, "rightOffset": offset }))
            }
            "chart:setLayout" => {
                let raw = payload
                    .get("layout")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'layout'".to_owned()))?;
                let layout = GridLayout::parse(raw)?;
                self.push_undo();
                let mut pairs_to_ensure: Vec<(InstrumentId, Timeframe)> = Vec::new();
                if let Some(tab) = self.workspace.active_tab_mut() {
                    tab.set_layout(layout);
                    for cell in &tab.cells {
                        pairs_to_ensure.push((cell.symbol.clone(), cell.timeframe));
                    }
                }
                for (s, t) in pairs_to_ensure {
                    let _ = self.ensure_series(&s, t)?;
                }
                Ok(json!({ "ok": true, "layout": layout.id(), "cells": layout.cell_count() }))
            }
            "chart:setPriceStyle" => {
                let raw = payload
                    .get("style")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'style'".to_owned()))?;
                let style = PriceStyle::parse(raw)?;
                self.push_undo();
                if self.workspace.layout_sync.style {
                    if let Some(tab) = self.workspace.active_tab_mut() {
                        for cell in &mut tab.cells {
                            cell.price_style = style;
                        }
                    }
                } else if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.price_style = style;
                }
                Ok(json!({ "ok": true, "style": style.id() }))
            }
            "chart:priceStyles" => {
                let current = self
                    .workspace
                    .active_cell()
                    .map_or(PriceStyle::Candles, |c| c.price_style);
                let styles: Vec<Value> = PriceStyle::ALL
                    .iter()
                    .map(|s| json!({ "id": s.id(), "label": s.label() }))
                    .collect();
                Ok(json!({ "styles": styles, "current": current.id() }))
            }
            "chart:snapshot" => {
                let sym = self
                    .active_symbol()
                    .map(|s| s.as_str().to_owned())
                    .unwrap_or_default();
                let tf = self.active_timeframe().label();
                Ok(json!({
                    "ok": true,
                    "symbol": sym,
                    "timeframe": tf,
                    "revision": self.workspace.revision,
                }))
            }
            "chart:undo" => {
                if let Some(prev) = self.undo_stack.pop() {
                    self.redo_stack.push(HistorySnapshot {
                        workspace: self.workspace.clone(),
                        drawings: self.drawings.clone(),
                    });
                    self.workspace = prev.workspace;
                    self.drawings = prev.drawings;
                }
                Ok(json!({ "canUndo": self.can_undo(), "canRedo": self.can_redo() }))
            }
            "chart:redo" => {
                if let Some(next) = self.redo_stack.pop() {
                    self.undo_stack.push(HistorySnapshot {
                        workspace: self.workspace.clone(),
                        drawings: self.drawings.clone(),
                    });
                    self.workspace = next.workspace;
                    self.drawings = next.drawings;
                }
                Ok(json!({ "canUndo": self.can_undo(), "canRedo": self.can_redo() }))
            }
            "chart:actions" => {
                let actions: Vec<Value> = commands::all_commands()
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "category": c.category,
                            "label": c.label,
                            "shortcut": c.shortcut,
                            "undoable": c.undoable,
                        })
                    })
                    .collect();
                Ok(json!({ "actions": actions }))
            }
            "chart:shortcuts" => {
                let bindings: Vec<Value> = commands::all_commands()
                    .iter()
                    .filter_map(|c| {
                        c.shortcut.map(|key| {
                            json!({
                                "id": c.id,
                                "label": c.label,
                                "category": c.category,
                                "keys": [key],
                                "display": key,
                            })
                        })
                    })
                    .collect();
                Ok(json!({ "bindings": bindings }))
            }
            "chart:openSettings" => {
                let section = payload
                    .get("section")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.active_settings_section = section.clone().or_else(|| Some("general".to_owned()));
                Ok(json!({ "ok": true, "section": self.active_settings_section }))
            }
            "chart:addLibraryIndicator" => {
                let slug = payload
                    .get("slug")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'slug'".to_owned()))?;
                if !library_catalog().iter().any(|m| m.slug == slug) {
                    return Err(GalerError::NotFound(format!("unknown indicator: {slug}")));
                }
                self.push_undo();
                if let Some(cell) = self.workspace.active_cell_mut()
                    && !cell.indicators.iter().any(|s| s == slug) {
                        cell.indicators.push(slug.to_owned());
                    }
                Ok(json!({ "ok": true, "slug": slug }))
            }
            "chart:removeIndicator" => {
                let slug = payload
                    .get("slug")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'slug'".to_owned()))?;
                self.push_undo();
                if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.indicators.retain(|s| s != slug);
                }
                Ok(json!({ "ok": true, "slug": slug }))
            }
            "chart:drawingTools" => {
                let tools: Vec<Value> = drawing_catalog()
                    .into_iter()
                    .map(|t| {
                        let fav = self.workspace.favorite_tools.iter().any(|f| f == &t.id);
                        json!({
                            "type": t.id,
                            "label": t.label,
                            "group": t.group,
                            "glyph": t.short_glyph,
                            "favorite": fav,
                        })
                    })
                    .collect();
                Ok(json!({
                    "tools": tools,
                    "armed": self.workspace.armed_tool,
                    "snap": self.workspace.snap,
                    "stay": self.workspace.stay_in_drawing,
                    "mode": self.workspace.drawing_mode,
                    "favoritesBar": self.workspace.settings.favorites_bar,
                }))
            }
            "chart:setTool" => {
                let tool = payload
                    .get("type")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.push_undo();
                self.workspace.armed_tool = tool.clone();
                if tool.is_some() {
                    self.workspace.drawing_mode = None;
                }
                Ok(json!({ "ok": true, "armed": tool }))
            }
            "chart:setFavorite" => {
                let tool = payload
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'type'".to_owned()))?;
                let on = payload.get("on").and_then(Value::as_bool).unwrap_or(true);
                self.push_undo();
                if on {
                    if !self.workspace.favorite_tools.iter().any(|t| t == tool) {
                        self.workspace.favorite_tools.push(tool.to_owned());
                    }
                } else {
                    self.workspace.favorite_tools.retain(|t| t != tool);
                }
                Ok(json!({ "ok": true, "favorites": self.workspace.favorite_tools }))
            }
            "chart:setFavoritesBar" => {
                let on = payload.get("on").and_then(Value::as_bool).unwrap_or(true);
                self.push_undo();
                self.workspace.settings.favorites_bar = on;
                Ok(json!({ "ok": true, "favoritesBar": on }))
            }
            "chart:setSnap" => {
                let mode_str = payload.get("mode").and_then(Value::as_str).unwrap_or("off");
                let mode = match mode_str {
                    "off" => SnapMode::Off,
                    "weak" => SnapMode::Weak,
                    "strong" => SnapMode::Strong,
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "invalid snap mode: {other}"
                        )));
                    }
                };
                self.push_undo();
                self.workspace.snap = mode;
                Ok(json!({ "ok": true, "snap": mode }))
            }
            "chart:setStay" => {
                let on = payload.get("on").and_then(Value::as_bool).unwrap_or(false);
                self.push_undo();
                self.workspace.stay_in_drawing = on;
                Ok(json!({ "ok": true, "stay": on }))
            }
            "chart:setMode" => {
                let mode = match payload.get("mode").and_then(Value::as_str) {
                    None => None,
                    Some("measure") => Some(DrawingMode::Measure),
                    Some("eraser") => Some(DrawingMode::Eraser),
                    Some("capture") => Some(DrawingMode::Capture),
                    Some(other) => {
                        return Err(GalerError::InvalidPayload(format!(
                            "invalid drawing mode: {other}"
                        )));
                    }
                };
                self.push_undo();
                self.workspace.drawing_mode = mode;
                if mode.is_some() {
                    self.workspace.armed_tool = None;
                }
                Ok(json!({ "ok": true, "mode": mode }))
            }
            "chart:addDrawing" => {
                let tool_id = payload
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("hline");
                let kind = DrawingKind::from_tool_id(tool_id)
                    .ok_or_else(|| GalerError::InvalidPayload(format!("unknown tool: {tool_id}")))?;
                let sym = self
                    .active_symbol()
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let pts_val = payload
                    .get("points")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut points = Vec::new();
                for p in pts_val {
                    let t = p
                        .get("time_ms")
                        .and_then(Value::as_i64)
                        .unwrap_or(self.sim_clock_ms);
                    let px = p.get("price").and_then(Value::as_f64).unwrap_or(0.0);
                    if px > 0.0 {
                        points.push(ChartPoint {
                            time_ms: t,
                            price: px,
                        });
                    }
                }
                if points.is_empty()
                    && let Some(q) = self.quotes.get(sym.as_str()) {
                        points.push(ChartPoint {
                            time_ms: q.timestamp_ms,
                            price: q.last,
                        });
                    }
                let label = payload
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let color = payload
                    .get("colorHex")
                    .and_then(Value::as_u64)
                    .map_or(0x00B6_D2F9, |c| c as u32);
                self.push_undo();
                let obj = self
                    .drawings
                    .add(sym.clone(), kind, points.clone(), label.clone(), color);
                if self.workspace.sync_drawings_all_charts {
                    let mut sibling_symbols: Vec<InstrumentId> = Vec::new();
                    if let Some(tab) = self.workspace.active_tab() {
                        for cell in &tab.cells {
                            if cell.symbol != sym && !sibling_symbols.contains(&cell.symbol) {
                                sibling_symbols.push(cell.symbol.clone());
                            }
                        }
                    }
                    for sibling in sibling_symbols {
                        let _ = self.drawings.add(
                            sibling,
                            kind,
                            points.clone(),
                            label.clone(),
                            color,
                        );
                    }
                }
                if !self.workspace.stay_in_drawing {
                    self.workspace.armed_tool = None;
                }
                Ok(serde_json::to_value(obj)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "chart:removeDrawing" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'id'".to_owned()))?;
                let target_meta = if self.workspace.sync_drawings_all_charts {
                    self.drawings
                        .objects
                        .iter()
                        .find(|o| o.id == id)
                        .map(|o| {
                            (
                                o.instrument.clone(),
                                o.kind,
                                o.points.clone(),
                                o.label.clone(),
                                o.color_hex,
                            )
                        })
                } else {
                    None
                };
                self.push_undo();
                let removed = self.drawings.remove(id);
                let mut mirrored_removed = 0_usize;
                if removed
                    && let Some((orig_sym, kind, points, label, color_hex)) = target_meta
                {
                    let mut sibling_symbols: Vec<InstrumentId> = Vec::new();
                    if let Some(tab) = self.workspace.active_tab() {
                        for cell in &tab.cells {
                            if cell.symbol != orig_sym && !sibling_symbols.contains(&cell.symbol) {
                                sibling_symbols.push(cell.symbol.clone());
                            }
                        }
                    }
                    let matching_ids: Vec<String> = self
                        .drawings
                        .objects
                        .iter()
                        .filter(|o| {
                            sibling_symbols.contains(&o.instrument)
                                && o.kind == kind
                                && o.points == points
                                && o.label == label
                                && o.color_hex == color_hex
                        })
                        .map(|o| o.id.clone())
                        .collect();
                    for mid in matching_ids {
                        if self.drawings.remove(&mid) {
                            mirrored_removed = mirrored_removed.saturating_add(1);
                        }
                    }
                }
                Ok(json!({ "ok": removed, "id": id, "mirroredRemoved": mirrored_removed }))
            }
            "workspace:open" => {
                let id = payload
                    .get("workspaceId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'workspaceId'".to_owned()))?;
                if !self.workspace.tabs.iter().any(|t| t.id == id) {
                    return Err(GalerError::NotFound(format!("workspace tab not found: {id}")));
                }
                self.push_undo();
                self.workspace.active_tab_id = id.to_owned();
                Ok(json!({ "ok": true, "workspaceId": id }))
            }
            "workspace:newTab" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .unwrap_or(InstrumentId::new("BINANCE:BTCUSDT")?);
                self.push_undo();
                let id = format!("ws-{}", self.workspace.tabs.len().saturating_add(1));
                let title = format!("{} · 15m", sym.symbol_part());
                self.workspace.tabs.push(WorkspaceTab::new(id.clone(), title, sym.clone()));
                self.workspace.active_tab_id = id.clone();
                let _ = self.ensure_series(&sym, Timeframe::M15)?;
                Ok(json!({ "ok": true, "workspaceId": id }))
            }
            "workspace:closeTab" => {
                let id = payload
                    .get("workspaceId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'workspaceId'".to_owned()))?;
                if self.workspace.tabs.len() <= 1 {
                    return Ok(json!({ "ok": false, "reason": "cannot close last tab" }));
                }
                self.push_undo();
                self.workspace.tabs.retain(|t| t.id != id);
                if self.workspace.active_tab_id == id
                    && let Some(first) = self.workspace.tabs.first() {
                        self.workspace.active_tab_id = first.id.clone();
                    }
                Ok(json!({ "ok": true, "activeTabId": self.workspace.active_tab_id }))
            }
            "theme:set" => {
                let mode = payload
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("dark");
                let scheme = match mode {
                    "dark" => ColorScheme::Dark,
                    "light" => ColorScheme::Light,
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "invalid theme mode: {other}"
                        )));
                    }
                };
                self.push_undo();
                self.workspace.settings.color_scheme = scheme;
                Ok(json!({ "ok": true, "mode": scheme }))
            }
            "view:set" => {
                let mode = match payload.get("mode").and_then(Value::as_str).unwrap_or("chart") {
                    "chart" => ViewMode::Chart,
                    "chat" => ViewMode::Chat,
                    other => {
                        return Err(GalerError::InvalidPayload(format!("invalid view: {other}")));
                    }
                };
                self.workspace.view_mode = mode;
                Ok(json!({ "ok": true, "mode": mode }))
            }
            "inspector:set" => {
                if let Some(open) = payload.get("open").and_then(Value::as_bool)
                    && !open
                {
                    self.workspace.right_dock_open = false;
                    return Ok(json!({ "ok": true, "open": false }));
                }
                let raw_tab = payload
                    .get("tab")
                    .and_then(Value::as_str)
                    .unwrap_or("orderbook");
                let tab = match raw_tab {
                    "watchlist" => InspectorTab::Watchlist,
                    "alerts" => InspectorTab::Alerts,
                    "trading" | "order-panel" | "liquidity" => InspectorTab::OrderPanel,
                    "orderbook" | "order-book" => InspectorTab::OrderBook,
                    "journal" => InspectorTab::Journal,
                    "pine" | "pine-editor" | "quant" => InspectorTab::PineEditor,
                    "objects" | "object-tree" => InspectorTab::ObjectTree,
                    "data" | "data-window" => InspectorTab::DataWindow,
                    "tables" => InspectorTab::Tables,
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "invalid inspector tab: {other}"
                        )));
                    }
                };
                let toggle = payload.get("toggle").and_then(Value::as_bool).unwrap_or(false);
                if toggle && self.workspace.right_dock_open && self.workspace.inspector_tab == tab {
                    self.workspace.right_dock_open = false;
                } else {
                    self.workspace.inspector_tab = tab;
                    self.workspace.right_dock_open = true;
                }
                Ok(json!({
                    "ok": true,
                    "tab": self.workspace.inspector_tab,
                    "open": self.workspace.right_dock_open
                }))
            }
            "quant:toggle" => {
                let next = payload
                    .get("open")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.workspace.quant_chat_open);
                self.workspace.quant_chat_open = next;
                Ok(json!({ "ok": true, "open": next }))
            }
            "chart:setRange" => {
                let range = payload
                    .get("range")
                    .and_then(Value::as_str)
                    .unwrap_or("7D")
                    .to_uppercase();
                let bars = match range.as_str() {
                    "1D" => 48,
                    "7D" => 96,
                    "1M" => 130,
                    "3M" => 165,
                    "6M" => 190,
                    "YTD" => 205,
                    "1Y" => 220,
                    "5Y" | "ALL" => 240,
                    _ => 120,
                };
                let sync_time =
                    self.workspace.layout_sync.time || self.workspace.layout_sync.date_range;
                self.workspace.active_range = range.clone();
                if sync_time {
                    if let Some(tab) = self.workspace.active_tab_mut() {
                        for cell in &mut tab.cells {
                            cell.visible_bars = bars;
                        }
                    }
                } else if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.visible_bars = bars;
                }
                Ok(json!({ "ok": true, "range": range, "visibleBars": bars }))
            }
            "orderbook:subtab" => {
                let sub = match payload.get("subtab").and_then(Value::as_str).unwrap_or("book") {
                    "book" => OrderBookSubTab::Book,
                    "dom" => OrderBookSubTab::Dom,
                    "trades" => OrderBookSubTab::Trades,
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "invalid orderbook subtab: {other}"
                        )));
                    }
                };
                self.workspace.orderbook_subtab = sub;
                Ok(json!({ "ok": true, "subtab": sub }))
            }
            "watchlist:filter" => {
                let f = match payload.get("filter").and_then(Value::as_str).unwrap_or("all") {
                    "all" => WatchlistFilter::All,
                    "gainers" => WatchlistFilter::Gainers,
                    "losers" => WatchlistFilter::Losers,
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "invalid watchlist filter: {other}"
                        )));
                    }
                };
                self.workspace.watchlist_filter = f;
                Ok(json!({ "ok": true, "filter": f }))
            }
            "drawings:toggleRail" => {
                self.workspace.drawing_rail_collapsed = !self.workspace.drawing_rail_collapsed;
                Ok(json!({ "ok": true, "collapsed": self.workspace.drawing_rail_collapsed }))
            }
            "bottom:set" => {
                if let Some(open) = payload.get("open").and_then(Value::as_bool) {
                    self.workspace.bottom_open = open;
                }
                if let Some(tab_str) = payload.get("tab").and_then(Value::as_str) {
                    self.workspace.bottom_tab = match tab_str {
                        "backtest" => BottomTab::Backtest,
                        "orders" => BottomTab::Orders,
                        "console" => BottomTab::Console,
                        other => {
                            return Err(GalerError::InvalidPayload(format!(
                                "invalid bottom tab: {other}"
                            )));
                        }
                    };
                    self.workspace.bottom_open = true;
                }
                Ok(json!({
                    "ok": true,
                    "open": self.workspace.bottom_open,
                    "tab": self.workspace.bottom_tab
                }))
            }
            "window:open" => {
                let win_id = format!("win-{}", self.detached_windows.len().saturating_add(1));
                self.detached_windows.push(win_id.clone());
                Ok(json!({ "ok": true, "windowId": win_id, "count": self.detached_windows.len() }))
            }
            "tabs:dragStart" => {
                let drag_id = payload
                    .get("dragId")
                    .and_then(Value::as_str)
                    .unwrap_or("drag-1")
                    .to_owned();
                let tab_id = payload
                    .get("tabId")
                    .and_then(Value::as_str)
                    .unwrap_or(&self.workspace.active_tab_id)
                    .to_owned();
                let title = payload
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Workspace")
                    .to_owned();
                self.active_tab_drag = Some(TabDragState {
                    drag_id,
                    tab_id,
                    title,
                });
                Ok(json!({ "tracking": true }))
            }
            "tabs:dragEnd" => {
                let intent = payload
                    .get("intent")
                    .and_then(Value::as_str)
                    .unwrap_or("drop");
                let target = match intent {
                    "detach" => "newWindow",
                    "drop" => "window",
                    _ => "self",
                };
                Ok(json!({ "target": target }))
            }
            "tabs:release" => {
                let moved = self.active_tab_drag.take().is_some();
                Ok(json!({ "moved": moved }))
            }
            "tray:openSymbol" => {
                let sym = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'id'".to_owned()))?;
                self.dispatch("chart:setSymbol", json!({ "symbol": sym }))
            }
            "tray:pin" => {
                let sym = InstrumentId::new(
                    payload
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| GalerError::InvalidPayload("missing 'id'".to_owned()))?,
                )?;
                let pinned = payload.get("pinned").and_then(Value::as_bool).unwrap_or(true);
                self.push_undo();
                if pinned {
                    if !self.workspace.settings.tray_pinned.contains(&sym) {
                        self.workspace.settings.tray_pinned.push(sym);
                    }
                } else {
                    self.workspace.settings.tray_pinned.retain(|s| s != &sym);
                }
                Ok(json!({ "ok": true, "pinnedCount": self.workspace.settings.tray_pinned.len() }))
            }
            "settings:set" => {
                let key = payload
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'key'".to_owned()))?;
                let val = payload
                    .get("value")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| GalerError::InvalidPayload("missing bool 'value'".to_owned()))?;
                self.push_undo();
                match key {
                    "openAtLogin" => self.workspace.settings.open_at_login = val,
                    "trayEnabled" => self.workspace.settings.tray_enabled = val,
                    "keepRunning" => self.workspace.settings.keep_running = val,
                    "depthOverlay" => self.workspace.settings.show_depth_overlay = val,
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "unknown setting key: {other}"
                        )));
                    }
                }
                Ok(json!({ "ok": true, "key": key, "value": val }))
            }
            "quant:backtest" => {
                let mut cfg = BacktestConfig::default();
                let explicit_ema = payload.get("fastPeriod").is_some()
                    || payload.get("slowPeriod").is_some()
                    || payload.get("engine").and_then(Value::as_str) == Some("ema");
                if let Some(f) = payload.get("fastPeriod").and_then(Value::as_u64) {
                    cfg.fast_period = f as usize;
                }
                if let Some(s) = payload.get("slowPeriod").and_then(Value::as_u64) {
                    cfg.slow_period = s as usize;
                }
                if let Some(cap) = payload.get("initialCapital").and_then(Value::as_f64) {
                    cfg.initial_capital = cap;
                }
                let series = self.active_series()?;
                let run_token = format!("run-{:05}", self.next_run_seq);
                self.next_run_seq = self.next_run_seq.saturating_add(1);
                let inline_pine = payload
                    .get("source")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let use_pine = inline_pine.is_some()
                    || payload.get("usePine").and_then(Value::as_bool) == Some(true)
                    || (!explicit_ema && !self.workspace.pine_script_source.trim().is_empty());
                let result = if use_pine {
                    let src = inline_pine.unwrap_or(self.workspace.pine_script_source.as_str());
                    run_pine_script(&series, src, &cfg, run_token)?
                } else {
                    run_ema_crossover(&series, &cfg, run_token)?
                };
                let value = serde_json::to_value(&result)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
                self.last_backtest = Some(result);
                Ok(value)
            }
            "quant:backtestTrades" => {
                let offset = payload.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                let limit = payload
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(50)
                    .clamp(1, 200) as usize;
                let Some(bt) = &self.last_backtest else {
                    return Ok(json!({ "trades": [], "total": 0 }));
                };
                let total = bt.trades.len();
                let slice: Vec<_> = bt
                    .trades
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .cloned()
                    .collect();
                Ok(json!({ "trades": slice, "total": total }))
            }
            "quant:saveStrategy" => {
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("EMA Crossover Alpha")
                    .to_owned();
                let id = format!("strat-{:04}", self.saved_strategies.len().saturating_add(1));
                let saved = SavedStrategy {
                    id: id.clone(),
                    name,
                    config: BacktestConfig::default(),
                    run_token: self.last_backtest.as_ref().map(|b| b.run_token.clone()),
                    net_profit: self.last_backtest.as_ref().map(|b| b.summary.net_profit),
                };
                self.saved_strategies.push(saved);
                Ok(json!({ "strategyId": id, "alreadySaved": false }))
            }
            "alerts:create" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let price = payload
                    .get("price")
                    .and_then(Value::as_f64)
                    .or_else(|| self.quotes.get(sym.as_str()).map(|q| q.last * 1.002))
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'price'".to_owned()))?;
                let cond_kind = payload
                    .get("condition")
                    .and_then(Value::as_str)
                    .unwrap_or("price-above");
                let condition = match cond_kind {
                    "price-above" => AlertCondition::PriceAbove(price),
                    "price-below" => AlertCondition::PriceBelow(price),
                    "crosses-up" => AlertCondition::CrossesUp(price),
                    "crosses-down" => AlertCondition::CrossesDown(price),
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "unknown alert condition: {other}"
                        )));
                    }
                };
                let title = payload
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{} @ {:.2}", sym.symbol_part(), price));
                let rule = self
                    .alerts
                    .add_rule(title, sym, self.active_timeframe(), condition, false);
                Ok(serde_json::to_value(rule)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "alerts:evaluate" => {
                let series = self.active_series()?;
                let fired: Vec<AlertEvent> = self.alerts.evaluate_series(&series);
                self.push_alert_toasts(&fired);
                Ok(json!({ "fired": fired, "totalEvents": self.alerts.events.len() }))
            }
            "liquidity:nbbo" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let nbbo = self.liquidity.nbbo(&sym)?;
                Ok(serde_json::to_value(nbbo)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "liquidity:depth" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let levels = payload
                    .get("levels")
                    .and_then(Value::as_u64)
                    .unwrap_or(12)
                    .clamp(1, 100) as usize;
                let depth = self.liquidity.consolidated_depth(&sym, levels)?;
                Ok(serde_json::to_value(depth)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "router:plan" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let side = match payload.get("side").and_then(Value::as_str).unwrap_or("buy") {
                    "buy" => Side::Buy,
                    "sell" => Side::Sell,
                    other => {
                        return Err(GalerError::InvalidPayload(format!("invalid side: {other}")));
                    }
                };
                let quantity = payload
                    .get("quantity")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.5);
                let plan = self
                    .router
                    .plan_order(&self.liquidity, &sym, side, quantity)?;
                self.cached_plans.insert(plan.plan_id.clone(), plan.clone());
                Ok(serde_json::to_value(plan)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "router:executePaper" => {
                let order_kind = match payload
                    .get("orderType")
                    .and_then(Value::as_str)
                    .unwrap_or("market")
                    .trim()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "" | "market" => OrderKind::Market,
                    "limit" => OrderKind::Limit,
                    "stop" => OrderKind::Stop,
                    other => {
                        return Err(GalerError::InvalidPayload(format!(
                            "invalid orderType: {other}"
                        )));
                    }
                };
                let stop_loss = payload
                    .get("stopLoss")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0);
                let take_profit = payload
                    .get("takeProfit")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0);

                if order_kind != OrderKind::Market {
                    let sym = payload
                        .get("symbol")
                        .and_then(Value::as_str)
                        .map(InstrumentId::new)
                        .transpose()?
                        .or_else(|| self.active_symbol())
                        .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                    let side = match payload
                        .get("side")
                        .and_then(Value::as_str)
                        .unwrap_or("buy")
                        .trim()
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "buy" => Side::Buy,
                        "sell" => Side::Sell,
                        other => {
                            return Err(GalerError::InvalidPayload(format!(
                                "invalid side: {other}"
                            )));
                        }
                    };
                    let qty = payload.get("quantity").and_then(Value::as_f64).unwrap_or(0.25);
                    let trigger_price = if let Some(lp_val) = payload
                        .get("limitPrice")
                        .or_else(|| payload.get("triggerPrice"))
                        .filter(|v| !v.is_null())
                    {
                        let lp = lp_val.as_f64().ok_or_else(|| {
                            GalerError::InvalidPayload("limitPrice must be a number".to_owned())
                        })?;
                        if !lp.is_finite() || lp <= 0.0 {
                            return Err(GalerError::InvalidPayload(
                                "limitPrice must be finite and > 0".to_owned(),
                            ));
                        }
                        lp
                    } else {
                        self.quotes
                            .get(sym.as_str())
                            .map(|q| q.last)
                            .or_else(|| self.liquidity.nbbo(&sym).ok().map(|n| n.mid_price))
                            .filter(|p| p.is_finite() && *p > 0.0)
                            .ok_or_else(|| {
                                GalerError::InvalidPayload(
                                    "missing 'limitPrice' and no current quote available".to_owned(),
                                )
                            })?
                    };
                    let pending = self.router.place_pending_order(OrderRequest {
                        instrument: sym,
                        side,
                        kind: order_kind,
                        quantity: qty,
                        trigger_price,
                        stop_loss,
                        take_profit,
                        timestamp_ms: self.sim_clock_ms,
                    })?;
                    return Ok(json!({
                        "status": "working",
                        "order": pending,
                    }));
                }

                let plan = if let Some(plan_id) = payload.get("planId").and_then(Value::as_str) {
                    self.cached_plans
                        .get(plan_id)
                        .cloned()
                        .ok_or_else(|| GalerError::NotFound(format!("plan not found: {plan_id}")))?
                } else {
                    let sym = payload
                        .get("symbol")
                        .and_then(Value::as_str)
                        .map(InstrumentId::new)
                        .transpose()?
                        .or_else(|| self.active_symbol())
                        .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                    let side = match payload
                        .get("side")
                        .and_then(Value::as_str)
                        .unwrap_or("buy")
                        .trim()
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "buy" => Side::Buy,
                        "sell" => Side::Sell,
                        other => {
                            return Err(GalerError::InvalidPayload(format!(
                                "invalid side: {other}"
                            )));
                        }
                    };
                    let qty = payload.get("quantity").and_then(Value::as_f64).unwrap_or(0.25);
                    self.router.plan_order(&self.liquidity, &sym, side, qty)?
                };
                let receipt = self.router.execute_paper_with_brackets(
                    &plan,
                    stop_loss,
                    take_profit,
                    self.sim_clock_ms,
                )?;
                self.push_recent_fills(std::slice::from_ref(&receipt));
                Ok(serde_json::to_value(receipt)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "router:positions" => Ok(json!({
                "positions": self.router.positions.values().collect::<Vec<_>>(),
                "pendingOrders": self.router.pending_orders,
                "receipts": self.router.receipts,
                "policy": self.router.policy,
            })),
            "router:cancelOrder" => {
                let order_id = payload
                    .get("orderId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'orderId'".to_owned()))?;
                let cancelled = self.router.cancel_order(order_id);
                Ok(json!({
                    "ok": cancelled,
                    "orderId": order_id,
                    "remainingPending": self.router.pending_orders.len(),
                }))
            }
            "router:closePosition" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let receipt = self.router.close_position_market(
                    &self.liquidity,
                    &sym,
                    self.sim_clock_ms,
                )?;
                self.push_recent_fills(std::slice::from_ref(&receipt));
                Ok(serde_json::to_value(receipt)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "trading:open" => {
                let tab = payload.get("tab").and_then(Value::as_str).unwrap_or("order");
                if tab == "positions" {
                    self.workspace.bottom_tab = BottomTab::Orders;
                    self.workspace.bottom_open = true;
                } else {
                    self.workspace.inspector_tab = InspectorTab::OrderPanel;
                    self.workspace.right_dock_open = true;
                }
                Ok(json!({ "ok": true, "tab": tab }))
            }
            "market:tick" => {
                self.tick_counter = self.tick_counter.saturating_add(1);
                self.sim_clock_ms = self.sim_clock_ms.saturating_add(15_000);
                let step = self.tick_counter as f64;
                let mut updated = 0_usize;

                let keys: Vec<(String, u32)> = self.series_cache.keys().cloned().collect();
                let mut eval_prices: BTreeMap<String, (InstrumentId, f64)> = BTreeMap::new();
                for key in keys {
                    if let Some(series) = self.series_cache.get_mut(&key)
                        && let Some(last) = series.last() {
                            let drift = ((step * 0.43 + (updated as f64)).sin()) * 0.0014;
                            let next_close = (last.close * (1.0 + drift)).max(0.01);
                            let next_high = last.high.max(next_close);
                            let next_low = last.low.min(next_close);
                            let bar = Bar::new(
                                last.time_ms,
                                last.open,
                                next_high,
                                next_low,
                                next_close,
                                last.volume + 5.0,
                            )?;
                            series.push(bar)?;
                            if let Some(q) = quote_from_series(series) {
                                let _ = seed_multi_venue_liquidity(
                                    &mut self.liquidity,
                                    &series.instrument,
                                    q.last,
                                    self.sim_clock_ms,
                                );
                                eval_prices.insert(
                                    series.instrument.as_str().to_owned(),
                                    (series.instrument.clone(), q.last),
                                );
                                self.quotes.insert(series.instrument.as_str().to_owned(), q);
                            }
                            updated = updated.saturating_add(1);
                        }
                }
                let mut executed_fills = 0_usize;
                for (_, (inst, px)) in eval_prices {
                    let fills = self.router.evaluate_live_price(
                        &self.liquidity,
                        &inst,
                        px,
                        self.sim_clock_ms,
                    );
                    executed_fills = executed_fills.saturating_add(fills.len());
                    self.push_recent_fills(&fills);
                }
                let active = self.active_series()?;
                let fired = self.alerts.evaluate_series(&active);
                self.push_alert_toasts(&fired);
                Ok(json!({
                    "ok": true,
                    "tick": self.tick_counter,
                    "updatedSeries": updated,
                    "firedAlerts": fired.len(),
                    "executedFills": executed_fills,
                }))
            }
            "market:syncLive" => {
                let tf = payload
                    .get("timeframe")
                    .and_then(Value::as_str)
                    .map(Timeframe::parse)
                    .transpose()?
                    .unwrap_or_else(|| self.active_timeframe());
                let sym_opt = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol());
                if payload.get("fetch").and_then(Value::as_bool) == Some(true)
                    && let Some(sym) = sym_opt.as_ref()
                {
                    let snap = fetch_live_instrument_snapshot(sym, tf, 240);
                    let _ = self.ingest_live_snapshot(snap);
                } else if let Some(sym) = sym_opt.as_ref() {
                    let _ = self.ensure_series(sym, tf)?;
                }
                if let Some(label) = payload
                    .get("sourceLabel")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.live_feed_source = label.to_owned();
                }
                if payload.get("clearToasts").and_then(Value::as_bool) == Some(true) {
                    self.fired_alert_toasts.clear();
                }
                let recent_trades_count: usize =
                    self.recent_trades.values().map(Vec::len).sum();
                Ok(json!({
                    "ok": true,
                    "liveFeedSource": self.live_feed_source,
                    "seriesCached": self.series_cache.len(),
                    "recentTradesCount": recent_trades_count,
                    "firedAlertToasts": self.fired_alert_toasts,
                }))
            }
            "diagnostics:collect" => Ok(json!({
                "app": "galer-rs",
                "version": env!("CARGO_PKG_VERSION"),
                "revision": self.workspace.revision,
                "tabs": self.workspace.tabs.len(),
                "seriesCached": self.series_cache.len(),
                "drawings": self.drawings.objects.len(),
                "alertRules": self.alerts.rules.len(),
                "alertEvents": self.alerts.events.len(),
                "firedAlertToasts": self.fired_alert_toasts.len(),
                "liveFeedSource": self.live_feed_source,
                "paperReceipts": self.router.receipts.len(),
                "registeredCommands": commands::all_commands().len(),
                "recentCommands": self.command_log.iter().rev().take(15).collect::<Vec<_>>(),
            })),
            "chart:addCompare" => {
                let sym_str = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'symbol'".to_owned()))?;
                let sym = InstrumentId::new(sym_str)?;
                let mode = match payload.get("mode").and_then(Value::as_str).unwrap_or("same-percent") {
                    "new-price-scale" => galer_types::CompareScaleMode::NewPriceScale,
                    "new-pane" => galer_types::CompareScaleMode::NewPane,
                    _ => galer_types::CompareScaleMode::SamePercent,
                };
                let palette_colors = [0xF59E0B_u32, 0xA855F7, 0xEC4899, 0x38C0FD, 0x22C55E];
                self.push_undo();
                let tf = self.active_timeframe();
                let _ = self.ensure_series(&sym, tf);
                if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.compares.retain(|c| c.symbol != sym);
                    let col = palette_colors
                        .get(cell.compares.len() % palette_colors.len())
                        .copied()
                        .unwrap_or(0xF59E0B);
                    cell.compares.push(galer_workspace::CompareSeries {
                        symbol: sym.clone(),
                        mode,
                        color_hex: col,
                    });
                }
                Ok(json!({ "ok": true, "symbol": sym.as_str(), "mode": mode }))
            }
            "chart:removeCompare" => {
                let sym_str = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.push_undo();
                if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.compares.retain(|c| c.symbol.as_str() != sym_str);
                }
                Ok(json!({ "ok": true, "removed": sym_str }))
            }
            "chart:setYZoom" => {
                let zoom = payload
                    .get("zoom")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .clamp(0.35, 3.5);
                if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.y_scale_zoom = zoom;
                }
                Ok(json!({ "ok": true, "zoom": zoom }))
            }
            "chart:toggleIndicatorVisibility" => {
                let slug = payload
                    .get("slug")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'slug'".to_owned()))?;
                let mut hidden = false;
                if let Some(cell) = self.workspace.active_cell_mut() {
                    if let Some(pos) = cell.hidden_indicators.iter().position(|s| s == slug) {
                        cell.hidden_indicators.remove(pos);
                    } else {
                        cell.hidden_indicators.push(slug.to_owned());
                        hidden = true;
                    }
                }
                Ok(json!({ "ok": true, "slug": slug, "hidden": hidden }))
            }
            "chart:toggleFavoriteTf" => {
                let tf_str = payload
                    .get("timeframe")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'timeframe'".to_owned()))?;
                let tf = Timeframe::parse(tf_str)?;
                let pinned = if let Some(pos) =
                    self.workspace.timeframe_favorites.iter().position(|t| *t == tf)
                {
                    self.workspace.timeframe_favorites.remove(pos);
                    false
                } else {
                    self.workspace.timeframe_favorites.push(tf);
                    self.workspace.timeframe_favorites.sort_by_key(|t| t.seconds);
                    true
                };
                Ok(json!({ "ok": true, "timeframe": tf.label(), "pinned": pinned }))
            }
            "chart:toggleFavoriteIndicator" => {
                let slug = payload
                    .get("slug")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'slug'".to_owned()))?;
                let fav = if let Some(pos) =
                    self.workspace.favorite_indicators.iter().position(|s| s == slug)
                {
                    self.workspace.favorite_indicators.remove(pos);
                    false
                } else {
                    self.workspace.favorite_indicators.push(slug.to_owned());
                    true
                };
                Ok(json!({ "ok": true, "slug": slug, "favorite": fav }))
            }
            "chart:saveTemplate" => {
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Custom Template")
                    .to_owned();
                let inds = self
                    .workspace
                    .active_cell()
                    .map(|c| c.indicators.clone())
                    .unwrap_or_default();
                self.push_undo();
                let id = format!("tpl-{:03}", self.workspace.indicator_templates.len().saturating_add(1));
                self.workspace.indicator_templates.push(galer_workspace::IndicatorTemplate {
                    id: id.clone(),
                    name: name.clone(),
                    indicators: inds,
                });
                Ok(json!({ "ok": true, "id": id, "name": name }))
            }
            "chart:applyTemplate" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'id'".to_owned()))?;
                let inds = self
                    .workspace
                    .indicator_templates
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.indicators.clone())
                    .ok_or_else(|| GalerError::NotFound(format!("template not found: {id}")))?;
                self.push_undo();
                if let Some(cell) = self.workspace.active_cell_mut() {
                    cell.indicators = inds.clone();
                    cell.hidden_indicators.clear();
                }
                Ok(json!({ "ok": true, "id": id, "indicators": inds }))
            }
            "chart:updateSettings" => {
                let key = payload
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'key'".to_owned()))?;
                let cs = &mut self.workspace.chart_settings;
                if let Some(b) = payload.get("value").and_then(Value::as_bool) {
                    match key {
                        "showWatermark" => cs.show_watermark = b,
                        "showSymbolName" => cs.show_symbol_name = b,
                        "showOhlc" => cs.show_ohlc = b,
                        "showBarChange" => cs.show_bar_change = b,
                        "showIndicatorTitles" => cs.show_indicator_titles = b,
                        "showGridV" => cs.show_grid_v = b,
                        "showGridH" => cs.show_grid_h = b,
                        "showLastPriceLine" => cs.show_last_price_line = b,
                        "showLastPriceLabel" => cs.show_last_price_label = b,
                        "showCountdown" => cs.show_countdown = b,
                        "showBidAsk" => cs.show_bid_ask = b,
                        "invertScale" => cs.invert_scale = b,
                        "syncDrawings" => self.workspace.sync_drawings_all_charts = b,
                        "quantOnRight" => self.workspace.quant_on_right = b,
                        other => {
                            return Err(GalerError::InvalidPayload(format!(
                                "unknown chart setting key: {other}"
                            )));
                        }
                    }
                } else if let Some(n) = payload.get("value").and_then(Value::as_u64) {
                    match key {
                        "rightMarginBars" => cs.right_margin_bars = (n as u32).clamp(0, 40),
                        "barsToFetch" => cs.bars_to_fetch = (n as u32).clamp(100, 5_000),
                        other => {
                            return Err(GalerError::InvalidPayload(format!(
                                "unknown numeric chart setting key: {other}"
                            )));
                        }
                    }
                }
                Ok(json!({ "ok": true, "key": key }))
            }
            "replay:control" => {
                let action = payload.get("action").and_then(Value::as_str).unwrap_or("toggle");
                let rp = &mut self.workspace.replay;
                match action {
                    "toggle" => {
                        rp.active = !rp.active;
                        if rp.active {
                            rp.playing = false;
                            rp.cut_bars_from_end = 45;
                        } else {
                            rp.playing = false;
                            rp.cut_bars_from_end = 0;
                        }
                    }
                    "play" => {
                        rp.active = true;
                        rp.playing = true;
                    }
                    "pause" => {
                        rp.playing = false;
                    }
                    "step" => {
                        rp.active = true;
                        let step = payload.get("bars").and_then(Value::as_u64).unwrap_or(1) as usize;
                        rp.cut_bars_from_end = rp.cut_bars_from_end.saturating_sub(step);
                        if rp.cut_bars_from_end == 0 {
                            rp.playing = false;
                        }
                    }
                    "cut" => {
                        rp.active = true;
                        rp.playing = false;
                        let cut = payload.get("cutBars").and_then(Value::as_u64).unwrap_or(60) as usize;
                        rp.cut_bars_from_end = cut.min(200);
                    }
                    "speed" => {
                        let spd = payload.get("speed").and_then(Value::as_u64).unwrap_or(1) as u32;
                        rp.speed_x = spd.clamp(1, 10);
                    }
                    "exit" => {
                        rp.active = false;
                        rp.playing = false;
                        rp.cut_bars_from_end = 0;
                    }
                    _ => {}
                }
                Ok(json!({
                    "ok": true,
                    "active": rp.active,
                    "playing": rp.playing,
                    "cutBarsFromEnd": rp.cut_bars_from_end,
                    "speed": rp.speed_x
                }))
            }
            "orderbook:config" => {
                let cfg = &mut self.workspace.orderbook_config;
                if let Some(v) = payload.get("venueFilter") {
                    cfg.venue_filter = v.as_str().filter(|s| !s.is_empty() && *s != "combined").map(str::to_owned);
                }
                if let Some(g) = payload.get("tickGroup").and_then(Value::as_f64) {
                    cfg.tick_group = g.clamp(0.0001, 500.0);
                }
                if let Some(q) = payload.get("sizeInQuote").and_then(Value::as_bool) {
                    cfg.size_in_quote = q;
                }
                if let Some(c) = payload.get("cumulativeBars").and_then(Value::as_bool) {
                    cfg.cumulative_bars = c;
                }
                if let Some(p) = payload.get("tapePaused").and_then(Value::as_bool) {
                    cfg.tape_paused = p;
                }
                if let Some(m) = payload.get("highlightMult").and_then(Value::as_f64) {
                    cfg.highlight_mult = m.clamp(1.0, 50.0);
                }
                Ok(json!({ "ok": true, "config": cfg }))
            }
            "watchlist:config" => {
                let cfg = &mut self.workspace.watchlist_config;
                if let Some(v) = payload.get("displayFinancials").and_then(Value::as_bool) {
                    cfg.display_financials = v;
                }
                if let Some(v) = payload.get("groupByAsset").and_then(Value::as_bool) {
                    cfg.group_by_asset = v;
                }
                if let Some(s) = payload.get("sortBy").and_then(Value::as_str) {
                    cfg.sort_by = s.to_owned();
                }
                if let Some(v) = payload.get("showDetails").and_then(Value::as_bool) {
                    cfg.show_details = v;
                }
                if let Some(add_sym) = payload.get("addSymbol").and_then(Value::as_str) {
                    let sym = InstrumentId::new(add_sym)?;
                    if let Some(wl) = self.workspace.watchlists.first_mut()
                        && !wl.symbols.contains(&sym)
                    {
                        wl.symbols.push(sym);
                    }
                }
                if let Some(rem_sym) = payload.get("removeSymbol").and_then(Value::as_str)
                    && let Some(wl) = self.workspace.watchlists.first_mut()
                {
                    wl.symbols.retain(|s| s.as_str() != rem_sym);
                }
                Ok(json!({ "ok": true }))
            }
            "layout:setSync" => {
                let key = payload.get("key").and_then(Value::as_str).unwrap_or("");
                let val = payload.get("value").and_then(Value::as_bool).unwrap_or(false);
                let sync = &mut self.workspace.layout_sync;
                match key {
                    "symbol" => sync.symbol = val,
                    "interval" => sync.interval = val,
                    "crosshair" => sync.crosshair = val,
                    "time" => sync.time = val,
                    "dateRange" => sync.date_range = val,
                    "style" => sync.style = val,
                    _ => {}
                }
                Ok(json!({ "ok": true, "key": key, "value": val }))
            }
            "journal:add" => {
                let note = payload
                    .get("note")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if note.is_empty() {
                    return Err(GalerError::InvalidPayload("journal note cannot be empty".to_owned()));
                }
                let tag = payload
                    .get("tag")
                    .and_then(Value::as_str)
                    .unwrap_or("Execution")
                    .to_owned();
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| self.active_symbol().map(|s| s.as_str().to_owned()))
                    .unwrap_or_else(|| "BINANCE:BTCUSDT".to_owned());
                self.push_undo();
                let id = format!("jrn-{:03}", self.workspace.journal_entries.len().saturating_add(1));
                self.workspace.journal_entries.push(galer_workspace::JournalEntry {
                    id: id.clone(),
                    timestamp_ms: self.sim_clock_ms,
                    symbol: sym,
                    tag,
                    note,
                });
                Ok(json!({ "ok": true, "id": id }))
            }
            "pine:updateScript" => {
                let src = payload
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                self.workspace.pine_script_source = src;
                Ok(json!({ "ok": true, "len": self.workspace.pine_script_source.len() }))
            }
            other => Err(GalerError::CommandUnknown(other.to_owned())),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn dispatches_chart_router_and_undo_commands() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let initial = engine.active_symbol().unwrap();
        assert_eq!(initial.as_str(), "BINANCE:BTCUSDT");

        engine
            .dispatch("chart:setSymbol", json!({ "symbol": "NASDAQ:NVDA" }))
            .unwrap();
        assert_eq!(engine.active_symbol().unwrap().as_str(), "NASDAQ:NVDA");
        assert!(engine.can_undo());

        engine.dispatch("chart:undo", json!({})).unwrap();
        assert_eq!(engine.active_symbol().unwrap().as_str(), "BINANCE:BTCUSDT");

        let plan = engine
            .dispatch(
                "router:plan",
                json!({ "symbol": "BINANCE:BTCUSDT", "side": "buy", "quantity": 0.4 }),
            )
            .unwrap();
        let plan_id = plan.get("plan_id").and_then(Value::as_str).unwrap();
        let fill = engine
            .dispatch("router:executePaper", json!({ "planId": plan_id }))
            .unwrap();
        assert_eq!(fill.get("mode").and_then(Value::as_str), Some("paper"));
    }

    #[test]
    fn layout_sync_propagates_across_2x2_cells() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        engine
            .dispatch("chart:setLayout", json!({ "layout": "2x2" }))
            .unwrap();
        assert_eq!(engine.workspace.active_tab().unwrap().cells.len(), 4);

        // Enable symbol, interval, style, and time sync flags
        for key in ["symbol", "interval", "style", "time"] {
            engine
                .dispatch("layout:setSync", json!({ "key": key, "value": true }))
                .unwrap();
        }

        // 1. Interval sync propagates to all 4 cells and caches series for every cell
        engine
            .dispatch("chart:setTimeframe", json!({ "timeframe": "4h" }))
            .unwrap();
        {
            let tab = engine.workspace.active_tab().unwrap();
            assert!(tab.cells.iter().all(|c| c.timeframe == Timeframe::H4));
            for cell in &tab.cells {
                assert!(
                    engine
                        .series_cache
                        .contains_key(&(cell.symbol.as_str().to_owned(), Timeframe::H4.seconds))
                );
            }
        }

        // 2. Price style sync propagates to all 4 cells
        engine
            .dispatch("chart:setPriceStyle", json!({ "style": "heikin-ashi" }))
            .unwrap();
        {
            let tab = engine.workspace.active_tab().unwrap();
            assert!(
                tab.cells
                    .iter()
                    .all(|c| c.price_style == PriceStyle::HeikinAshi)
            );
        }

        // 3. Time sync propagates zoom, pan, setRange, and goTo across all 4 cells
        engine
            .dispatch("chart:zoom", json!({ "delta": -20 }))
            .unwrap();
        {
            let tab = engine.workspace.active_tab().unwrap();
            assert!(tab.cells.iter().all(|c| c.visible_bars == 100));
        }

        engine.dispatch("chart:pan", json!({ "delta": 15 })).unwrap();
        {
            let tab = engine.workspace.active_tab().unwrap();
            assert!(tab.cells.iter().all(|c| c.right_offset == 15));
        }

        engine
            .dispatch("chart:setRange", json!({ "range": "1M" }))
            .unwrap();
        {
            let tab = engine.workspace.active_tab().unwrap();
            assert!(tab.cells.iter().all(|c| c.visible_bars == 130));
        }

        engine
            .dispatch("chart:goTo", json!({ "fromMs": 1_000_000, "toMs": 2_000_000 }))
            .unwrap();
        {
            let tab = engine.workspace.active_tab().unwrap();
            assert!(
                tab.cells
                    .iter()
                    .all(|c| c.goto_range_ms == Some((1_000_000, 2_000_000)))
            );
        }

        // 4. Symbol sync propagates symbol (and clears goto_range_ms) to all 4 cells
        engine
            .dispatch(
                "chart:setSymbol",
                json!({ "symbol": "NASDAQ:NVDA", "timeframe": "1h" }),
            )
            .unwrap();
        {
            let tab = engine.workspace.active_tab().unwrap();
            assert!(
                tab.cells
                    .iter()
                    .all(|c| c.symbol.as_str() == "NASDAQ:NVDA"
                        && c.timeframe == Timeframe::H1
                        && c.goto_range_ms.is_none())
            );
        }
        assert!(
            engine
                .series_cache
                .contains_key(&("NASDAQ:NVDA".to_owned(), Timeframe::H1.seconds))
        );
    }

    #[test]
    fn sync_drawings_mirrors_add_and_remove_across_sibling_cells() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        engine
            .dispatch("chart:setLayout", json!({ "layout": "2x2" }))
            .unwrap();
        engine
            .dispatch(
                "chart:updateSettings",
                json!({ "key": "syncDrawings", "value": true }),
            )
            .unwrap();

        let distinct_syms: Vec<InstrumentId> = engine
            .workspace
            .active_tab()
            .unwrap()
            .cells
            .iter()
            .map(|c| c.symbol.clone())
            .collect();
        assert_eq!(distinct_syms.len(), 4);

        let added = engine
            .dispatch(
                "chart:addDrawing",
                json!({
                    "type": "hline",
                    "points": [{ "time_ms": 1_766_050_484_000_i64, "price": 92_500.0 }],
                    "label": "Synced Key Level",
                    "colorHex": 0x00F5_9E0B_u64
                }),
            )
            .unwrap();
        let primary_id = added.get("id").and_then(Value::as_str).unwrap().to_owned();

        // Drawing must be mirrored onto all 4 distinct sibling instruments in the 2x2 tab
        assert_eq!(engine.drawings.objects.len(), 4);
        for sym in &distinct_syms {
            let list = engine.drawings.for_instrument(sym);
            assert_eq!(list.len(), 1);
            assert_eq!(list.first().unwrap().label.as_deref(), Some("Synced Key Level"));
            assert_eq!(list.first().unwrap().color_hex, 0x00F5_9E0B);
        }

        // Removing the primary drawing with sync enabled removes mirrored siblings too
        let rem = engine
            .dispatch("chart:removeDrawing", json!({ "id": primary_id }))
            .unwrap();
        assert_eq!(rem.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(rem.get("mirroredRemoved").and_then(Value::as_u64), Some(3));
        assert!(engine.drawings.objects.is_empty());
    }

    #[test]
    fn ingest_live_feed_updates_state_fires_alerts_and_caps_toasts() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // Register a price-above alert rule that will trigger at 105_000
        engine.alerts.add_rule(
            "BTC Live Surge",
            inst.clone(),
            Timeframe::M15,
            AlertCondition::PriceAbove(104_000.0),
            false,
        );

        let mut live_series = BarSeries::new(inst.clone(), Timeframe::M15);
        live_series
            .push(Bar::new(1_766_050_484_000, 103_500.0, 105_200.0, 103_200.0, 105_000.0, 420.0).unwrap())
            .unwrap();

        let book = galer_liquidity::VenueBook::new(
            galer_types::VenueId::new("binance").unwrap(),
            inst.clone(),
            vec![galer_liquidity::PriceLevel::new(104_995.0, 2.5).unwrap()],
            vec![galer_liquidity::PriceLevel::new(105_005.0, 2.0).unwrap()],
            1.0,
            12,
            1_766_050_500_000,
        )
        .unwrap();

        let live_quote = QuoteTick {
            id: inst.clone(),
            last: 105_000.0,
            bid: 104_995.0,
            ask: 105_005.0,
            change_pct: 3.4,
            volume_24h: 1_250_000.0,
            timestamp_ms: 1_766_050_500_000,
        };

        let fired = engine.ingest_live_feed(LiveFeedIngest {
            instrument: inst.clone(),
            timeframe: Timeframe::M15,
            series: Some(live_series.clone()),
            books: vec![book],
            quote: Some(live_quote),
            live_trades: vec![
                json!({ "price": 105_000.0, "qty": 0.42, "side": "buy" }),
                json!({ "price": 104_998.0, "qty": 0.15, "side": "sell" }),
            ],
            source_label: "Binance Public Live WS".to_owned(),
        });

        assert!(!fired.is_empty());
        assert_eq!(engine.live_feed_source, "Binance Public Live WS");
        assert_eq!(engine.quotes.get(inst.as_str()).unwrap().last, 105_000.0);
        assert_eq!(engine.recent_trades.get(inst.as_str()).unwrap().len(), 2);
        assert!(!engine.fired_alert_toasts.is_empty());

        // Trigger repeatedly to verify toast cap at 20
        for _ in 0..25 {
            let _ = engine.ingest_live_feed(LiveFeedIngest {
                instrument: inst.clone(),
                timeframe: Timeframe::M15,
                series: Some(live_series.clone()),
                books: Vec::new(),
                quote: None,
                live_trades: Vec::new(),
                source_label: "Binance Public Live WS".to_owned(),
            });
        }
        assert_eq!(engine.fired_alert_toasts.len(), 20);

        let sync_res = engine
            .dispatch(
                "market:syncLive",
                json!({ "symbol": "BINANCE:BTCUSDT", "sourceLabel": "Coinbase + Binance Live" }),
            )
            .unwrap();
        assert_eq!(
            sync_res.get("liveFeedSource").and_then(Value::as_str),
            Some("Coinbase + Binance Live")
        );
        assert_eq!(
            sync_res.get("recentTradesCount").and_then(Value::as_u64),
            Some(2)
        );
        assert_eq!(
            sync_res
                .get("firedAlertToasts")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(20)
        );
    }

    #[test]
    fn limit_order_triggers_via_ws_bar_and_auto_closes_on_take_profit() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        let placed = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.5,
                    "orderType": "limit",
                    "limitPrice": 90_000.0,
                    "stopLoss": 88_000.0,
                    "takeProfit": 96_000.0
                }),
            )
            .unwrap();
        assert_eq!(placed.get("status").and_then(Value::as_str), Some("working"));
        let order_id = placed
            .get("order")
            .and_then(|o| o.get("order_id"))
            .and_then(Value::as_str)
            .unwrap();
        assert!(order_id.starts_with("ord-"));

        let pos_snapshot = engine.dispatch("router:positions", json!({})).unwrap();
        assert_eq!(
            pos_snapshot
                .get("pendingOrders")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(1)
        );

        let base_ts = engine.sim_clock_ms + 900_000;
        // Bar above limit does not trigger the resting limit buy.
        let (_, fills_none) = engine.ingest_ws_bar(
            &inst,
            Timeframe::M15,
            Bar::new(base_ts, 91_200.0, 91_500.0, 90_800.0, 91_000.0, 25.0).unwrap(),
        );
        assert!(fills_none.is_empty());
        assert_eq!(engine.router.pending_orders.len(), 1);
        assert!(engine.live_feed_source.starts_with("Live"));

        // Bar drops below limit -> triggers fill & attaches SL/TP brackets.
        let (_, fills_entry) = engine.ingest_ws_bar(
            &inst,
            Timeframe::M15,
            Bar::new(base_ts + 900_000, 91_000.0, 91_100.0, 89_300.0, 89_500.0, 42.0).unwrap(),
        );
        assert_eq!(fills_entry.len(), 1);
        assert_eq!(fills_entry.first().unwrap().side, Side::Buy);
        assert!(engine.router.pending_orders.is_empty());
        assert_eq!(engine.recent_fills.len(), 1);
        {
            let pos = engine.router.positions.get(inst.as_str()).unwrap();
            assert!((pos.net_qty - 0.5).abs() < 1e-9);
            assert_eq!(pos.stop_loss, Some(88_000.0));
            assert_eq!(pos.take_profit, Some(96_000.0));
        }

        // Subsequent bar rallies through Take Profit -> auto-closes position with exact realized PnL.
        let (_, fills_tp) = engine.ingest_ws_bar(
            &inst,
            Timeframe::M15,
            Bar::new(base_ts + 1_800_000, 94_000.0, 96_800.0, 93_900.0, 96_500.0, 80.0).unwrap(),
        );
        assert_eq!(fills_tp.len(), 1);
        assert_eq!(fills_tp.first().unwrap().side, Side::Sell);
        assert_eq!(engine.recent_fills.len(), 2);
        let pos = engine.router.positions.get(inst.as_str()).unwrap();
        assert!(pos.net_qty.abs() < 1e-12);
        assert_eq!(pos.stop_loss, None);
        assert_eq!(pos.take_profit, None);
        assert!((pos.realized_pnl - 3_500.0).abs() < 1e-6);
    }

    #[test]
    fn router_cancel_order_and_close_position_commands() {
        let mut engine = GalerEngine::new_seeded().unwrap();

        let pending_res = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.3,
                    "orderType": "stop",
                    "limitPrice": 108_000.0
                }),
            )
            .unwrap();
        let order_id = pending_res
            .get("order")
            .and_then(|o| o.get("order_id"))
            .and_then(Value::as_str)
            .unwrap()
            .to_owned();

        let cancel_ok = engine
            .dispatch("router:cancelOrder", json!({ "orderId": order_id }))
            .unwrap();
        assert_eq!(cancel_ok.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            cancel_ok.get("remainingPending").and_then(Value::as_u64),
            Some(0)
        );

        let cancel_again = engine
            .dispatch("router:cancelOrder", json!({ "orderId": order_id }))
            .unwrap();
        assert_eq!(cancel_again.get("ok").and_then(Value::as_bool), Some(false));

        // Open a market position with brackets, then flatten via router:closePosition.
        let mkt = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.4,
                    "stopLoss": 80_000.0,
                    "takeProfit": 120_000.0
                }),
            )
            .unwrap();
        assert_eq!(mkt.get("mode").and_then(Value::as_str), Some("paper"));
        assert!(mkt.get("receipt_id").and_then(Value::as_str).is_some());
        {
            let pos = engine.router.positions.get("BINANCE:BTCUSDT").unwrap();
            assert!((pos.net_qty - 0.4).abs() < 1e-9);
            assert_eq!(pos.stop_loss, Some(80_000.0));
            assert_eq!(pos.take_profit, Some(120_000.0));
        }

        let closed = engine
            .dispatch("router:closePosition", json!({ "symbol": "BINANCE:BTCUSDT" }))
            .unwrap();
        assert_eq!(closed.get("side").and_then(Value::as_str), Some("sell"));
        let pos = engine.router.positions.get("BINANCE:BTCUSDT").unwrap();
        assert!(pos.net_qty.abs() < 1e-12);
        assert_eq!(pos.stop_loss, None);
        assert_eq!(pos.take_profit, None);
    }

    #[test]
    fn ingest_ws_trade_and_depth_update_tape_books_and_trigger_orders() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // First live WS depth clears stale offline synthetic venues for BTCUSDT.
        let binance_book = galer_liquidity::VenueBook::new(
            galer_types::VenueId::new("binance").unwrap(),
            inst.clone(),
            vec![galer_liquidity::PriceLevel::new(97_990.0, 2.0).unwrap()],
            vec![galer_liquidity::PriceLevel::new(98_000.0, 2.0).unwrap()],
            1.0,
            8,
            engine.sim_clock_ms + 1_000,
        )
        .unwrap();
        engine.ingest_ws_depth(binance_book);
        assert_eq!(engine.liquidity.books_for(&inst).len(), 1);

        // Second live WS venue adds alongside without clearing the first live venue.
        let okx_book = galer_liquidity::VenueBook::new(
            galer_types::VenueId::new("okx").unwrap(),
            inst.clone(),
            vec![galer_liquidity::PriceLevel::new(97_995.0, 1.5).unwrap()],
            vec![galer_liquidity::PriceLevel::new(98_005.0, 1.5).unwrap()],
            1.5,
            12,
            engine.sim_clock_ms + 1_500,
        )
        .unwrap();
        engine.ingest_ws_depth(okx_book);
        assert_eq!(engine.liquidity.books_for(&inst).len(), 2);
        let nbbo = engine.liquidity.nbbo(&inst).unwrap();
        assert!((nbbo.best_bid - 97_995.0).abs() < 1e-6);

        // Place a resting Limit Sell @ 98_500 and feed 65 WS trades (final print @ 98_600).
        engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "sell",
                    "quantity": 0.2,
                    "orderType": "limit",
                    "limitPrice": 98_500.0
                }),
            )
            .unwrap();
        for idx in 0..64_i64 {
            engine.ingest_ws_trade(
                &inst,
                json!({
                    "price": 98_000.0 + (idx as f64),
                    "quantity": 0.05,
                    "timestamp_ms": engine.sim_clock_ms + 2_000 + idx
                }),
            );
        }
        assert_eq!(engine.recent_trades.get(inst.as_str()).unwrap().len(), 60);
        assert_eq!(engine.router.pending_orders.len(), 1);

        engine.ingest_ws_trade(
            &inst,
            json!({
                "price": 98_600.0,
                "quantity": 0.25,
                "timestamp_ms": engine.sim_clock_ms + 5_000
            }),
        );
        assert_eq!(engine.recent_trades.get(inst.as_str()).unwrap().len(), 60);
        assert!((engine.quotes.get(inst.as_str()).unwrap().last - 98_600.0).abs() < 1e-6);
        assert!(engine.router.pending_orders.is_empty());
        assert_eq!(engine.recent_fills.len(), 1);
        let pos = engine.router.positions.get(inst.as_str()).unwrap();
        assert!((pos.net_qty + 0.2).abs() < 1e-9);
    }

    #[test]
    fn ws_trade_batch_updates_forming_candle_rolls_buckets_and_book_ticker_updates_nbbo() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let tf = Timeframe::M15;
        let tf_ms = i64::from(tf.seconds) * 1_000;
        let start_bar = engine.ensure_series(&inst, tf).unwrap().last().unwrap();
        let start_len = engine.ensure_series(&inst, tf).unwrap().len();

        // 1. 0ms bookTicker updates top-of-book & quote NBBO immediately
        engine.ingest_ws_book_ticker(&inst, 95_100.0, 2.5, 95_100.5, 1.8, start_bar.time_ms + 500);
        let nbbo = engine.liquidity.nbbo(&inst).unwrap();
        assert!((nbbo.best_bid - 95_100.0).abs() < 1e-6);
        assert!((nbbo.best_ask - 95_100.5).abs() < 1e-6);
        let q = engine.quotes.get(inst.as_str()).unwrap();
        assert!((q.bid - 95_100.0).abs() < 1e-6);
        assert!((q.ask - 95_100.5).abs() < 1e-6);

        // 2. Trade batch inside current candle updates forming close/high/low/volume in-place!
        let burst_high = start_bar.high + 125.0;
        let burst_close = start_bar.high + 80.0;
        let trade = LiveTradeTick {
            id: "rt-1".to_owned(),
            price: burst_close,
            quantity: 1.5,
            is_buyer_maker: false,
            timestamp_ms: start_bar.time_ms + 1_000,
            venue: "binance".to_owned(),
        };
        let summary = TradeBatchSummary {
            instrument: inst.clone(),
            high: burst_high,
            low: start_bar.low,
            close: burst_close,
            total_volume: 4.25,
            last_timestamp_ms: start_bar.time_ms + 1_000,
            trade_count: 5,
        };
        let _ = engine.ingest_ws_trade_batch(&inst, tf, &[trade], Some(&summary), true);
        let after = engine.ensure_series(&inst, tf).unwrap().last().unwrap();
        assert_eq!(engine.ensure_series(&inst, tf).unwrap().len(), start_len);
        assert!((after.close - burst_close).abs() < 1e-6);
        assert!((after.high - burst_high).abs() < 1e-6);
        assert!((after.volume - (start_bar.volume + 4.25)).abs() < 1e-6);

        // 3. Trade arriving in next 15m bucket rolls seamlessly into a new live candle!
        let next_ts = ((start_bar.time_ms / tf_ms) + 1) * tf_ms + 200;
        let roll_summary = TradeBatchSummary {
            instrument: inst.clone(),
            high: burst_close + 40.0,
            low: burst_close - 10.0,
            close: burst_close + 25.0,
            total_volume: 0.75,
            last_timestamp_ms: next_ts,
            trade_count: 1,
        };
        let _ = engine.ingest_ws_trade_batch(&inst, tf, &[], Some(&roll_summary), false);
        let rolled_series = engine.ensure_series(&inst, tf).unwrap();
        assert_eq!(rolled_series.len(), start_len + 1);
        let rolled = rolled_series.last().unwrap();
        assert_eq!(rolled.time_ms, ((start_bar.time_ms / tf_ms) + 1) * tf_ms);
        assert!((rolled.open - burst_close).abs() < 1e-6);
        assert!((rolled.close - (burst_close + 25.0)).abs() < 1e-6);
    }
}
