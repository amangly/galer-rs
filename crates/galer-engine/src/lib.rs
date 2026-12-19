pub mod commands;

use galer_alerts::{AlertCondition, AlertEvent, AlertOptions, AlertStore};
use galer_backtest::{BacktestConfig, BacktestResult, run_ema_crossover, run_pine_script};
use galer_data::{
    LiveTradeTick, LiveVenueFeedSnapshot, TradeBatchSummary, default_symbol_directory,
    fetch_live_instrument_snapshot, generate_deterministic_series, is_crypto_instrument,
    quote_from_series, seed_multi_venue_liquidity,
};
use galer_drawings::{ChartPoint, DrawingKind, DrawingStore, catalog as drawing_catalog};
use galer_indicators::{IndicatorPlot, evaluate_slug, library_catalog};
use galer_liquidity::{
    DomDeltaTracker, LiquidityAggregator, PriceLevel, PriceLevelDelta, VenueBook,
};
use galer_router::{
    ExecutionReceipt, OrderType, ProOrderRequest, RiskPolicy, RoutePlan, SmartRouter, TimeInForce,
};
use galer_series::BarSeries;
use galer_storage::GalerStorage;
use galer_types::{
    Bar, ColorScheme, DrawingMode, GalerError, GalerResult, InstrumentId, PriceStyle, QuoteTick,
    Side, SnapMode, Timeframe, ViewMode,
};
use galer_workspace::{
    BottomTab, GridLayout, InspectorTab, OrderBookSubTab, Watchlist, WatchlistFilter,
    WorkspaceDocument, WorkspaceTab,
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

/// Honest real-time market feed state for the active workspace/symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum FeedStatus {
    /// Connected to a live WebSocket stream or freshly synced real exchange HTTP feed.
    Live,
    /// Switching symbols/timeframes or reconnecting to a live exchange feed.
    Reconnecting,
    /// Advancing on deterministic synthetic sine-wave drift (`market:tick`), NOT live market data.
    Simulated,
    /// Offline deterministic seed data (no network feed active).
    #[default]
    Offline,
}

impl FeedStatus {
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Live => "LIVE",
            Self::Reconnecting => "RECONNECTING",
            Self::Simulated => "SIMULATED",
            Self::Offline => "OFFLINE",
        }
    }
}

/// Live engine state orchestrating all GALER pure-data domain crates.
#[derive(Debug)]
pub struct GalerEngine {
    pub workspace: WorkspaceDocument,
    pub drawings: DrawingStore,
    pub alerts: AlertStore,
    pub liquidity: LiquidityAggregator,
    pub dom_deltas: DomDeltaTracker,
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
    pub feed_status: FeedStatus,
    pub storage_dirty: bool,
    pub last_storage_warning: Option<String>,
    pub recent_trades: BTreeMap<String, Vec<Value>>,
    pub fired_alert_toasts: Vec<AlertEvent>,
    pub live_news: BTreeMap<String, Vec<galer_data::TickerHeadline>>,
    pub recent_fills: Vec<ExecutionReceipt>,
    live_depth_instruments: BTreeSet<String>,
    live_series_keys: BTreeSet<(String, u32)>,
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
            dom_deltas: DomDeltaTracker::new(),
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
            feed_status: FeedStatus::Offline,
            storage_dirty: false,
            last_storage_warning: None,
            recent_trades: BTreeMap::new(),
            fired_alert_toasts: Vec::new(),
            live_news: BTreeMap::new(),
            recent_fills: Vec::new(),
            live_depth_instruments: BTreeSet::new(),
            live_series_keys: BTreeSet::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            sim_clock_ms,
            tick_counter: 0,
            next_run_seq: 1,
        };

        // Seed bars & quotes for the default symbol directory; seed crypto L2 books ONLY for crypto.
        let dir = default_symbol_directory()?;
        for sym in dir {
            let series =
                generate_deterministic_series(&sym.id, Timeframe::M15, 240, engine.sim_clock_ms)?;
            if let Some(q) = quote_from_series(&series) {
                if is_crypto_instrument(&sym.id) {
                    seed_multi_venue_liquidity(
                        &mut engine.liquidity,
                        &sym.id,
                        q.last,
                        q.timestamp_ms,
                    )?;
                }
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
                    true,
                );
            }
            let _ = engine.dispatch("quant:backtest", json!({}));
        }

        engine.storage_dirty = false;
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
        self.storage_dirty = false;
        Ok(())
    }

    /// Marks durable engine state (fills, SL/TP triggers, alerts, workspace) as needing a storage flush.
    pub fn mark_storage_dirty(&mut self) {
        self.storage_dirty = true;
    }

    /// Returns `true` when durable engine state has unpersisted mutations.
    pub fn is_storage_dirty(&self) -> bool {
        self.storage_dirty
    }

    /// Atomically returns and clears the persistence dirty flag so UI shells flush once per mutation batch.
    pub fn take_storage_dirty(&mut self) -> bool {
        std::mem::replace(&mut self.storage_dirty, false)
    }

    /// Returns the most recent storage warning (e.g. `redb` lock contention or migration notice), if any.
    pub fn storage_warning(&self) -> Option<&str> {
        self.last_storage_warning.as_deref()
    }

    /// Records a user-visible storage warning/status message.
    pub fn set_storage_warning(&mut self, msg: impl Into<String>) {
        self.last_storage_warning = Some(msg.into());
    }

    /// Clears the stored persistence warning after a successful flush.
    pub fn clear_storage_warning(&mut self) {
        self.last_storage_warning = None;
    }

    /// Returns the honest real-time feed status (`Live`, `Reconnecting`, `Simulated`, or `Offline`).
    pub fn feed_status(&self) -> FeedStatus {
        self.feed_status
    }

    /// Returns `true` only when real exchange live data is actively flowing (NEVER for synthetic drift).
    pub fn is_feed_live(&self) -> bool {
        self.feed_status.is_live()
    }

    /// Explicitly updates the feed status and optional human-readable source label.
    pub fn set_feed_status(&mut self, status: FeedStatus, source_label: Option<&str>) {
        self.feed_status = status;
        if let Some(lbl) = source_label {
            let trimmed = lbl.trim();
            if !trimmed.is_empty() {
                self.live_feed_source = trimmed.to_owned();
            }
        }
    }

    /// Returns `true` if `(instrument, timeframe)` has ingested live exchange candles this session.
    pub fn has_live_series(&self, instrument: &InstrumentId, timeframe: Timeframe) -> bool {
        self.live_series_keys
            .contains(&(instrument.as_str().to_owned(), timeframe.seconds))
    }

    /// Returns `true` if the currently active chart cell's `(symbol, timeframe)` has live data.
    pub fn active_series_is_live(&self) -> bool {
        self.active_symbol()
            .is_some_and(|sym| self.has_live_series(&sym, self.active_timeframe()))
    }

    /// Toggles an alert rule's active flag and marks engine storage dirty for immediate persistence.
    pub fn toggle_alert_rule(&mut self, rule_id: &str) -> Option<bool> {
        let next = self.alerts.toggle_rule(rule_id)?;
        self.storage_dirty = true;
        Some(next)
    }

    /// Removes an alert rule by ID and marks engine storage dirty if removed.
    pub fn remove_alert_rule(&mut self, rule_id: &str) -> bool {
        let removed = self.alerts.remove_rule(rule_id);
        if removed {
            self.storage_dirty = true;
        }
        removed
    }

    /// Returns accumulated real DOM trade deltas for `instrument` keyed by micro-price tick.
    pub fn dom_deltas_for(&self, instrument: &InstrumentId) -> BTreeMap<i64, PriceLevelDelta> {
        self.dom_deltas.deltas_for(instrument)
    }

    /// Returns accumulated real DOM trade deltas bucketed to `tick_group` (keyed by bucket index).
    pub fn dom_deltas_bucketed(
        &self,
        instrument: &InstrumentId,
        tick_group: f64,
    ) -> BTreeMap<i64, PriceLevelDelta> {
        self.dom_deltas.bucketed_deltas(instrument, tick_group)
    }

    /// Returns the real bought/sold DOM trade delta within half a tick of `bucket_price`.
    pub fn dom_delta_at_level(
        &self,
        instrument: &InstrumentId,
        bucket_price: f64,
        tick_group: f64,
    ) -> PriceLevelDelta {
        self.dom_deltas
            .delta_at_level(instrument, bucket_price, tick_group)
    }

    /// Resets accumulated real DOM trade deltas for `instrument`.
    pub fn reset_dom_delta(&mut self, instrument: &InstrumentId) {
        self.dom_deltas.reset(instrument);
    }

    /// Prepends older historical OHLCV bars for left-pan pagination while preserving sorted
    /// ascending timestamps and preferring existing/live bars on timestamp overlap.
    /// Returns the count of newly inserted historical bars.
    pub fn prepend_historical_bars(
        &mut self,
        instrument: &InstrumentId,
        timeframe: Timeframe,
        older_bars: Vec<Bar>,
    ) -> GalerResult<usize> {
        if older_bars.is_empty() {
            return Ok(0);
        }
        let key = (instrument.as_str().to_owned(), timeframe.seconds);
        let prev_len = self.series_cache.get(&key).map_or(0, BarSeries::len);

        let mut merged: BTreeMap<i64, Bar> = BTreeMap::new();
        for bar in older_bars {
            merged.insert(bar.time_ms, bar);
        }
        if let Some(existing) = self.series_cache.get(&key) {
            for bar in existing.iter() {
                merged.insert(bar.time_ms, bar);
            }
        }
        let ordered: Vec<Bar> = merged.into_values().collect();
        let rebuilt = BarSeries::from_bars(instrument.clone(), timeframe, ordered)?;
        let added = rebuilt.len().saturating_sub(prev_len);
        self.series_cache.insert(key, rebuilt);
        Ok(added)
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
                if is_crypto_instrument(instrument) {
                    let _ = seed_multi_venue_liquidity(
                        &mut self.liquidity,
                        instrument,
                        q.last,
                        q.timestamp_ms,
                    );
                }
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
        self.storage_dirty = true;
    }

    fn record_log(&mut self, id: &str) {
        self.command_log.push(id.to_owned());
        if self.command_log.len() > 200 {
            self.command_log.remove(0);
        }
    }

    fn is_offline_feed(&self) -> bool {
        !self.feed_status.is_live()
    }

    fn infer_feed_status_from_label(label: &str) -> FeedStatus {
        let lower = label.to_ascii_lowercase();
        if lower.contains("simulated") || lower.contains("synthetic") || lower.contains("drift") {
            FeedStatus::Simulated
        } else if lower.contains("reconnect") || lower.contains("disconnect") || lower.contains("syncing") {
            FeedStatus::Reconnecting
        } else if lower.contains("offline") || lower.contains("seed") || lower.trim().is_empty() {
            FeedStatus::Offline
        } else {
            FeedStatus::Live
        }
    }

    fn sync_active_feed_status_after_switch(&mut self) {
        if self.feed_status == FeedStatus::Live && !self.active_series_is_live() {
            self.feed_status = FeedStatus::Reconnecting;
        }
    }

    fn plan_order_or_tradfi_quote(
        &mut self,
        sym: &InstrumentId,
        side: Side,
        quantity: f64,
    ) -> GalerResult<RoutePlan> {
        match self.router.plan_order(&self.liquidity, sym, side, quantity) {
            Ok(plan) => Ok(plan),
            Err(GalerError::NotFound(_)) if !is_crypto_instrument(sym) => {
                let q = self.quotes.get(sym.as_str()).cloned().ok_or_else(|| {
                    GalerError::NotFound(format!("no quote or liquidity available for {sym}"))
                })?;
                let venue_hint = sym
                    .exchange_part()
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_else(|| "paper".to_owned());
                self.router
                    .plan_quote_order(sym, side, quantity, q.bid, q.ask, &venue_hint)
            }
            Err(err) => Err(err),
        }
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
        #[cfg(not(test))]
        if self.feed_status.is_live() {
            for ev in fired.iter().take(3) {
                galer_alerts::notify_alert_toast_nonblocking(&ev.title, &ev.message);
            }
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
            self.live_series_keys.insert(key.clone());
        }
        if !ingest.books.is_empty() {
            // Evict stale offline-seeded venue books (e.g. Coinbase @ 91k) so consolidated NBBO
            // reflects ONLY the live multi-venue books from real exchanges.
            self.liquidity.clear_instrument(&ingest.instrument);
            self.live_depth_instruments
                .insert(ingest.instrument.as_str().to_owned());
            for book in ingest.books {
                let _ = self.liquidity.upsert_book_checked(book);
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
            if self.dom_deltas.deltas_for(&ingest.instrument).is_empty() {
                for trade_val in &ingest.live_trades {
                    let px = trade_val.get("price").and_then(Value::as_f64);
                    let qty = trade_val
                        .get("quantity")
                        .or_else(|| trade_val.get("qty"))
                        .and_then(Value::as_f64);
                    let is_buyer_maker = trade_val
                        .get("is_buyer_maker")
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| {
                            trade_val
                                .get("side")
                                .and_then(Value::as_str)
                                .is_some_and(|s| s.eq_ignore_ascii_case("sell"))
                        });
                    if let (Some(p), Some(q)) = (px, qty) {
                        self.dom_deltas
                            .record_trade(&ingest.instrument, p, q, is_buyer_maker);
                    }
                }
            }
            self.recent_trades
                .insert(ingest.instrument.as_str().to_owned(), ingest.live_trades);
        }
        if !was_ws_live {
            let inferred = Self::infer_feed_status_from_label(&ingest.source_label);
            self.live_feed_source = ingest.source_label;
            self.feed_status = if updated_series || self.live_depth_instruments.contains(ingest.instrument.as_str()) {
                if inferred == FeedStatus::Offline {
                    FeedStatus::Offline
                } else {
                    FeedStatus::Live
                }
            } else {
                inferred
            };
        } else {
            self.feed_status = FeedStatus::Live;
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

        let eval_clock_ms = self
            .quotes
            .get(ingest.instrument.as_str())
            .map(|q| q.timestamp_ms)
            .or_else(|| {
                self.series_cache
                    .get(&key)
                    .and_then(BarSeries::last)
                    .map(|b| b.time_ms)
            })
            .unwrap_or(self.sim_clock_ms);
        let fired = if let Some(series) = self.series_cache.get(&key) {
            self.alerts
                .evaluate_series_with_options(series, false, eval_clock_ms)
        } else {
            Vec::new()
        };
        if !fired.is_empty() {
            self.storage_dirty = true;
        }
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
            if !fills.is_empty() {
                self.storage_dirty = true;
            }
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
        self.ingest_ws_bar_closed(instrument, timeframe, bar, false)
    }

    /// Ingests a single live WebSocket kline/bar update with an explicit `is_closed` bar-close
    /// flag so `once_per_bar_close` alerts fire strictly when a candle closes.
    pub fn ingest_ws_bar_closed(
        &mut self,
        instrument: &InstrumentId,
        timeframe: Timeframe,
        bar: Bar,
        is_closed: bool,
    ) -> (Vec<AlertEvent>, Vec<ExecutionReceipt>) {
        let key = (instrument.as_str().to_owned(), timeframe.seconds);
        let was_offline = self.is_offline_feed();
        let tf_ms = i64::from(timeframe.seconds).saturating_mul(1_000).max(1_000);
        let bucket_ms = bar.time_ms - bar.time_ms.rem_euclid(tf_ms);
        {
            let series = self
                .series_cache
                .entry(key.clone())
                .or_insert_with(|| BarSeries::new(instrument.clone(), timeframe));
            let is_sub_bar = bucket_ms != bar.time_ms;
            if is_sub_bar {
                if let Some(last) = series.last() {
                    if last.time_ms == bucket_ms {
                        let merged = Bar::new(
                            bucket_ms,
                            last.open,
                            last.high.max(bar.high),
                            last.low.min(bar.low),
                            bar.close,
                            (last.volume + bar.volume).max(0.0),
                        );
                        if let Ok(m) = merged {
                            let _ = series.push(m);
                        }
                    } else if bucket_ms > last.time_ms {
                        if let Ok(opened) = Bar::new(
                            bucket_ms,
                            bar.open,
                            bar.high,
                            bar.low,
                            bar.close,
                            bar.volume,
                        ) {
                            let _ = series.push(opened);
                        }
                    } else if was_offline {
                        let mut fresh = BarSeries::new(instrument.clone(), timeframe);
                        if let Ok(opened) = Bar::new(
                            bucket_ms,
                            bar.open,
                            bar.high,
                            bar.low,
                            bar.close,
                            bar.volume,
                        ) {
                            let _ = fresh.push(opened);
                        }
                        *series = fresh;
                    }
                } else if let Ok(opened) = Bar::new(
                    bucket_ms,
                    bar.open,
                    bar.high,
                    bar.low,
                    bar.close,
                    bar.volume,
                ) {
                    let _ = series.push(opened);
                }
            } else if series.push(bar).is_err() && was_offline {
                let mut fresh = BarSeries::new(instrument.clone(), timeframe);
                let _ = fresh.push(bar);
                *series = fresh;
            }
        }
        self.live_series_keys.insert(key.clone());

        if let Some(q) = self.quotes.get_mut(instrument.as_str()) {
            let half_spread = (q.ask - q.bid).max(bar.close * 0.0001) * 0.5;
            q.last = bar.close;
            if let Ok(nbbo) = self.liquidity.nbbo(instrument)
                && !nbbo.is_crossed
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

        self.feed_status = FeedStatus::Live;
        if was_offline {
            self.live_feed_source = "Live · WebSocket Stream".to_owned();
        }

        let fired = if let Some(series) = self.series_cache.get(&key) {
            self.alerts
                .evaluate_series_with_options(series, is_closed, bar.time_ms)
        } else {
            Vec::new()
        };
        if !fired.is_empty() {
            self.storage_dirty = true;
        }
        self.push_alert_toasts(&fired);

        let fills =
            self.router
                .evaluate_live_price(&self.liquidity, instrument, bar.close, bar.time_ms);
        if !fills.is_empty() {
            self.storage_dirty = true;
        }
        self.push_recent_fills(&fills);
        (fired, fills)
    }

    /// Ingests a live WebSocket trade print, caps tape to 60 prints per instrument,
    /// updates the quote `last` price, and evaluates resting orders / SL-TP brackets.
    pub fn ingest_ws_trade(&mut self, instrument: &InstrumentId, trade_val: Value) {
        let price = trade_val.get("price").and_then(Value::as_f64);
        let qty = trade_val
            .get("quantity")
            .or_else(|| trade_val.get("qty"))
            .and_then(Value::as_f64);
        let is_buyer_maker = trade_val
            .get("is_buyer_maker")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                trade_val
                    .get("side")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.eq_ignore_ascii_case("sell"))
            });
        let ts = trade_val
            .get("timestamp_ms")
            .or_else(|| trade_val.get("time_ms"))
            .or_else(|| trade_val.get("ts"))
            .and_then(Value::as_i64)
            .unwrap_or(self.sim_clock_ms);

        if let (Some(px), Some(q)) = (price, qty) {
            self.dom_deltas
                .record_trade(instrument, px, q, is_buyer_maker);
        }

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
        self.feed_status = FeedStatus::Live;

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
            if !fills.is_empty() {
                self.storage_dirty = true;
            }
            self.push_recent_fills(&fills);
        }
    }

    /// Upserts secondary live exchange books (OKX, Bybit, Kraken) without clearing
    /// Binance's real-time 100ms WebSocket order book.
    pub fn ingest_ws_secondary_books(&mut self, books: Vec<VenueBook>) {
        for book in books {
            if !is_crypto_instrument(&book.instrument) {
                continue;
            }
            let inst_key = book.instrument.as_str().to_owned();
            if self.is_offline_feed() || !self.live_depth_instruments.contains(&inst_key) {
                self.liquidity.clear_instrument(&book.instrument);
                self.live_depth_instruments.insert(inst_key);
            }
            let _ = self.liquidity.upsert_book_checked(book);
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
        self.feed_status = FeedStatus::Live;
        if let (Ok(bid_lvl), Ok(ask_lvl)) = (
            PriceLevel::new(best_bid, best_bid_qty.max(1e-6)),
            PriceLevel::new(best_ask, best_ask_qty.max(1e-6)),
        ) {
            self.liquidity
                .update_top_of_book(instrument, "binance", bid_lvl, ask_lvl, timestamp_ms);
        }
        if let Some(q) = self.quotes.get_mut(instrument.as_str()) {
            if let Ok(nbbo) = self.liquidity.nbbo(instrument)
                && !nbbo.is_crossed
            {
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
    /// - Evaluates real-time alerts (with per-bar/edge deduplication) and resting/bracket orders at the live execution price.
    pub fn ingest_ws_trade_batch(
        &mut self,
        instrument: &InstrumentId,
        timeframe: Timeframe,
        trades: &[LiveTradeTick],
        summary: Option<&TradeBatchSummary>,
        record_tape: bool,
    ) -> (Vec<AlertEvent>, Vec<ExecutionReceipt>) {
        for t in trades {
            self.dom_deltas
                .record_trade(instrument, t.price, t.quantity, t.is_buyer_maker);
        }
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
        self.feed_status = FeedStatus::Live;

        // 1. Update live forming candlestick in-place (tick-by-tick real-time chart motion!)
        let key = (instrument.as_str().to_owned(), timeframe.seconds);
        let tf_ms = i64::from(timeframe.seconds).saturating_mul(1_000).max(1_000);
        let mut candle_updated = false;
        if let Some(series) = self.series_cache.get_mut(&key)
            && let Some(last) = series.last()
        {
            let bucket_ms = sum.last_timestamp_ms - sum.last_timestamp_ms.rem_euclid(tf_ms);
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
        if candle_updated {
            self.live_series_keys.insert(key.clone());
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
            let evs =
                self.alerts
                    .evaluate_series_with_options(series, false, sum.last_timestamp_ms);
            if !evs.is_empty() {
                self.storage_dirty = true;
            }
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
        if !fills.is_empty() {
            self.storage_dirty = true;
        }
        self.push_recent_fills(&fills);
        (fired, fills)
    }

    /// Upserts a live WebSocket L2 orderbook snapshot into the liquidity aggregator,
    /// clearing stale offline synthetic books for the instrument on first live update.
    pub fn ingest_ws_depth(&mut self, book: galer_liquidity::VenueBook) {
        if !is_crypto_instrument(&book.instrument) {
            return;
        }
        let inst = book.instrument.clone();
        let inst_key = inst.as_str().to_owned();
        if self.is_offline_feed() || !self.live_depth_instruments.contains(&inst_key) {
            self.liquidity.clear_instrument(&inst);
            self.live_depth_instruments.insert(inst_key);
        }
        if self.is_offline_feed() {
            self.live_feed_source = "Live · WebSocket Stream".to_owned();
        }
        self.feed_status = FeedStatus::Live;
        let _ = self.liquidity.upsert_book_checked(book);
        if let Ok(nbbo) = self.liquidity.nbbo(&inst)
            && !nbbo.is_crossed
            && let Some(q) = self.quotes.get_mut(inst.as_str())
        {
            q.bid = nbbo.best_bid;
            q.ask = nbbo.best_ask;
        }
    }

    /// Convenience bridge ingesting a [`LiveVenueFeedSnapshot`] fetched directly from public exchanges.
    pub fn ingest_live_snapshot(&mut self, snap: LiveVenueFeedSnapshot) -> Vec<AlertEvent> {
        let sym = snap.instrument.clone();
        if !snap.live {
            if self.feed_status == FeedStatus::Live {
                self.feed_status = FeedStatus::Reconnecting;
            }
            if !self.live_feed_source.starts_with("WS") && !snap.source_label.trim().is_empty() {
                self.live_feed_source = snap.source_label;
            }
            return Vec::new();
        }

        let live_trades: Vec<Value> = snap
            .trades
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect();

        // TradFi instruments (stocks/ETFs/FX/commodities) have no public multi-venue crypto L2
        // feeds; NEVER inject fake crypto L2 order books onto TradFi symbols!
        if !is_crypto_instrument(&sym) {
            self.liquidity.clear_instrument(&sym);
        }

        self.ingest_live_feed(LiveFeedIngest {
            instrument: snap.instrument,
            timeframe: snap.timeframe,
            series: snap.series,
            books: snap.books,
            quote: snap.quote,
            live_trades,
            source_label: snap.source_label,
        })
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
                self.sync_active_feed_status_after_switch();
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
                self.sync_active_feed_status_after_switch();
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
                self.sync_active_feed_status_after_switch();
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
                self.sync_active_feed_status_after_switch();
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
                let fire_once = payload
                    .get("fireOnce")
                    .or_else(|| payload.get("fire_once"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let cooldown_secs = payload
                    .get("cooldownSecs")
                    .or_else(|| payload.get("cooldown_secs"))
                    .and_then(Value::as_u64)
                    .filter(|&s| s > 0);
                let expires_at_ms = payload
                    .get("expiresAtMs")
                    .or_else(|| payload.get("expires_at_ms"))
                    .and_then(Value::as_i64)
                    .filter(|&ts| ts > 0);
                let once_per_bar_close = payload
                    .get("oncePerBarClose")
                    .or_else(|| payload.get("once_per_bar_close"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let rule = self.alerts.add_rule_with_options(
                    title,
                    sym,
                    self.active_timeframe(),
                    condition,
                    AlertOptions {
                        fire_once,
                        cooldown_secs,
                        expires_at_ms,
                        once_per_bar_close,
                    },
                );
                self.storage_dirty = true;
                Ok(serde_json::to_value(rule)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "alerts:evaluate" => {
                let series = self.active_series()?;
                let is_bar_close = payload
                    .get("isBarClose")
                    .or_else(|| payload.get("is_bar_close"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let fired: Vec<AlertEvent> = self.alerts.evaluate_series_with_options(
                    &series,
                    is_bar_close,
                    self.sim_clock_ms,
                );
                if !fired.is_empty() {
                    self.storage_dirty = true;
                }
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
                let plan = self.plan_order_or_tradfi_quote(&sym, side, quantity)?;
                self.cached_plans.insert(plan.plan_id.clone(), plan.clone());
                Ok(serde_json::to_value(plan)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "router:executePaper" => {
                let order_type = OrderType::parse(
                    payload
                        .get("orderType")
                        .or_else(|| payload.get("order_type"))
                        .and_then(Value::as_str)
                        .unwrap_or("market"),
                )?;
                let time_in_force = TimeInForce::parse(
                    payload
                        .get("timeInForce")
                        .or_else(|| payload.get("time_in_force"))
                        .and_then(Value::as_str)
                        .unwrap_or("GTC"),
                )?;
                let reduce_only = payload
                    .get("reduceOnly")
                    .or_else(|| payload.get("reduce_only"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let post_only = payload
                    .get("postOnly")
                    .or_else(|| payload.get("post_only"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let trailing_offset_bps = payload
                    .get("trailingOffsetBps")
                    .or_else(|| payload.get("trailing_offset_bps"))
                    .and_then(Value::as_f64)
                    .or_else(|| {
                        payload
                            .get("trailingOffsetPct")
                            .or_else(|| payload.get("trailing_offset_pct"))
                            .and_then(Value::as_f64)
                            .map(|pct| pct * 100.0)
                    });
                let stop_loss = payload
                    .get("stopLoss")
                    .or_else(|| payload.get("stop_loss"))
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0);
                let take_profit = payload
                    .get("takeProfit")
                    .or_else(|| payload.get("take_profit"))
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0);

                if order_type != OrderType::Market {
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
                    let current_ref_px = || {
                        self.quotes
                            .get(sym.as_str())
                            .map(|q| q.last)
                            .or_else(|| self.liquidity.nbbo(&sym).ok().map(|n| n.mid_price))
                            .filter(|p| p.is_finite() && *p > 0.0)
                    };
                    let parse_pos_opt = |keys: &[&str], label: &str| -> GalerResult<Option<f64>> {
                        for key in keys {
                            if let Some(val) = payload.get(*key).filter(|v| !v.is_null()) {
                                let px = val.as_f64().ok_or_else(|| {
                                    GalerError::InvalidPayload(format!("{label} must be a number"))
                                })?;
                                if !px.is_finite() || px <= 0.0 {
                                    return Err(GalerError::InvalidPayload(format!(
                                        "{label} must be finite and > 0"
                                    )));
                                }
                                return Ok(Some(px));
                            }
                        }
                        Ok(None)
                    };

                    let explicit_limit = parse_pos_opt(&["limitPrice", "limit_price"], "limitPrice")?;
                    let explicit_trigger = parse_pos_opt(
                        &["triggerPrice", "stopPrice", "trigger_price", "stop_price"],
                        "triggerPrice",
                    )?;
                    let (trigger_price, limit_price) = match order_type {
                        OrderType::Limit => {
                            let lp = explicit_limit
                                .or(explicit_trigger)
                                .or_else(current_ref_px)
                                .ok_or_else(|| {
                                    GalerError::InvalidPayload(
                                        "missing 'limitPrice' and no current quote available"
                                            .to_owned(),
                                    )
                                })?;
                            (lp, Some(lp))
                        }
                        OrderType::Stop => {
                            let sp = explicit_trigger
                                .or(explicit_limit)
                                .or_else(current_ref_px)
                                .ok_or_else(|| {
                                    GalerError::InvalidPayload(
                                        "missing 'triggerPrice' and no current quote available"
                                            .to_owned(),
                                    )
                                })?;
                            (sp, None)
                        }
                        OrderType::StopLimit => {
                            let sp = explicit_trigger.or_else(current_ref_px).ok_or_else(|| {
                                GalerError::InvalidPayload(
                                    "stop-limit order requires 'triggerPrice' (or 'stopPrice')"
                                        .to_owned(),
                                )
                            })?;
                            let lp = explicit_limit.ok_or_else(|| {
                                GalerError::InvalidPayload(
                                    "stop-limit order requires 'limitPrice'".to_owned(),
                                )
                            })?;
                            (sp, Some(lp))
                        }
                        OrderType::TrailingStop => {
                            let anchor = explicit_trigger
                                .or(explicit_limit)
                                .or_else(current_ref_px)
                                .ok_or_else(|| {
                                    GalerError::InvalidPayload(
                                        "trailing-stop order requires a current quote or triggerPrice"
                                            .to_owned(),
                                    )
                                })?;
                            (anchor, None)
                        }
                        OrderType::Market => (0.0, None),
                    };

                    let nbbo_pair = self
                        .liquidity
                        .nbbo(&sym)
                        .ok()
                        .filter(|n| !n.is_crossed)
                        .map(|n| (n.best_bid, n.best_ask))
                        .or_else(|| {
                            self.quotes
                                .get(sym.as_str())
                                .filter(|q| q.bid > 0.0 && q.ask > 0.0 && q.ask >= q.bid)
                                .map(|q| (q.bid, q.ask))
                        });

                    if order_type == OrderType::Limit
                        && matches!(time_in_force, TimeInForce::Ioc | TimeInForce::Fok)
                    {
                        if post_only {
                            return Err(GalerError::RiskRejected(
                                "post-only cannot be combined with IOC/FOK time-in-force"
                                    .to_owned(),
                            ));
                        }
                        let marketable = nbbo_pair.is_some_and(|(bid, ask)| match side {
                            Side::Buy => trigger_price >= ask,
                            Side::Sell => trigger_price <= bid,
                        });
                        if !marketable {
                            return Ok(json!({
                                "status": "cancelled",
                                "timeInForce": time_in_force.as_str(),
                                "reason": format!(
                                    "{} limit order not immediately marketable",
                                    time_in_force.as_str()
                                ),
                            }));
                        }
                        let eff_qty = if reduce_only {
                            let open_qty = self
                                .router
                                .positions
                                .get(sym.as_str())
                                .map_or(0.0, |p| p.net_qty);
                            let reduces = match side {
                                Side::Sell => open_qty > 1e-12,
                                Side::Buy => open_qty < -1e-12,
                            };
                            if !reduces {
                                return Err(GalerError::RiskRejected(format!(
                                    "reduce-only {:?} order rejected: no opposing open position on {sym}",
                                    side
                                )));
                            }
                            qty.min(open_qty.abs())
                        } else {
                            qty
                        };
                        let plan = self.plan_order_or_tradfi_quote(&sym, side, eff_qty)?;
                        let receipt = self.router.execute_paper_with_brackets(
                            &plan,
                            stop_loss,
                            take_profit,
                            self.sim_clock_ms,
                        )?;
                        self.storage_dirty = true;
                        self.push_recent_fills(std::slice::from_ref(&receipt));
                        return serde_json::to_value(receipt)
                            .map_err(|e| GalerError::InvalidPayload(e.to_string()));
                    }

                    let pending = self.router.place_pro_pending_order(
                        ProOrderRequest {
                            instrument: sym,
                            side,
                            order_type,
                            quantity: qty,
                            trigger_price,
                            limit_price,
                            time_in_force,
                            reduce_only,
                            post_only,
                            trailing_offset_bps,
                            stop_loss,
                            take_profit,
                            timestamp_ms: self.sim_clock_ms,
                        },
                        nbbo_pair,
                    )?;
                    self.storage_dirty = true;
                    return Ok(json!({
                        "status": "working",
                        "order": pending,
                    }));
                }

                if post_only {
                    return Err(GalerError::RiskRejected(
                        "post-only is only valid for limit orders".to_owned(),
                    ));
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
                    let mut qty = payload.get("quantity").and_then(Value::as_f64).unwrap_or(0.25);
                    if reduce_only {
                        let open_qty = self
                            .router
                            .positions
                            .get(sym.as_str())
                            .map_or(0.0, |p| p.net_qty);
                        let reduces = match side {
                            Side::Sell => open_qty > 1e-12,
                            Side::Buy => open_qty < -1e-12,
                        };
                        if !reduces {
                            return Err(GalerError::RiskRejected(format!(
                                "reduce-only {:?} order rejected: no opposing open position on {sym}",
                                side
                            )));
                        }
                        qty = qty.min(open_qty.abs());
                    }
                    self.plan_order_or_tradfi_quote(&sym, side, qty)?
                };
                if time_in_force == TimeInForce::Fok && (plan.filled_qty + 1e-9) < plan.requested_qty
                {
                    return Err(GalerError::RiskRejected(
                        "FOK order could not be filled in full".to_owned(),
                    ));
                }
                let receipt = self.router.execute_paper_with_brackets(
                    &plan,
                    stop_loss,
                    take_profit,
                    self.sim_clock_ms,
                )?;
                self.storage_dirty = true;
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
                if cancelled {
                    self.storage_dirty = true;
                }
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
                let receipt = if !is_crypto_instrument(&sym)
                    && self.liquidity.books_for(&sym).is_empty()
                    && let Some(q) = self.quotes.get(sym.as_str()).cloned()
                {
                    let venue_hint = sym
                        .exchange_part()
                        .map(str::to_ascii_lowercase)
                        .unwrap_or_else(|| "paper".to_owned());
                    self.router.close_position_at_quote(
                        &sym,
                        q.bid,
                        q.ask,
                        &venue_hint,
                        self.sim_clock_ms,
                    )?
                } else {
                    self.router.close_position_market(
                        &self.liquidity,
                        &sym,
                        self.sim_clock_ms,
                    )?
                };
                self.storage_dirty = true;
                self.push_recent_fills(std::slice::from_ref(&receipt));
                Ok(serde_json::to_value(receipt)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "router:modifyPositionSlTp" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let parse_opt_price = |camel: &str, snake: &str| -> GalerResult<Option<Option<f64>>> {
                    match payload.get(camel).or_else(|| payload.get(snake)) {
                        None => Ok(None),
                        Some(Value::Null) => Ok(Some(None)),
                        Some(v) => {
                            let px = v.as_f64().ok_or_else(|| {
                                GalerError::InvalidPayload(format!(
                                    "{camel} must be a number or null"
                                ))
                            })?;
                            Ok(Some(Some(px)))
                        }
                    }
                };
                let sl_update = parse_opt_price("stopLoss", "stop_loss")?;
                let tp_update = parse_opt_price("takeProfit", "take_profit")?;
                let pos = self
                    .router
                    .modify_position_sl_tp(&sym, sl_update, tp_update)?;
                self.storage_dirty = true;
                Ok(json!({ "ok": true, "position": pos }))
            }
            "router:partialClose" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let open_abs = self
                    .router
                    .positions
                    .get(sym.as_str())
                    .filter(|p| p.net_qty.abs() > 1e-12)
                    .map(|p| p.net_qty.abs())
                    .ok_or_else(|| {
                        GalerError::NotFound(format!("no open paper position for {sym}"))
                    })?;
                let close_qty = if let Some(qty) = payload.get("quantity").and_then(Value::as_f64) {
                    qty
                } else if let Some(pct) = payload
                    .get("percent")
                    .or_else(|| payload.get("pct"))
                    .and_then(Value::as_f64)
                {
                    if !pct.is_finite() || pct <= 0.0 || pct > 100.0 {
                        return Err(GalerError::InvalidPayload(
                            "percent must be in (0, 100]".to_owned(),
                        ));
                    }
                    open_abs * (pct / 100.0)
                } else {
                    open_abs * 0.5
                };
                let quote_fallback_owned = if !is_crypto_instrument(&sym)
                    && self.liquidity.books_for(&sym).is_empty()
                {
                    self.quotes.get(sym.as_str()).map(|q| {
                        let venue = sym
                            .exchange_part()
                            .map(str::to_ascii_lowercase)
                            .unwrap_or_else(|| "paper".to_owned());
                        (q.bid, q.ask, venue)
                    })
                } else {
                    None
                };
                let quote_fallback = quote_fallback_owned
                    .as_ref()
                    .map(|(bid, ask, venue)| (*bid, *ask, venue.as_str()));
                let receipt = self.router.partial_close_position(
                    &self.liquidity,
                    &sym,
                    close_qty,
                    quote_fallback,
                    self.sim_clock_ms,
                )?;
                self.storage_dirty = true;
                self.push_recent_fills(std::slice::from_ref(&receipt));
                Ok(serde_json::to_value(receipt)
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?)
            }
            "router:reversePosition" => {
                let sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(InstrumentId::new)
                    .transpose()?
                    .or_else(|| self.active_symbol())
                    .ok_or_else(|| GalerError::NotFound("no active symbol".to_owned()))?;
                let quote_fallback_owned = if !is_crypto_instrument(&sym)
                    && self.liquidity.books_for(&sym).is_empty()
                {
                    self.quotes.get(sym.as_str()).map(|q| {
                        let venue = sym
                            .exchange_part()
                            .map(str::to_ascii_lowercase)
                            .unwrap_or_else(|| "paper".to_owned());
                        (q.bid, q.ask, venue)
                    })
                } else {
                    None
                };
                let quote_fallback = quote_fallback_owned
                    .as_ref()
                    .map(|(bid, ask, venue)| (*bid, *ask, venue.as_str()));
                let receipt = self.router.reverse_position(
                    &self.liquidity,
                    &sym,
                    quote_fallback,
                    self.sim_clock_ms,
                )?;
                self.storage_dirty = true;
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
                // Honest feed state: synthetic sine-wave ticks NEVER masquerade as live market data!
                self.feed_status = FeedStatus::Simulated;
                self.live_feed_source = "Simulated · Synthetic Drift".to_owned();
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
                                if is_crypto_instrument(&series.instrument) {
                                    let _ = seed_multi_venue_liquidity(
                                        &mut self.liquidity,
                                        &series.instrument,
                                        q.last,
                                        self.sim_clock_ms,
                                    );
                                }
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
                let fired =
                    self.alerts
                        .evaluate_series_with_options(&active, false, self.sim_clock_ms);
                if executed_fills > 0 || !fired.is_empty() {
                    self.storage_dirty = true;
                }
                self.push_alert_toasts(&fired);
                Ok(json!({
                    "ok": true,
                    "tick": self.tick_counter,
                    "updatedSeries": updated,
                    "firedAlerts": fired.len(),
                    "executedFills": executed_fills,
                    "feedStatus": self.feed_status,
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
                    self.feed_status = Self::infer_feed_status_from_label(label);
                }
                if payload.get("clearToasts").and_then(Value::as_bool) == Some(true) {
                    self.fired_alert_toasts.clear();
                }
                let recent_trades_count: usize =
                    self.recent_trades.values().map(Vec::len).sum();
                Ok(json!({
                    "ok": true,
                    "liveFeedSource": self.live_feed_source,
                    "feedStatus": self.feed_status,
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
                "feedStatus": self.feed_status,
                "storageDirty": self.storage_dirty,
                "storageWarning": self.last_storage_warning,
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
                self.storage_dirty = true;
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
                self.storage_dirty = true;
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
                self.storage_dirty = true;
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
                self.storage_dirty = true;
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
                self.storage_dirty = true;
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
                    if let Some(wl) = self.workspace.active_watchlist_mut()
                        && !wl.symbols.contains(&sym)
                    {
                        wl.symbols.push(sym);
                    }
                }
                if let Some(rem_sym) = payload.get("removeSymbol").and_then(Value::as_str)
                    && let Some(wl) = self.workspace.active_watchlist_mut()
                {
                    wl.symbols.retain(|s| s.as_str() != rem_sym);
                    wl.flags.remove(rem_sym);
                }
                self.storage_dirty = true;
                Ok(json!({ "ok": true }))
            }
            "watchlists:create" => {
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if name.is_empty() {
                    return Err(GalerError::InvalidPayload(
                        "watchlist name cannot be empty".to_owned(),
                    ));
                }
                let mut symbols = Vec::new();
                if let Some(arr) = payload.get("symbols").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(raw) = item.as_str() {
                            let sym = InstrumentId::new(raw)?;
                            if !symbols.contains(&sym) {
                                symbols.push(sym);
                            }
                        }
                    }
                }
                let mut seq = self.workspace.watchlists.len().saturating_add(1);
                let id = loop {
                    let candidate = format!("wl-{seq}");
                    if !self.workspace.watchlists.iter().any(|w| w.id == candidate) {
                        break candidate;
                    }
                    seq = seq.saturating_add(1);
                };
                self.push_undo();
                let wl = Watchlist {
                    id: id.clone(),
                    name,
                    symbols,
                    flags: BTreeMap::new(),
                };
                self.workspace.watchlists.push(wl.clone());
                self.workspace.active_watchlist_id = id;
                Ok(json!({
                    "ok": true,
                    "watchlist": wl,
                    "activeWatchlistId": self.workspace.active_watchlist_id,
                }))
            }
            "watchlists:rename" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.workspace.active_watchlist_id.clone());
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if name.is_empty() {
                    return Err(GalerError::InvalidPayload(
                        "watchlist name cannot be empty".to_owned(),
                    ));
                }
                if !self.workspace.watchlists.iter().any(|w| w.id == id) {
                    return Err(GalerError::NotFound(format!("watchlist not found: {id}")));
                }
                self.push_undo();
                if let Some(wl) = self.workspace.watchlists.iter_mut().find(|w| w.id == id) {
                    wl.name = name.clone();
                }
                Ok(json!({ "ok": true, "id": id, "name": name }))
            }
            "watchlists:delete" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.workspace.active_watchlist_id.clone());
                if self.workspace.watchlists.len() <= 1 {
                    return Ok(json!({ "ok": false, "reason": "cannot delete last watchlist" }));
                }
                if !self.workspace.watchlists.iter().any(|w| w.id == id) {
                    return Err(GalerError::NotFound(format!("watchlist not found: {id}")));
                }
                self.push_undo();
                self.workspace.watchlists.retain(|w| w.id != id);
                if self.workspace.active_watchlist_id == id
                    && let Some(first) = self.workspace.watchlists.first()
                {
                    self.workspace.active_watchlist_id = first.id.clone();
                }
                Ok(json!({
                    "ok": true,
                    "deletedId": id,
                    "activeWatchlistId": self.workspace.active_watchlist_id,
                    "count": self.workspace.watchlists.len(),
                }))
            }
            "watchlists:select" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'id'".to_owned()))?;
                if !self.workspace.watchlists.iter().any(|w| w.id == id) {
                    return Err(GalerError::NotFound(format!("watchlist not found: {id}")));
                }
                self.workspace.active_watchlist_id = id.to_owned();
                self.storage_dirty = true;
                Ok(json!({ "ok": true, "activeWatchlistId": self.workspace.active_watchlist_id }))
            }
            "watchlists:setFlag" => {
                let raw_sym = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'symbol'".to_owned()))?;
                let sym = InstrumentId::new(raw_sym)?;
                let flag = payload
                    .get("flag")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty() && s != "none" && s != "clear");
                let target_id = payload
                    .get("watchlistId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.workspace.active_watchlist_id.clone());
                if !self.workspace.watchlists.iter().any(|w| w.id == target_id) {
                    return Err(GalerError::NotFound(format!(
                        "watchlist not found: {target_id}"
                    )));
                }
                self.push_undo();
                if let Some(wl) = self.workspace.watchlists.iter_mut().find(|w| w.id == target_id) {
                    if let Some(ref color) = flag {
                        wl.flags.insert(sym.as_str().to_owned(), color.clone());
                    } else {
                        wl.flags.remove(sym.as_str());
                    }
                }
                Ok(json!({
                    "ok": true,
                    "watchlistId": target_id,
                    "symbol": sym.as_str(),
                    "flag": flag,
                }))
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
                self.storage_dirty = true;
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
                let trade_id = payload
                    .get("tradeId")
                    .or_else(|| payload.get("trade_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let realized_pnl = payload
                    .get("realizedPnl")
                    .or_else(|| payload.get("realized_pnl"))
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite());
                self.push_undo();
                let mut seq = self.workspace.journal_entries.len().saturating_add(1);
                let id = loop {
                    let candidate = format!("jrn-{seq:03}");
                    if !self
                        .workspace
                        .journal_entries
                        .iter()
                        .any(|e| e.id == candidate)
                    {
                        break candidate;
                    }
                    seq = seq.saturating_add(1);
                };
                let entry = galer_workspace::JournalEntry {
                    id: id.clone(),
                    timestamp_ms: self.sim_clock_ms,
                    symbol: sym,
                    tag,
                    note,
                    trade_id,
                    realized_pnl,
                };
                self.workspace.journal_entries.push(entry.clone());
                Ok(json!({ "ok": true, "id": id, "entry": entry }))
            }
            "journal:edit" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'id'".to_owned()))?;
                if !self.workspace.journal_entries.iter().any(|e| e.id == id) {
                    return Err(GalerError::NotFound(format!("journal entry not found: {id}")));
                }
                let new_note = if let Some(raw) = payload.get("note").and_then(Value::as_str) {
                    let trimmed = raw.trim().to_owned();
                    if trimmed.is_empty() {
                        return Err(GalerError::InvalidPayload(
                            "journal note cannot be empty".to_owned(),
                        ));
                    }
                    Some(trimmed)
                } else {
                    None
                };
                let new_tag = payload
                    .get("tag")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let new_symbol = payload
                    .get("symbol")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let new_trade_id = match payload
                    .get("tradeId")
                    .or_else(|| payload.get("trade_id"))
                {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(v) => Some(
                        v.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                    ),
                };
                let new_pnl = match payload
                    .get("realizedPnl")
                    .or_else(|| payload.get("realized_pnl"))
                {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(v) => {
                        let pnl = v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| {
                            GalerError::InvalidPayload(
                                "realizedPnl must be a finite number or null".to_owned(),
                            )
                        })?;
                        Some(Some(pnl))
                    }
                };
                self.push_undo();
                let mut updated_entry = None;
                if let Some(entry) = self
                    .workspace
                    .journal_entries
                    .iter_mut()
                    .find(|e| e.id == id)
                {
                    if let Some(n) = new_note {
                        entry.note = n;
                    }
                    if let Some(t) = new_tag {
                        entry.tag = t;
                    }
                    if let Some(s) = new_symbol {
                        entry.symbol = s;
                    }
                    if let Some(tid) = new_trade_id {
                        entry.trade_id = tid;
                    }
                    if let Some(pnl) = new_pnl {
                        entry.realized_pnl = pnl;
                    }
                    updated_entry = Some(entry.clone());
                }
                Ok(json!({ "ok": true, "id": id, "entry": updated_entry }))
            }
            "journal:delete" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GalerError::InvalidPayload("missing 'id'".to_owned()))?;
                if !self.workspace.journal_entries.iter().any(|e| e.id == id) {
                    return Ok(json!({
                        "ok": false,
                        "id": id,
                        "remaining": self.workspace.journal_entries.len(),
                    }));
                }
                self.push_undo();
                self.workspace.journal_entries.retain(|e| e.id != id);
                Ok(json!({
                    "ok": true,
                    "id": id,
                    "remaining": self.workspace.journal_entries.len(),
                }))
            }
            "pine:updateScript" => {
                let src = payload
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                self.workspace.pine_script_source = src;
                self.storage_dirty = true;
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

        // Repeatedly feeding the SAME bar must NOT spam duplicate alert toasts!
        let count_after_first = engine.fired_alert_toasts.len();
        for _ in 0..10 {
            let dup = engine.ingest_live_feed(LiveFeedIngest {
                instrument: inst.clone(),
                timeframe: Timeframe::M15,
                series: Some(live_series.clone()),
                books: Vec::new(),
                quote: None,
                live_trades: Vec::new(),
                source_label: "Binance Public Live WS".to_owned(),
            });
            assert!(dup.is_empty(), "repeated ticks on same bar must not re-fire alert");
        }
        assert_eq!(engine.fired_alert_toasts.len(), count_after_first);

        // Trigger 25 genuine fresh breakout crossings across advancing bars to verify toast cap at 20
        let mut t = 1_766_050_484_000_i64;
        for _ in 0..25 {
            t += 900_000;
            live_series
                .push(Bar::new(t, 104_200.0, 104_300.0, 103_400.0, 103_500.0, 100.0).unwrap())
                .unwrap();
            let _ = engine.ingest_live_feed(LiveFeedIngest {
                instrument: inst.clone(),
                timeframe: Timeframe::M15,
                series: Some(live_series.clone()),
                books: Vec::new(),
                quote: None,
                live_trades: Vec::new(),
                source_label: "Binance Public Live WS".to_owned(),
            });
            t += 900_000;
            live_series
                .push(Bar::new(t, 103_500.0, 105_200.0, 103_400.0, 105_000.0, 120.0).unwrap())
                .unwrap();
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

    #[test]
    fn ws_trade_batch_alerts_have_zero_tick_spam_and_alerts_create_respects_fire_once() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let tf = Timeframe::M15;
        engine.alerts.rules.clear();
        let _ = engine.take_storage_dirty();

        // 1. Default alerts:create defaults to fire_once = true and marks storage dirty
        let created_once = engine
            .dispatch(
                "alerts:create",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "condition": "price-above",
                    "price": 100_000.0,
                    "title": "Once > 100k"
                }),
            )
            .unwrap();
        assert_eq!(created_once.get("fire_once").and_then(Value::as_bool), Some(true));
        assert!(engine.take_storage_dirty());

        // 2. Explicit fireOnce = false creates recurring rule with per-bar + edge dedupe
        let created_rec = engine
            .dispatch(
                "alerts:create",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "condition": "price-above",
                    "price": 100_000.0,
                    "title": "Recurring > 100k",
                    "fireOnce": false
                }),
            )
            .unwrap();
        assert_eq!(created_rec.get("fire_once").and_then(Value::as_bool), Some(false));
        assert!(engine.take_storage_dirty());

        // Feed 15 rapid WS trade batches above 100_000 inside the SAME bar -> each rule fires ONCE (2 total, zero tick spam)
        let start_bar = engine.ensure_series(&inst, tf).unwrap().last().unwrap();
        let mut total_fired = 0_usize;
        for i in 0..15_i64 {
            let px = 100_100.0 + (i as f64) * 5.0;
            let sum = TradeBatchSummary {
                instrument: inst.clone(),
                high: px + 2.0,
                low: px - 2.0,
                close: px,
                total_volume: 0.5,
                last_timestamp_ms: start_bar.time_ms + 1_000 + i * 50,
                trade_count: 1,
            };
            let (evs, _) = engine.ingest_ws_trade_batch(&inst, tf, &[], Some(&sum), false);
            total_fired += evs.len();
        }
        assert_eq!(total_fired, 2, "must fire once per rule with zero WS tick spam");
        assert!(engine.take_storage_dirty(), "fired alerts must mark engine storage_dirty");
        // fire_once rule is now inactive, recurring rule remains active
        assert!(!engine.alerts.rules.first().unwrap().active);
        assert!(engine.alerts.rules.get(1).unwrap().active);
    }

    #[test]
    fn market_tick_reports_simulated_never_live_and_tradfi_has_no_fake_crypto_l2() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // Starts honest Offline, never Live
        assert_eq!(engine.feed_status(), FeedStatus::Offline);
        assert!(!engine.is_feed_live());

        // TradFi equities have ZERO fake crypto L2 order books; crypto has seeded books
        assert!(
            engine.liquidity.books_for(&nvda).is_empty(),
            "NASDAQ:NVDA must not have fake crypto L2 books after new_seeded"
        );
        assert!(!engine.liquidity.books_for(&btc).is_empty());

        // Synthetic market:tick transitions honestly to Simulated, NEVER Live, and NEVER injects crypto L2 onto NVDA
        let tick_res = engine.dispatch("market:tick", json!({})).unwrap();
        assert_eq!(engine.feed_status(), FeedStatus::Simulated);
        assert!(!engine.is_feed_live());
        assert_eq!(
            tick_res.get("feedStatus").and_then(Value::as_str),
            Some("simulated")
        );
        assert!(engine.liquidity.books_for(&nvda).is_empty());

        // Live TradFi snapshot (Yahoo Finance) with no L2 books transitions to Live without injecting crypto L2
        let mut nvda_series = BarSeries::new(nvda.clone(), Timeframe::M15);
        nvda_series
            .push(Bar::new(1_766_050_500_000, 142.0, 143.5, 141.8, 143.2, 500_000.0).unwrap())
            .unwrap();
        let _ = engine.ingest_live_snapshot(LiveVenueFeedSnapshot {
            instrument: nvda.clone(),
            timeframe: Timeframe::M15,
            series: Some(nvda_series),
            books: Vec::new(),
            trades: Vec::new(),
            quote: None,
            source_label: "Live · Yahoo Finance".to_owned(),
            live: true,
        });
        assert_eq!(engine.feed_status(), FeedStatus::Live);
        assert!(engine.is_feed_live());
        assert!(
            engine.liquidity.books_for(&nvda).is_empty(),
            "ingest_live_snapshot must NEVER inject fake crypto L2 onto TradFi symbols"
        );

        // Paper planning on TradFi still succeeds honestly via L1 quote fallback
        let nvda_plan = engine
            .dispatch(
                "router:plan",
                json!({ "symbol": "NASDAQ:NVDA", "side": "buy", "quantity": 5.0 }),
            )
            .unwrap();
        assert_eq!(
            nvda_plan
                .get("legs")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|l| l.get("venue"))
                .and_then(Value::as_str),
            Some("nasdaq")
        );
    }

    #[test]
    fn storage_dirty_flag_tracks_ws_fills_sl_tp_and_alert_mutations() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        assert!(!engine.is_storage_dirty());

        // 1. Alert toggle & delete set storage_dirty
        let rule_id = engine.alerts.rules.first().unwrap().id.clone();
        assert_eq!(engine.toggle_alert_rule(&rule_id), Some(false));
        assert!(engine.take_storage_dirty());
        assert!(!engine.take_storage_dirty());

        assert!(engine.remove_alert_rule(&rule_id));
        assert!(engine.take_storage_dirty());

        // 2. Live WS fill and SL/TP trigger both set storage_dirty
        let _ = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.25,
                    "orderType": "limit",
                    "limitPrice": 90_000.0,
                    "stopLoss": 88_000.0,
                    "takeProfit": 96_000.0
                }),
            )
            .unwrap();
        assert!(engine.take_storage_dirty());

        let base_ts = engine.sim_clock_ms + 900_000;
        let (_, fills) = engine.ingest_ws_bar(
            &inst,
            Timeframe::M15,
            Bar::new(base_ts, 90_500.0, 90_600.0, 89_500.0, 89_800.0, 20.0).unwrap(),
        );
        assert_eq!(fills.len(), 1);
        assert!(engine.take_storage_dirty(), "live WS limit fill must set storage_dirty");

        // Trigger TP close via WS trade
        engine.ingest_ws_trade(
            &inst,
            json!({ "price": 96_500.0, "quantity": 0.2, "timestamp_ms": base_ts + 5_000 }),
        );
        assert!(engine.take_storage_dirty(), "SL/TP trigger via WS trade must set storage_dirty");
    }

    #[test]
    fn prepend_historical_bars_merges_dedupes_and_prefers_existing_live_bars() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let tf = Timeframe::M15;
        let step_ms = i64::from(tf.seconds) * 1_000;

        let initial = engine.ensure_series(&inst, tf).unwrap().clone();
        let initial_len = initial.len();
        let first_bar = initial.get(0).unwrap();

        // Prepare 3 strictly older bars + 1 overlapping bar with a different close price
        let older_bars = vec![
            Bar::new(first_bar.time_ms - 3 * step_ms, 80_000.0, 80_100.0, 79_900.0, 80_050.0, 12.0).unwrap(),
            Bar::new(first_bar.time_ms - 2 * step_ms, 80_050.0, 80_200.0, 80_000.0, 80_150.0, 15.0).unwrap(),
            Bar::new(first_bar.time_ms - step_ms, 80_150.0, 80_300.0, 80_100.0, 80_250.0, 18.0).unwrap(),
            Bar::new(first_bar.time_ms, 1.0, 2.0, 0.5, 1.5, 1.0).unwrap(),
        ];

        let added = engine
            .prepend_historical_bars(&inst, tf, older_bars)
            .unwrap();
        assert_eq!(added, 3);

        let merged = engine.ensure_series(&inst, tf).unwrap();
        assert_eq!(merged.len(), initial_len + 3);
        assert_eq!(merged.get(0).unwrap().time_ms, first_bar.time_ms - 3 * step_ms);
        // Existing bar must be preserved over duplicate older bar at `first_bar.time_ms`
        assert!(
            (merged.get(3).unwrap().close - first_bar.close).abs() < 1e-9,
            "existing bar must take precedence on timestamp overlap"
        );
    }

    #[test]
    fn dom_delta_tracker_accumulates_real_trades_and_resets() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        let trades = vec![
            LiveTradeTick {
                id: "t1".to_owned(),
                price: 95_000.0,
                quantity: 1.5,
                is_buyer_maker: false, // aggressive buy
                timestamp_ms: engine.sim_clock_ms + 1_000,
                venue: "binance".to_owned(),
            },
            LiveTradeTick {
                id: "t2".to_owned(),
                price: 95_000.0,
                quantity: 0.4,
                is_buyer_maker: true, // aggressive sell
                timestamp_ms: engine.sim_clock_ms + 1_100,
                venue: "bybit".to_owned(),
            },
        ];
        let summary = TradeBatchSummary {
            instrument: inst.clone(),
            high: 95_000.0,
            low: 95_000.0,
            close: 95_000.0,
            total_volume: 1.9,
            last_timestamp_ms: engine.sim_clock_ms + 1_100,
            trade_count: 2,
        };
        let _ = engine.ingest_ws_trade_batch(&inst, Timeframe::M15, &trades, Some(&summary), true);

        let delta = engine.dom_delta_at_level(&inst, 95_000.0, 1.0);
        assert!((delta.bought_qty - 1.5).abs() < 1e-9);
        assert!((delta.sold_qty - 0.4).abs() < 1e-9);
        assert!((delta.net_delta() - 1.1).abs() < 1e-9);
        assert!(!engine.dom_deltas_for(&inst).is_empty());

        engine.reset_dom_delta(&inst);
        assert!(engine.dom_deltas_for(&inst).is_empty());
        assert_eq!(engine.dom_delta_at_level(&inst, 95_000.0, 1.0).total_volume(), 0.0);
    }

    #[test]
    fn wave2_pro_orders_modify_sl_tp_partial_close_and_reverse_commands() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // 1. Open long position via Market order
        let open_res = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.6,
                    "orderType": "market",
                    "timeInForce": "FOK"
                }),
            )
            .unwrap();
        assert_eq!(open_res.get("mode").and_then(Value::as_str), Some("paper"));

        // 2. Modify SL/TP on open position, then clear TP only
        let mod1 = engine
            .dispatch(
                "router:modifyPositionSlTp",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "stopLoss": 82_000.0,
                    "takeProfit": 115_000.0
                }),
            )
            .unwrap();
        assert_eq!(mod1.get("ok").and_then(Value::as_bool), Some(true));
        {
            let pos = engine.router.positions.get(inst.as_str()).unwrap();
            assert_eq!(pos.stop_loss, Some(82_000.0));
            assert_eq!(pos.take_profit, Some(115_000.0));
        }
        let _ = engine
            .dispatch(
                "router:modifyPositionSlTp",
                json!({ "symbol": "BINANCE:BTCUSDT", "takeProfit": null }),
            )
            .unwrap();
        {
            let pos = engine.router.positions.get(inst.as_str()).unwrap();
            assert_eq!(pos.stop_loss, Some(82_000.0));
            assert_eq!(pos.take_profit, None);
        }

        // 3. Partial close 50% (0.6 -> 0.3)
        let _ = engine
            .dispatch(
                "router:partialClose",
                json!({ "symbol": "BINANCE:BTCUSDT", "percent": 50.0 }),
            )
            .unwrap();
        assert!((engine.router.positions.get(inst.as_str()).unwrap().net_qty - 0.3).abs() < 1e-9);

        // 4. Reverse position (+0.3 -> -0.3)
        let _ = engine
            .dispatch("router:reversePosition", json!({ "symbol": "BINANCE:BTCUSDT" }))
            .unwrap();
        assert!((engine.router.positions.get(inst.as_str()).unwrap().net_qty + 0.3).abs() < 1e-9);

        // 5. Place Stop-Limit and Trailing-Stop orders
        let sl_ord = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.2,
                    "orderType": "stop-limit",
                    "triggerPrice": 102_000.0,
                    "limitPrice": 102_500.0,
                    "reduceOnly": true
                }),
            )
            .unwrap();
        assert_eq!(sl_ord.get("status").and_then(Value::as_str), Some("working"));

        let trail_ord = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.2,
                    "orderType": "trailing-stop",
                    "trailingOffsetBps": 150.0
                }),
            )
            .unwrap();
        assert_eq!(trail_ord.get("status").and_then(Value::as_str), Some("working"));
        assert_eq!(engine.router.pending_orders.len(), 2);

        // 6. Non-marketable IOC limit order cancels immediately without resting
        let ioc_cancel = engine
            .dispatch(
                "router:executePaper",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "side": "buy",
                    "quantity": 0.1,
                    "orderType": "limit",
                    "limitPrice": 100.0,
                    "timeInForce": "IOC"
                }),
            )
            .unwrap();
        assert_eq!(ioc_cancel.get("status").and_then(Value::as_str), Some("cancelled"));
        assert_eq!(engine.router.pending_orders.len(), 2);
    }

    #[test]
    fn wave2_watchlists_crud_flags_and_journal_edit_delete_link() {
        let mut engine = GalerEngine::new_seeded().unwrap();

        // Watchlist create -> select -> addSymbol -> setFlag -> rename -> delete
        let created = engine
            .dispatch(
                "watchlists:create",
                json!({ "name": "Macro Swing", "symbols": ["NASDAQ:NVDA"] }),
            )
            .unwrap();
        let wl_id = created
            .get("watchlist")
            .and_then(|w| w.get("id"))
            .and_then(Value::as_str)
            .unwrap()
            .to_owned();
        assert_eq!(engine.workspace.active_watchlist_id, wl_id);

        engine
            .dispatch(
                "watchlist:config",
                json!({ "addSymbol": "BINANCE:SOLUSDT" }),
            )
            .unwrap();
        assert_eq!(engine.workspace.active_watchlist().unwrap().symbols.len(), 2);

        engine
            .dispatch(
                "watchlists:setFlag",
                json!({ "symbol": "NASDAQ:NVDA", "flag": "green" }),
            )
            .unwrap();
        assert_eq!(
            engine
                .workspace
                .active_watchlist()
                .unwrap()
                .flags
                .get("NASDAQ:NVDA")
                .map(String::as_str),
            Some("green")
        );

        engine
            .dispatch(
                "watchlists:rename",
                json!({ "id": wl_id, "name": "Alpha Swing" }),
            )
            .unwrap();
        assert_eq!(engine.workspace.active_watchlist().unwrap().name, "Alpha Swing");

        let del = engine
            .dispatch("watchlists:delete", json!({ "id": wl_id }))
            .unwrap();
        assert_eq!(del.get("ok").and_then(Value::as_bool), Some(true));
        assert_ne!(engine.workspace.active_watchlist_id, wl_id);

        // Journal add with tradeId + realizedPnl -> edit -> delete
        let j_add = engine
            .dispatch(
                "journal:add",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "tag": "Breakout",
                    "note": "Initial breakout thesis",
                    "tradeId": "rcpt-000001",
                    "realizedPnl": 425.5
                }),
            )
            .unwrap();
        let j_id = j_add.get("id").and_then(Value::as_str).unwrap().to_owned();
        let added_entry = engine
            .workspace
            .journal_entries
            .iter()
            .find(|e| e.id == j_id)
            .unwrap();
        assert_eq!(added_entry.trade_id.as_deref(), Some("rcpt-000001"));
        assert_eq!(added_entry.realized_pnl, Some(425.5));

        engine
            .dispatch(
                "journal:edit",
                json!({
                    "id": j_id,
                    "note": "Updated post-trade review",
                    "tag": "Reviewed",
                    "realizedPnl": 510.25
                }),
            )
            .unwrap();
        let edited_entry = engine
            .workspace
            .journal_entries
            .iter()
            .find(|e| e.id == j_id)
            .unwrap();
        assert_eq!(edited_entry.note, "Updated post-trade review");
        assert_eq!(edited_entry.tag, "Reviewed");
        assert_eq!(edited_entry.realized_pnl, Some(510.25));

        let j_del = engine
            .dispatch("journal:delete", json!({ "id": j_id }))
            .unwrap();
        assert_eq!(j_del.get("ok").and_then(Value::as_bool), Some(true));
        assert!(!engine.workspace.journal_entries.iter().any(|e| e.id == j_id));
    }

    #[test]
    fn wave2_alert_cooldown_expiry_and_bar_close_dispatch() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let tf = Timeframe::M15;
        engine.alerts.rules.clear();

        let created = engine
            .dispatch(
                "alerts:create",
                json!({
                    "symbol": "BINANCE:BTCUSDT",
                    "condition": "price-above",
                    "price": 100_000.0,
                    "title": "Bar-close Breakout",
                    "fireOnce": false,
                    "cooldownSecs": 60,
                    "oncePerBarClose": true
                }),
            )
            .unwrap();
        assert_eq!(created.get("once_per_bar_close").and_then(Value::as_bool), Some(true));
        assert_eq!(created.get("cooldown_secs").and_then(Value::as_u64), Some(60));

        let ts = engine.sim_clock_ms + 900_000;
        // Intrabar update (is_closed = false) must NOT trigger once_per_bar_close alert
        let (evs_open, _) = engine.ingest_ws_bar_closed(
            &inst,
            tf,
            Bar::new(ts, 99_500.0, 101_000.0, 99_400.0, 100_800.0, 10.0).unwrap(),
            false,
        );
        assert!(evs_open.is_empty());

        // Bar close (is_closed = true) triggers cleanly
        let (evs_closed, _) = engine.ingest_ws_bar_closed(
            &inst,
            tf,
            Bar::new(ts, 99_500.0, 101_000.0, 99_400.0, 100_800.0, 12.0).unwrap(),
            true,
        );
        assert_eq!(evs_closed.len(), 1);
    }
}
