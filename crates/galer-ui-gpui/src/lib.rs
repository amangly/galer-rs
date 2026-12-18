//! Pure-Rust GPUI workstation frontend for GALER (Global Agentic Liquidity & Execution Router).
//!
//! Pixel-aligned to the verified Vela component layout (`docs/ui-parity-matrix.md`):
//! - Unified `#151619` obsidian surfaces with `1px` `#2A2B30` hairline chrome
//! - `36px` Top App Header (`GALER` mark, `✦ Quant` toggle, workspace tabs, BYOS ACP badge)
//! - Collapsible Left `#quant-chat` ACP v1 BYO-Subscription AI column
//! - `39px` Chart Top Toolbar + `48px` Left Drawing Rail (white inverted active tile)
//! - Multi-cell GPU `canvas()` Chart Host with faint center watermark, floating OHLCV HUD,
//!   numeric right price axis + live colored price/countdown badge, numeric bottom time axis,
//!   optional RSI-14 oscillator subpane, and `36px` Bottom Range & UTC Clock Bar
//! - Collapsible `296px` Right Dock (`#quant-widgets`: Order Book `Book|DOM|Trades`, Watchlist +
//!   Research, Order Panel Smart Router, Alerts, Journal, Pine Editor, Object Tree, Data Window, Tables)
//! - `48px` Far-Right Vertical Icon Rail (12 icons + real PNG snapshot export)
//!
//! Every interactive control routes through [`GalerWorkstationView::dispatch_command`]
//! (verified by `cargo xtask panel-commands`).

mod chart;
mod icons;
pub mod input;
mod panels;
pub mod popovers;
pub mod state;

use crate::chart::{
    CanvasPaintData, OscillatorLine, RsiPaintData, compute_measure_badge, format_price,
    hit_test_drawing, paint_gpui_chart, paint_rsi_subpane, to_gpui_rgba,
};
use crate::icons::{IconKind, galer_logo, icon};
use crate::state::{
    AgentSetupTab, AlertConditionKind, CanvasDrawing, CaptureRect, CompareOverlay, ConnectAgentTab,
    IndicatorCategoryTab, InputStore, InputTarget, MeasureOverlay, OrderTicketState,
    PendingDrawing, PopoverKind, QuantPanelView, SettingsTab, SymbolClassTab, WorkflowsScopeTab,
};
use galer_acp::{
    AcpAgent, AcpChatEntry, AgentOrchestrator, AgentProviderInfo, AsyncPromptPrep,
    JsonRpcRequest, discover_subscription_agents,
};
use galer_data::{
    LiveStreamHandle, fetch_live_24h_quotes, fetch_live_instrument_snapshot, fetch_live_klines,
    fetch_live_secondary_venue_books, fetch_live_symbol_search, fetch_live_ticker_news,
    start_live_ws_stream,
};
use galer_drawings::{ChartPoint, DrawingKind, catalog as drawing_catalog};
use galer_engine::GalerEngine;
use galer_render_cpu::{ChartScene, render_chart_cpu};
use galer_router::RoutePlan;
use galer_storage::GalerStorage;
use galer_theme::{Rgba8, ThemePalette, palette_for};
use galer_types::{Bar, ColorScheme, DrawingMode, PriceStyle, SnapMode, Timeframe, ViewMode};
use galer_workspace::GridLayout;
use gpui::{
    Bounds, Context, CursorStyle, FontWeight, IntoElement, KeyDownEvent, MouseDownEvent,
    MouseMoveEvent, Pixels, Render, ScrollDelta, ScrollEvent, SharedString, Window, canvas, div,
    prelude::*, px, relative,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
struct IndicatorCacheKey {
    symbol: String,
    tf_secs: u32,
    bar_count: usize,
    last_time_ms: i64,
    last_open_bits: u64,
    last_high_bits: u64,
    last_low_bits: u64,
    last_close_bits: u64,
    indicators: Vec<String>,
    hidden_indicators: Vec<String>,
}

struct CachedOscLine {
    name: String,
    color_hex: u32,
    values: Vec<Option<f64>>,
    histogram: bool,
    bounded_0_100: bool,
}

struct CachedCellIndicators {
    key: IndicatorCacheKey,
    overlay_lines: Vec<(u32, Vec<Option<f64>>)>,
    osc_lines: Vec<CachedOscLine>,
    osc_titles: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct SmoothZoomState {
    cell_idx: usize,
    current_bars: f64,
    target_bars: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct DragPanState {
    pub last_x: f32,
    pub cell_idx: usize,
    pub residual_px: f32,
    pub last_at: Instant,
    pub velocity_bars_per_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ChatScrollFingerprint {
    thread_id: String,
    in_chat_view: bool,
    entries_len: usize,
    tools_len: usize,
    is_working: bool,
    has_approval: bool,
}

#[derive(Debug, Clone, Copy)]
struct PanInertiaState {
    cell_idx: usize,
    velocity_bars_per_sec: f64,
    accum_bars: f64,
}

/// Frame-rate independent exponential smoothing toward `target` with exact snap threshold.
/// Returns `(next_value, still_animating)`.
pub(crate) fn advance_exponential_smooth(
    current: f64,
    target: f64,
    dt_secs: f64,
    tau_secs: f64,
    snap_rel: f64,
) -> (f64, bool) {
    if !current.is_finite() || !target.is_finite() {
        return (target, false);
    }
    let scale = target.abs().max(1.0);
    if (target - current).abs() <= scale * snap_rel {
        return (target, false);
    }
    let alpha = 1.0 - (-dt_secs.max(0.001) / tau_secs.max(0.005)).exp();
    let next = current + (target - current) * alpha;
    if (target - next).abs() <= scale * snap_rel {
        (target, false)
    } else {
        (next, true)
    }
}

/// Root GPUI workstation view.
pub struct GalerWorkstationView {
    pub engine: GalerEngine,
    pub acp: AcpAgent,
    pub acp_session_id: String,
    pub orchestrator: AgentOrchestrator,
    pub quant_panel_view: QuantPanelView,
    pub workflows_scope: WorkflowsScopeTab,
    pub selected_workflow_run_id: String,
    pub agent_setup_tab: AgentSetupTab,
    pub selected_agent_settings_id: String,
    pub show_add_provider_menu: bool,
    pub model_picker_tab: String,
    pub model_picker_show_legacy: bool,
    pub model_picker_perms_open: bool,
    pub expanded_tool_calls: std::collections::BTreeSet<String>,
    pub show_add_custom_model: bool,
    pub show_add_env_var: bool,
    pub provider_env_sensitive: bool,
    pub show_subagent_details: bool,
    pub shimmer_tick: u64,
    pub working_started_at: Option<std::time::Instant>,
    pub providers: Vec<AgentProviderInfo>,
    pub selected_provider_id: String,
    pub chat_history: Vec<AcpChatEntry>,
    pub last_route_plan: Option<RoutePlan>,
    pub order_qty: f64,
    pub live_streaming: bool,
    /// When `true` (`--offline` or `GALER_OFFLINE=1`), keeps deterministic local series without calling exchanges.
    pub offline_mode: bool,
    /// Active real-time Binance WebSocket stream handle (auto-stops on drop / symbol switch).
    pub ws_stream: Option<LiveStreamHandle>,
    /// Live global symbol search results from Binance + Yahoo Finance.
    pub live_search_results: Vec<galer_types::SymbolInfo>,
    pub live_search_query: String,
    pub live_search_loading: bool,
    /// Exact `(cell_idx, x_frac, y_frac)` computed from live GPUI `canvas` `Bounds<Pixels>`.
    pub hover_state: Option<(usize, f32, f32)>,
    /// Live window-space canvas bounds recorded every frame by each chart cell's `canvas` prepaint.
    pub cell_bounds: Rc<RefCell<BTreeMap<usize, Bounds<Pixels>>>>,
    /// Active left-drag pan state with sub-pixel accumulator & release velocity for kinetic glide.
    pub drag_pan: Option<DragPanState>,
    /// Kinetic coasting inertia after releasing a chart drag pan.
    pan_inertia: Option<PanInertiaState>,
    /// Smooth 60 FPS scroll-wheel zoom easing state.
    smooth_zoom: Option<SmoothZoomState>,
    /// Smooth 60 FPS live price visual easing `(symbol, timeframe, eased_close)` for the active forming bar.
    smooth_price: Option<(String, Timeframe, f64)>,
    /// Per-cell indicator evaluation cache eliminating redundant recompute on crosshair/hover/pan/zoom.
    indicator_cache: RefCell<BTreeMap<usize, CachedCellIndicators>>,
    /// Non-blocking debounced `redb` persistence state (never blocks UI frames with synchronous fsync).
    storage_dirty: bool,
    storage_dirty_since: Option<Instant>,
    storage_lock: Arc<Mutex<()>>,
    /// Active vertical drag on right price axis `(last_mouse_y, cell_idx)`.
    pub drag_y_scale: Option<(f32, usize)>,
    pub db_path: Option<PathBuf>,
    pub active_popover: Option<PopoverKind>,
    pub focused_input: Option<InputTarget>,
    pub inputs: InputStore,
    pub settings_tab: SettingsTab,
    pub connect_agent_tab: ConnectAgentTab,
    pub symbol_tab: SymbolClassTab,
    pub symbol_venue_filter: String,
    pub selected_symbol_preview: String,
    pub indicator_tab: IndicatorCategoryTab,
    pub order_ticket: OrderTicketState,
    pub alert_condition: AlertConditionKind,
    pub journal_tag: String,
    pub trades_paused: bool,
    pub pine_logs_open: bool,
    pub pine_maximized: bool,
    pub pine_logs: Vec<String>,
    pub pending_drawing: Option<PendingDrawing>,
    pub measure_overlay: Option<MeasureOverlay>,
    pub capture_rect: Option<CaptureRect>,
    pub capture_dragging: bool,
    pub quant_attachment: Option<String>,
    pub acp_handshake_status: String,
    pub focus_handle: Option<gpui::FocusHandle>,
    pub chat_scroll: gpui::ScrollHandle,
    chat_autoscroll_frames: u8,
    chat_pinned_bottom: bool,
    chat_last_max_scroll_y: f32,
    chat_scroll_fp: ChatScrollFingerprint,
    pub show_settings_modal: bool,
    pub show_palette_modal: bool,
    pub show_tray_popover: bool,
    pub show_symbol_modal: bool,
    pub show_indicators_modal: bool,
    pub status_banner: String,
}

impl fmt::Debug for GalerWorkstationView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GalerWorkstationView")
            .field("active_symbol", &self.engine.active_symbol())
            .field("selected_provider", &self.selected_provider_id)
            .field("live_streaming", &self.live_streaming)
            .finish()
    }
}

impl GalerWorkstationView {
    pub fn new(engine: GalerEngine) -> Self {
        Self::with_storage_path(engine, None)
    }

    pub fn with_storage_path(mut engine: GalerEngine, db_path: Option<PathBuf>) -> Self {
        let mut acp = AcpAgent::new();
        let _ = acp.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(1)),
                method: "initialize".to_owned(),
                params: json!({ "protocolVersion": 1 }),
            },
        );
        let sess_out = acp.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(2)),
                method: "session/new".to_owned(),
                params: json!({ "cwd": "." }),
            },
        );
        let session_id = sess_out
            .response
            .as_ref()
            .and_then(|r| r.get("result"))
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .unwrap_or("galer-sess-00001")
            .to_owned();

        let providers = discover_subscription_agents();
        let installed_count = providers.iter().filter(|p| p.installed).count();
        let chat_history = vec![AcpChatEntry {
            role: "GALER ACP".to_owned(),
            text: format!(
                "Agent Client Protocol v1 active (zero login required). Detected {installed_count}/{} BYO-subscription AI CLIs.",
                providers.len()
            ),
            tool_calls: Vec::new(),
        }];

        let orchestrator = db_path
            .as_ref()
            .and_then(|p| GalerStorage::open(p).ok())
            .and_then(|s| s.load_orchestrator_json().ok().flatten())
            .and_then(|v| serde_json::from_value::<AgentOrchestrator>(v).ok())
            .map(|mut hydrated| {
                hydrated.refresh_local_providers();
                hydrated
            })
            .unwrap_or_else(|| AgentOrchestrator::new_clean(&mut engine));
        let first_run_id = orchestrator
            .runs
            .first()
            .map_or_else(String::new, |r| r.run_id.clone());
        let default_settings_pid = orchestrator
            .providers
            .iter()
            .find(|p| p.id == "antigravity")
            .or_else(|| orchestrator.providers.first())
            .map_or_else(|| "antigravity".to_owned(), |p| p.id.clone());
        let active_chat_pid = orchestrator
            .active_thread()
            .map_or_else(|| default_settings_pid.clone(), |t| t.provider_id.clone());
        let default_settings_prov = orchestrator
            .providers
            .iter()
            .find(|p| p.id == default_settings_pid);
        let default_settings_label =
            default_settings_prov.map_or_else(String::new, |p| p.label.clone());
        let default_settings_bin = default_settings_prov
            .and_then(|p| p.binary_path_override.clone())
            .unwrap_or_default();
        let default_settings_args =
            default_settings_prov.map_or_else(String::new, |p| p.launch_args.clone());
        let pine_script_init = engine.workspace.pine_script_source.clone();
        let mut init_inputs = InputStore::default();
        init_inputs.set(InputTarget::PineEditor, pine_script_init);
        init_inputs.set(InputTarget::ProviderDisplayName, default_settings_label);
        init_inputs.set(InputTarget::ProviderBinaryPath, default_settings_bin);
        init_inputs.set(InputTarget::ProviderLaunchArgs, default_settings_args);

        Self {
            engine,
            acp,
            acp_session_id: session_id,
            orchestrator,
            quant_panel_view: QuantPanelView::Chat,
            workflows_scope: WorkflowsScopeTab::NeedsYou,
            selected_workflow_run_id: first_run_id,
            agent_setup_tab: AgentSetupTab::YourAgents,
            selected_agent_settings_id: default_settings_pid,
            show_add_provider_menu: false,
            model_picker_tab: active_chat_pid.clone(),
            model_picker_show_legacy: false,
            model_picker_perms_open: false,
            expanded_tool_calls: std::collections::BTreeSet::new(),
            show_add_custom_model: false,
            show_add_env_var: false,
            provider_env_sensitive: true,
            show_subagent_details: false,
            shimmer_tick: 0,
            working_started_at: None,
            providers,
            selected_provider_id: active_chat_pid,
            chat_history,
            last_route_plan: None,
            order_qty: 0.5,
            live_streaming: true,
            offline_mode: std::env::var("GALER_OFFLINE").is_ok(),
            ws_stream: None,
            live_search_results: Vec::new(),
            live_search_query: String::new(),
            live_search_loading: false,
            hover_state: None,
            cell_bounds: Rc::new(RefCell::new(BTreeMap::new())),
            drag_pan: None,
            pan_inertia: None,
            smooth_zoom: None,
            smooth_price: None,
            indicator_cache: RefCell::new(BTreeMap::new()),
            storage_dirty: false,
            storage_dirty_since: None,
            storage_lock: Arc::new(Mutex::new(())),
            drag_y_scale: None,
            db_path,
            active_popover: None,
            focused_input: None,
            inputs: init_inputs,
            settings_tab: SettingsTab::Symbol,
            connect_agent_tab: ConnectAgentTab::ClaudeCode,
            symbol_tab: SymbolClassTab::All,
            symbol_venue_filter: "All venues".to_owned(),
            selected_symbol_preview: "BINANCE:BTCUSDT".to_owned(),
            indicator_tab: IndicatorCategoryTab::All,
            order_ticket: OrderTicketState::default(),
            alert_condition: AlertConditionKind::CrossingUp,
            journal_tag: "Breakout".to_owned(),
            trades_paused: false,
            pine_logs_open: true,
            pine_maximized: false,
            pine_logs: vec!["[Pine v6] GALER Pine runtime ready. Click Run to backtest.".to_owned()],
            pending_drawing: None,
            measure_overlay: None,
            capture_rect: None,
            capture_dragging: false,
            quant_attachment: None,
            acp_handshake_status: "Ready (ACP v1 · zero auth)".to_owned(),
            focus_handle: None,
            chat_scroll: gpui::ScrollHandle::new(),
            chat_autoscroll_frames: 4,
            chat_pinned_bottom: true,
            chat_last_max_scroll_y: 0.0,
            chat_scroll_fp: ChatScrollFingerprint::default(),
            show_settings_modal: false,
            show_palette_modal: false,
            show_tray_popover: false,
            show_symbol_modal: false,
            show_indicators_modal: false,
            status_banner: "GALER Pure-Rust GPUI + ACP Ready".to_owned(),
        }
    }

    /// Fetches real live public exchange candles, 4-venue L2 orderbooks, and aggTrades
    /// on GPUI's background executor (zero UI blocking, automatic offline fallback).
    pub fn trigger_live_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let Some(sym) = self.engine.active_symbol() else {
            return;
        };
        let tf = self.engine.active_timeframe();
        cx.spawn(async move |weak, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { fetch_live_instrument_snapshot(&sym, tf, 240) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if snap.live {
                    let src = snap.source_label.clone();
                    let fired = this.engine.ingest_live_snapshot(snap);
                    this.orchestrator.refresh_initial_greeting(&mut this.engine);
                    if !fired.is_empty() {
                        this.status_banner = format!("Alert triggered ({}) · {src}", fired.len());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Refreshes real live 24h crypto ticker quotes for Watchlist & Screener in one background batch call.
    pub fn trigger_watchlist_live_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let syms: Vec<galer_types::InstrumentId> = self
            .engine
            .quotes
            .values()
            .map(|q| q.id.clone())
            .collect();
        if syms.is_empty() {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let live_quotes = cx
                .background_executor()
                .spawn(async move { fetch_live_24h_quotes(&syms) })
                .await;
            if live_quotes.is_empty() {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                for q in live_quotes {
                    this.engine.quotes.insert(q.id.as_str().to_owned(), q);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Persists the local T3-style AgentOrchestrator threads, workflow runs, and custom ACP providers
    /// to `redb` off-thread so UI frames never stall on disk fsync.
    pub fn persist_orchestrator(&self) {
        if let Some(ref db_path) = self.db_path
            && let Ok(val) = serde_json::to_value(&self.orchestrator)
        {
            let path = db_path.clone();
            let lock = Arc::clone(&self.storage_lock);
            let _ = std::thread::Builder::new()
                .name("galer-db-orch".to_owned())
                .spawn(move || {
                    let _guard = lock.lock();
                    if let Ok(storage) = GalerStorage::open(&path) {
                        let _ = storage.save_orchestrator_json(&val);
                    }
                });
        }
    }

    /// Flushes a `Send` persistence snapshot of engine state to `redb` on GPUI's background
    /// executor (0.0ms UI-thread blocking, serialized under `storage_lock`).
    pub fn flush_storage_async(&mut self, cx: &mut Context<Self>) {
        self.storage_dirty = false;
        self.storage_dirty_since = None;
        let Some(path) = self.db_path.clone() else {
            return;
        };
        let snap = self.engine.persist_snapshot();
        let lock = Arc::clone(&self.storage_lock);
        cx.background_executor()
            .spawn(async move {
                let _guard = lock.lock();
                if let Ok(storage) = GalerStorage::open(&path) {
                    let _ = snap.write_to_storage(&storage);
                }
            })
            .detach();
    }

    /// Refreshes secondary L2 exchange books (OKX, Bybit, Kraken) off-thread without touching
    /// Binance's real-time 100ms WebSocket candles or book.
    pub fn trigger_secondary_venues_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let Some(sym) = self.engine.active_symbol() else {
            return;
        };
        cx.spawn(async move |weak, cx| {
            let books = cx
                .background_executor()
                .spawn(async move { fetch_live_secondary_venue_books(&sym, 16) })
                .await;
            if books.is_empty() {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                this.engine.ingest_ws_secondary_books(books);
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts or restarts the real-time low-latency Binance WebSocket stream for the active instrument & timeframe.
    pub fn restart_ws_stream(&mut self) {
        self.ws_stream = None;
        self.smooth_price = None;
        self.smooth_zoom = None;
        self.pan_inertia = None;
        if self.offline_mode {
            return;
        }
        if let Some(sym) = self.engine.active_symbol() {
            let tf = self.engine.active_timeframe();
            self.ws_stream = start_live_ws_stream(sym, tf);
        }
    }

    /// Fetches real live Yahoo Finance news headlines for the active symbol off-thread.
    pub fn trigger_news_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let Some(sym) = self.engine.active_symbol() else {
            return;
        };
        let sym_key = sym.as_str().to_owned();
        cx.spawn(async move |weak, cx| {
            let sym_for_fetch = sym_key.clone();
            let news = cx
                .background_executor()
                .spawn(async move { fetch_live_ticker_news(&sym_for_fetch) })
                .await;
            if news.is_empty() {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                this.engine.live_news.insert(sym_key, news);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches real live global symbol search matches (1,500+ Binance pairs + Yahoo Finance equities/FX/ETFs).
    pub fn trigger_live_symbol_search(&mut self, query: String, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_owned();
        if self.offline_mode || trimmed.len() < 2 {
            self.live_search_query = trimmed;
            self.live_search_loading = false;
            if self.live_search_query.is_empty() {
                self.live_search_results.clear();
            }
            return;
        }
        if self.live_search_query == trimmed {
            return;
        }
        self.live_search_query = trimmed.clone();
        self.live_search_loading = true;
        cx.spawn(async move |weak, cx| {
            let q_bg = trimmed.clone();
            let results = cx
                .background_executor()
                .spawn(async move { fetch_live_symbol_search(&q_bg) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.live_search_query == trimmed {
                    this.live_search_results = results;
                    this.live_search_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Fetches real live candles for a newly added comparison overlay symbol off-thread.
    pub fn trigger_compare_live_sync(
        &self,
        sym: galer_types::InstrumentId,
        tf: Timeframe,
        cx: &mut Context<Self>,
    ) {
        if self.offline_mode {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let sym_bg = sym.clone();
            let res = cx
                .background_executor()
                .spawn(async move { fetch_live_klines(&sym_bg, tf, 240) })
                .await;
            if let Ok(series) = res {
                let _ = weak.update(cx, |this, cx| {
                    this.engine
                        .series_cache
                        .insert((sym.as_str().to_owned(), tf.seconds), series);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Starts the real-time 60 FPS (`16ms`) coalesced WebSocket drain, smooth price/zoom/pan
    /// animation driver, off-thread debounced `redb` persistence, secondary-venue depth refresh,
    /// Watchlist 24h refresh, live news fetch, and Bar Replay loop inside GPUI's async executor.
    pub fn start_live_ticker(&mut self, cx: &mut Context<Self>) {
        if !self.offline_mode {
            self.restart_ws_stream();
            self.trigger_live_sync(cx);
            self.trigger_watchlist_live_sync(cx);
            self.trigger_news_sync(cx);
            self.refresh_all_provider_auth_async(cx);
        }
        cx.spawn(async move |weak, cx| {
            let mut frame_tick = 0_u64;
            let mut last_frame_at = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let now = Instant::now();
                let dt_secs = now
                    .saturating_duration_since(last_frame_at)
                    .as_secs_f64()
                    .clamp(0.004, 0.050);
                last_frame_at = now;
                frame_tick = frame_tick.saturating_add(1);

                let keep_going = weak.update(cx, |this, cx| {
                    let mut dirty = false;

                    // 0. Drive T3 loading shimmer & live "Working for Ns" timer ONLY while working (0% idle CPU).
                    let any_working = this
                        .orchestrator
                        .threads
                        .iter()
                        .any(|t| t.status == galer_acp::ThreadStatus::Working);
                    if any_working || this.live_search_loading {
                        if frame_tick.is_multiple_of(6) {
                            this.shimmer_tick = this.shimmer_tick.wrapping_add(1);
                            dirty = true;
                        }
                        if any_working && this.working_started_at.is_none() {
                            this.working_started_at = Some(now);
                            dirty = true;
                        }
                    } else if this.working_started_at.is_some() {
                        this.working_started_at = None;
                        dirty = true;
                    }

                    // 0b. Universal sticky-bottom AI chat auto-scroll:
                    // - Follows every prompt, response, shimmer, approval card, quiz card, snapshot,
                    //   swarm spawn, or thread switch smoothly to the bottom.
                    // - Respects manual upward scrolling so users can freely read earlier turns,
                    //   and re-pins automatically when scrolled back near bottom or on new messages.
                    {
                        let active_fp = {
                            let active_t = this.orchestrator.active_thread();
                            ChatScrollFingerprint {
                                thread_id: this.orchestrator.active_thread_id.clone(),
                                in_chat_view: this.quant_panel_view == QuantPanelView::Chat
                                    && this.engine.workspace.quant_chat_open,
                                entries_len: active_t.map_or(0, |t| t.entries.len()),
                                tools_len: active_t.map_or(0, |t| {
                                    t.entries.iter().map(|e| e.tool_calls.len()).sum()
                                }),
                                is_working: active_t
                                    .is_some_and(|t| t.status == galer_acp::ThreadStatus::Working),
                                has_approval: active_t
                                    .is_some_and(|t| t.pending_approval.is_some()),
                            }
                        };
                        let max_y = f32::from(this.chat_scroll.max_offset().y).max(0.0);
                        let off_y = f32::from(this.chat_scroll.offset().y);
                        let near_bottom = max_y <= 1.0 || (max_y + off_y).abs() <= 36.0;
                        if this.chat_autoscroll_frames == 0 && active_fp.in_chat_view {
                            this.chat_pinned_bottom = near_bottom;
                        }
                        if active_fp != this.chat_scroll_fp {
                            let switched_view_or_thread = active_fp.thread_id
                                != this.chat_scroll_fp.thread_id
                                || (active_fp.in_chat_view && !this.chat_scroll_fp.in_chat_view);
                            let grew = active_fp.entries_len > this.chat_scroll_fp.entries_len
                                || active_fp.tools_len > this.chat_scroll_fp.tools_len
                                || (active_fp.is_working && !this.chat_scroll_fp.is_working)
                                || (active_fp.has_approval && !this.chat_scroll_fp.has_approval);
                            this.chat_scroll_fp = active_fp;
                            if switched_view_or_thread || (grew && this.chat_pinned_bottom) {
                                this.chat_pinned_bottom = true;
                                this.chat_autoscroll_frames = 6;
                            }
                        } else if this.chat_pinned_bottom
                            && active_fp.in_chat_view
                            && max_y > this.chat_last_max_scroll_y + 1.0
                        {
                            this.chat_scroll.scroll_to_bottom();
                            dirty = true;
                        }
                        if this.chat_autoscroll_frames > 0 {
                            this.chat_scroll.scroll_to_bottom();
                            this.chat_autoscroll_frames =
                                this.chat_autoscroll_frames.saturating_sub(1);
                            dirty = true;
                        }
                        this.chat_last_max_scroll_y = max_y;
                    }

                    // 1. Backlog-free 60 FPS coalesced WebSocket drain (0ms @bookTicker + 100ms @depth20 +
                    //    tick-by-tick @aggTrade live candle mutation + authoritative @kline_ sync).
                    let ws_connected = this
                        .ws_stream
                        .as_ref()
                        .is_some_and(|h| h.stats().connected);
                    if this.live_streaming
                        && !this.offline_mode
                        && !this.engine.workspace.replay.active
                        && let Some(ref handle) = this.ws_stream
                    {
                        let batch = handle.drain_coalesced();
                        if !batch.is_empty() {
                            if let Some(label) = batch.connected {
                                this.engine.live_feed_source = label;
                            }
                            if let Some((inst, bid, bid_q, ask, ask_q, ts)) =
                                batch.latest_book_ticker
                            {
                                this.engine.ingest_ws_book_ticker(
                                    &inst, bid, bid_q, ask, ask_q, ts,
                                );
                            }
                            if let Some((_, book)) = batch.latest_depth {
                                this.engine.ingest_ws_depth(book);
                            }
                            for (inst, tf, bar) in batch.closed_klines {
                                let (alerts, fills) = this.engine.ingest_ws_bar(&inst, tf, bar);
                                if !fills.is_empty() {
                                    this.status_banner = format!(
                                        "Auto-filled {} resting/bracket order(s) @ {:.2}",
                                        fills.len(),
                                        bar.close
                                    );
                                } else if !alerts.is_empty() {
                                    this.status_banner =
                                        format!("Alert triggered ({})", alerts.len());
                                }
                            }
                            if let Some((inst, tf, bar)) = batch.latest_kline {
                                let (alerts, fills) = this.engine.ingest_ws_bar(&inst, tf, bar);
                                if !fills.is_empty() {
                                    this.status_banner = format!(
                                        "Auto-filled {} resting/bracket order(s) @ {:.2}",
                                        fills.len(),
                                        bar.close
                                    );
                                } else if !alerts.is_empty() {
                                    this.status_banner =
                                        format!("Alert triggered ({})", alerts.len());
                                }
                            }
                            if batch.trade_summary.is_some() || !batch.trades.is_empty() {
                                let record_tape = !this.trades_paused
                                    && !this.engine.workspace.orderbook_config.tape_paused;
                                let active_tf = this.engine.active_timeframe();
                                let inst_opt = batch
                                    .trade_summary
                                    .as_ref()
                                    .map(|s| s.instrument.clone())
                                    .or_else(|| batch.trades.first().map(|(i, _)| i.clone()));
                                if let Some(inst) = inst_opt {
                                    let ticks: Vec<_> =
                                        batch.trades.into_iter().map(|(_, t)| t).collect();
                                    let (alerts, fills) = this.engine.ingest_ws_trade_batch(
                                        &inst,
                                        active_tf,
                                        &ticks,
                                        batch.trade_summary.as_ref(),
                                        record_tape,
                                    );
                                    if !fills.is_empty()
                                        && let Some(sum) = batch.trade_summary.as_ref()
                                    {
                                        this.status_banner = format!(
                                            "Auto-filled {} resting/bracket order(s) @ {:.2}",
                                            fills.len(),
                                            sum.close
                                        );
                                    } else if !alerts.is_empty() {
                                        this.status_banner =
                                            format!("Alert triggered ({})", alerts.len());
                                    }
                                }
                            }
                            dirty = true;
                        }
                    }

                    // 2. Smooth 60 FPS live price exponential easing (silky candle/line/pill motion,
                    //    0% idle CPU once settled within 0.001% of true wire price).
                    if !this.engine.workspace.replay.active
                        && let Some(sym) = this.engine.active_symbol()
                    {
                        let tf = this.engine.active_timeframe();
                        let key = (sym.as_str().to_owned(), tf.seconds);
                        if let Some(target_px) = this
                            .engine
                            .series_cache
                            .get(&key)
                            .and_then(galer_series::BarSeries::last)
                            .map(|b| b.close)
                            .filter(|p| p.is_finite() && *p > 0.0)
                        {
                            let sym_s = sym.as_str();
                            match this.smooth_price {
                                Some((ref cur_sym, cur_tf, cur_px))
                                    if cur_sym == sym_s && cur_tf == tf =>
                                {
                                    let (next_px, animating) = advance_exponential_smooth(
                                        cur_px, target_px, dt_secs, 0.045, 1e-5,
                                    );
                                    if (next_px - cur_px).abs() > 0.0 || animating {
                                        this.smooth_price = Some((cur_sym.clone(), cur_tf, next_px));
                                        dirty = true;
                                    }
                                }
                                _ => {
                                    this.smooth_price = Some((sym_s.to_owned(), tf, target_px));
                                }
                            }
                        }
                    }

                    // 3. Smooth 60 FPS proportional scroll-wheel zoom easing.
                    if let Some(mut sz) = this.smooth_zoom {
                        let (next_bars, animating) = advance_exponential_smooth(
                            sz.current_bars,
                            sz.target_bars,
                            dt_secs,
                            0.055,
                            0.002,
                        );
                        sz.current_bars = next_bars;
                        let next_vis = (next_bars.round() as usize).clamp(20, 400);
                        let sync_time = this.engine.workspace.layout_sync.time
                            || this.engine.workspace.layout_sync.date_range;
                        let mut changed = false;
                        if let Some(tab) = this.engine.workspace.active_tab_mut() {
                            if sync_time {
                                for cell in &mut tab.cells {
                                    if cell.visible_bars != next_vis {
                                        cell.visible_bars = next_vis;
                                        changed = true;
                                    }
                                }
                            } else if let Some(cell) = tab.cells.get_mut(sz.cell_idx)
                                && cell.visible_bars != next_vis
                            {
                                cell.visible_bars = next_vis;
                                changed = true;
                            }
                        }
                        if animating {
                            this.smooth_zoom = Some(sz);
                            dirty = true;
                        } else {
                            this.smooth_zoom = None;
                            if changed {
                                this.storage_dirty = true;
                                this.storage_dirty_since = Some(now);
                                dirty = true;
                            }
                        }
                        if changed {
                            this.storage_dirty = true;
                            this.storage_dirty_since = Some(now);
                            dirty = true;
                        }
                    }

                    // 4. Smooth 60 FPS kinetic chart pan glide after drag release.
                    if let Some(mut pi) = this.pan_inertia {
                        let step = pi.velocity_bars_per_sec * dt_secs;
                        pi.accum_bars += step;
                        let whole = pi.accum_bars.trunc() as i32;
                        if whole != 0 {
                            pi.accum_bars -= f64::from(whole);
                            let sync_time = this.engine.workspace.layout_sync.time
                                || this.engine.workspace.layout_sync.date_range;
                            if let Some(tab) = this.engine.workspace.active_tab_mut() {
                                let new_off = tab
                                    .cells
                                    .get(pi.cell_idx)
                                    .map_or(0, |c| c.right_offset)
                                    .saturating_add(whole)
                                    .clamp(-400, 120);
                                if sync_time {
                                    for cell in &mut tab.cells {
                                        cell.right_offset = new_off;
                                    }
                                } else if let Some(cell) = tab.cells.get_mut(pi.cell_idx) {
                                    cell.right_offset = new_off;
                                }
                            }
                            this.storage_dirty = true;
                            this.storage_dirty_since = Some(now);
                            dirty = true;
                        }
                        // Exponential kinetic friction decay (tau = 140ms)
                        pi.velocity_bars_per_sec *= (-dt_secs / 0.14).exp();
                        if pi.velocity_bars_per_sec.abs() < 1.5 {
                            this.pan_inertia = None;
                        } else {
                            this.pan_inertia = Some(pi);
                            dirty = true;
                        }
                    }

                    // 5. Off-thread debounced `redb` persistence flush (zero UI frame stall).
                    if this.storage_dirty
                        && this
                            .storage_dirty_since
                            .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_millis(600))
                    {
                        this.flush_storage_async(cx);
                    }

                    // 6. 1-second cadence (~60 × 16ms): Bar Replay, secondary-venue depth sync,
                    //    Watchlist 24h refresh, live WS badge refresh, and offline fallback drift.
                    if frame_tick.is_multiple_of(60) {
                        let sec = frame_tick / 60;
                        if this.engine.workspace.replay.active
                            && this.engine.workspace.replay.playing
                        {
                            let step = this.engine.workspace.replay.speed_x.max(1);
                            let _ = this.engine.dispatch(
                                "replay:control",
                                json!({ "action": "step", "bars": step }),
                            );
                            dirty = true;
                        } else if this.live_streaming && !this.engine.workspace.replay.active {
                            if !this.offline_mode {
                                if ws_connected {
                                    // WebSocket already drives Binance candles + 100ms depth + 0ms NBBO:
                                    // refresh secondary venues (OKX/Bybit/Kraken) cleanly every 4s!
                                    if sec.is_multiple_of(4) {
                                        this.trigger_secondary_venues_sync(cx);
                                    }
                                    // Keep topbar WS telemetry (`ms` / `msg/s`) & candle countdown fresh
                                    dirty = true;
                                } else {
                                    // Non-crypto (TradFi/Yahoo) or WS reconnecting -> HTTP snapshot every 8s
                                    if sec.is_multiple_of(8) {
                                        this.trigger_live_sync(cx);
                                    }
                                    let is_live = this.engine.live_feed_source.starts_with("Live")
                                        || this.engine.live_feed_source.starts_with("WS");
                                    if !is_live {
                                        let _ = this.engine.dispatch("market:tick", json!({}));
                                        dirty = true;
                                    }
                                }
                                if sec.is_multiple_of(24) {
                                    this.trigger_watchlist_live_sync(cx);
                                }
                            } else {
                                let _ = this.engine.dispatch("market:tick", json!({}));
                                dirty = true;
                            }
                        }
                    }

                    if dirty {
                        cx.notify();
                    }
                });
                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Toggles a floating popover/modal cleanly, clearing legacy modal flags and optionally focusing an input.
    pub fn open_popover(
        &mut self,
        kind: PopoverKind,
        focus: Option<InputTarget>,
        cx: &mut Context<Self>,
    ) {
        self.show_settings_modal = false;
        self.show_palette_modal = false;
        self.show_tray_popover = false;
        self.show_symbol_modal = false;
        self.show_indicators_modal = false;
        if self.active_popover.as_ref() == Some(&kind) {
            self.active_popover = None;
            self.focused_input = None;
        } else {
            self.active_popover = Some(kind);
            self.focused_input = focus;
        }
        cx.notify();
    }

    /// Resolves window coordinates `(mx, my)` on `cell_idx` into `(rx, ry, ChartPoint, CanvasPaintData)`.
    fn canvas_point_at(
        &mut self,
        cell_idx: usize,
        mx: f32,
        my: f32,
    ) -> Option<(f32, f32, ChartPoint, CanvasPaintData)> {
        let b = self.cell_bounds.borrow().get(&cell_idx).copied()?;
        let bx = f32::from(b.origin.x);
        let by = f32::from(b.origin.y);
        let bw = f32::from(b.size.width).max(1.0);
        let bh = f32::from(b.size.height).max(1.0);
        let rx = ((mx - bx) / bw).clamp(0.0, 1.0);
        let ry = ((my - by) / bh).clamp(0.0, 1.0);
        let (paint_data, _) = self.collect_cell_paint_data(cell_idx);
        let (price, time_ms) = paint_data.price_and_time_at(rx, ry)?;
        Some((rx, ry, ChartPoint { time_ms, price }, paint_data))
    }

    /// Handles global workstation keyboard shortcuts (when no editable text input captures the key).
    fn handle_global_keydown(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if crate::input::handle_input_keydown(self, ev, cx) {
            return;
        }
        let key = ev.keystroke.key.as_str();
        let mods = &ev.keystroke.modifiers;
        let ctrl = mods.control || mods.platform;

        if key == "escape" {
            self.active_popover = None;
            self.show_settings_modal = false;
            self.show_palette_modal = false;
            self.show_tray_popover = false;
            self.show_symbol_modal = false;
            self.show_indicators_modal = false;
            self.focused_input = None;
            self.pending_drawing = None;
            self.measure_overlay = None;
            self.capture_rect = None;
            self.capture_dragging = false;
            if self.engine.workspace.armed_tool.is_some() {
                self.dispatch_command("chart:setTool", json!({ "type": null }), cx);
            }
            if self.engine.workspace.drawing_mode.is_some() {
                self.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
            }
            cx.notify();
            return;
        }

        if ctrl && key.eq_ignore_ascii_case("k") {
            self.open_popover(
                PopoverKind::CommandPalette,
                Some(InputTarget::CommandPaletteSearch),
                cx,
            );
            return;
        }
        if ctrl && key == "," {
            self.open_popover(PopoverKind::ChartSettingsModal, None, cx);
            return;
        }
        if ctrl && mods.shift && key.eq_ignore_ascii_case("w") {
            self.open_popover(PopoverKind::WorkflowsModal, None, cx);
            return;
        }
        if ctrl && mods.shift && key.eq_ignore_ascii_case("a") {
            self.open_popover(PopoverKind::ConnectAgentModal, None, cx);
            return;
        }
        if ctrl && ((key.eq_ignore_ascii_case("z") && mods.shift) || key.eq_ignore_ascii_case("y"))
        {
            self.dispatch_command("chart:redo", json!({}), cx);
            return;
        }
        if ctrl && key.eq_ignore_ascii_case("z") {
            self.dispatch_command("chart:undo", json!({}), cx);
            return;
        }
        if mods.alt && !ctrl {
            let tool = match key.to_ascii_lowercase().as_str() {
                "t" => Some("trendline"),
                "h" => Some("hline"),
                "v" => Some("vline"),
                "f" => Some("fib-retracement"),
                "r" => Some("rect"),
                _ => None,
            };
            if let Some(tid) = tool {
                self.pending_drawing = None;
                self.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                self.dispatch_command("chart:setTool", json!({ "type": tid }), cx);
                return;
            }
            if key.eq_ignore_ascii_case("m") {
                self.dispatch_command("chart:setMode", json!({ "mode": "measure" }), cx);
                return;
            }
        }
        if !ctrl && !mods.alt {
            match key {
                "/" => {
                    self.open_popover(
                        PopoverKind::IndicatorsModal,
                        Some(InputTarget::IndicatorSearch),
                        cx,
                    );
                }
                "left" => {
                    let bars = if mods.shift { 12 } else { 1 };
                    self.dispatch_command("chart:pan", json!({ "bars": bars }), cx);
                }
                "right" => {
                    let bars = if mods.shift { -12 } else { -1 };
                    self.dispatch_command("chart:pan", json!({ "bars": bars }), cx);
                }
                "+" | "=" => {
                    self.dispatch_command("chart:zoom", json!({ "delta": -14 }), cx);
                }
                "-" => {
                    self.dispatch_command("chart:zoom", json!({ "delta": 14 }), cx);
                }
                "0" => {
                    self.dispatch_command("chart:setYZoom", json!({ "zoom": 1.0 }), cx);
                    self.dispatch_command("chart:setRange", json!({ "range": "1M" }), cx);
                }
                "home" => {
                    self.dispatch_command("chart:pan", json!({ "bars": 80 }), cx);
                }
                "end" => {
                    self.dispatch_command("chart:pan", json!({ "bars": -1000 }), cx);
                }
                _ => {}
            }
        }
    }

    /// Single authoritative UI -> Engine command gateway (verified by `cargo xtask panel-commands`).
    pub fn dispatch_command(
        &mut self,
        command_id: &str,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        match self.engine.dispatch(command_id, payload) {
            Ok(val) => {
                if command_id == "router:plan" {
                    if let Ok(plan) = serde_json::from_value::<RoutePlan>(val.clone()) {
                        self.status_banner = format!(
                            "Planned {} ({} legs · VWAP {:.2} · slip {:.2} bps)",
                            plan.plan_id,
                            plan.legs.len(),
                            plan.vwap_price,
                            plan.estimated_slippage_bps
                        );
                        self.last_route_plan = Some(plan);
                    }
                } else if command_id == "router:executePaper" {
                    if val.get("status").and_then(Value::as_str) == Some("working") {
                        let oid = val
                            .get("order")
                            .and_then(|o| o.get("order_id"))
                            .and_then(Value::as_str)
                            .unwrap_or("ord");
                        self.status_banner = format!("Working order placed ({oid})");
                    } else {
                        self.status_banner = format!(
                            "Paper filled {}",
                            val.get("receipt_id")
                                .and_then(Value::as_str)
                                .unwrap_or("ok")
                        );
                    }
                } else if command_id == "router:closePosition" {
                    self.status_banner = format!(
                        "Closed position ({})",
                        val.get("receipt_id")
                            .and_then(Value::as_str)
                            .unwrap_or("ok")
                    );
                } else if command_id == "router:cancelOrder" {
                    self.status_banner = "Cancelled resting order".to_owned();
                } else {
                    self.status_banner = format!("Executed `{command_id}`");
                }
                if (command_id == "chart:setSymbol" || command_id == "chart:setTimeframe")
                    && !self.offline_mode
                {
                    self.restart_ws_stream();
                    self.trigger_live_sync(cx);
                    if command_id == "chart:setSymbol" {
                        self.trigger_news_sync(cx);
                    }
                }
                if command_id == "chart:addCompare"
                    && !self.offline_mode
                    && let Some(sym_s) = val.get("symbol").and_then(Value::as_str)
                    && let Ok(cmp_id) = galer_types::InstrumentId::new(sym_s)
                {
                    let tf = self.engine.active_timeframe();
                    self.trigger_compare_live_sync(cmp_id, tf, cx);
                }
                if command_id == "window:open" {
                    let db_opt = self.db_path.clone();
                    let offline = self.offline_mode;
                    let bounds = gpui::Bounds::centered(None, gpui::size(px(1280.0), px(820.0)), cx);
                    let opts = gpui::WindowOptions {
                        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                        titlebar: Some(gpui::TitlebarOptions {
                            title: Some("GALER — Detached Workspace".into()),
                            appears_transparent: true,
                            traffic_light_position: None,
                        }),
                        ..gpui::WindowOptions::default()
                    };
                    cx.open_window(opts, move |_win, cx| {
                        let mut eng = GalerEngine::new_seeded()
                            .unwrap_or_else(|_| std::process::abort());
                        if let Some(ref p) = db_opt
                            && let Ok(store) = GalerStorage::open(p)
                        {
                            let _ = eng.hydrate_from_storage(&store);
                        }
                        cx.new(|cx| {
                            let mut v = GalerWorkstationView::with_storage_path(eng, db_opt);
                            v.offline_mode = offline;
                            v.start_live_ticker(cx);
                            v
                        })
                    })
                    .detach();
                }
                if self.db_path.is_some() && command_id != "market:tick" {
                    if matches!(command_id, "chart:pan" | "chart:zoom" | "chart:setYZoom") {
                        // Debounce high-frequency viewport interactions — 0.0ms disk I/O on UI thread!
                        self.storage_dirty = true;
                        self.storage_dirty_since = Some(Instant::now());
                    } else {
                        // Durable state changes flush off-thread on GPUI's background executor.
                        self.flush_storage_async(cx);
                    }
                }
            }
            Err(e) => {
                self.status_banner = format!("Error `{command_id}`: {e}");
            }
        }
        cx.notify();
    }

    pub(crate) fn export_snapshot_png(&mut self, cx: &mut Context<Self>) {
        self.dispatch_command("chart:snapshot", json!({}), cx);
        let Ok(series) = self.engine.active_series() else {
            return;
        };
        let plots = self.engine.active_indicator_plots().unwrap_or_default();
        let sym = series.instrument.clone();
        let drawings = self.engine.drawings.for_instrument(&sym);
        let depth = self.engine.liquidity.consolidated_depth(&sym, 12).ok();
        let style = self
            .engine
            .workspace
            .active_cell()
            .map_or(PriceStyle::Candles, |c| c.price_style);
        let scheme = self.engine.workspace.settings.color_scheme;
        let scene = ChartScene {
            width: 1280,
            height: 720,
            scheme,
            style,
            visible_bars: 120,
            series: &series,
            indicators: &plots,
            drawings: &drawings,
            depth: depth.as_ref(),
            show_depth_overlay: self.engine.workspace.settings.show_depth_overlay,
        };
        let out_path = std::env::temp_dir()
            .join("galer-rs")
            .join(format!("snapshot-{}.png", sym.symbol_part()));
        if let Ok(frame) = render_chart_cpu(&scene)
            && frame.write_png(&out_path).is_ok()
        {
            self.status_banner = format!("Snapshot saved: {}", out_path.display());
            cx.notify();
        }
    }

    /// Layer-3 live chart snapshot materializer (`galer-render-cpu`).
    ///
    /// Renders every pending [`galer_acp::ChartSnapshotArtifact`] emitted by AI tools or swarm
    /// runs into a real PNG file (candles + attached indicators + AI drawings + consolidated L2
    /// depth overlay), records its FNV-1a checksum onto the tool call, and auto-expands the
    /// snapshot card so the trader immediately sees visual proof inside the Quant chat timeline.
    pub fn materialize_pending_snapshots(&mut self) {
        let targets = self.orchestrator.pending_snapshot_targets();
        if targets.is_empty() {
            return;
        }
        let rendered: Vec<(String, usize, usize, String)> = {
            let Ok(series) = self.engine.active_series() else {
                return;
            };
            let plots = self.engine.active_indicator_plots().unwrap_or_default();
            let sym = series.instrument.clone();
            let drawings = self.engine.drawings.for_instrument(&sym);
            let depth = self.engine.liquidity.consolidated_depth(&sym, 12).ok();
            let style = self
                .engine
                .workspace
                .active_cell()
                .map_or(PriceStyle::Candles, |c| c.price_style);
            let scheme = self.engine.workspace.settings.color_scheme;
            let show_depth_overlay = self.engine.workspace.settings.show_depth_overlay;

            let mut done = Vec::with_capacity(targets.len());
            for (thread_id, entry_idx, tool_idx, artifact) in targets {
                let width = if artifact.width > 0 {
                    artifact.width
                } else {
                    1024
                };
                let height = if artifact.height > 0 {
                    artifact.height
                } else {
                    576
                };
                let visible_bars = if artifact.visible_bars > 0 {
                    artifact.visible_bars
                } else {
                    120
                };
                let scene = ChartScene {
                    width,
                    height,
                    scheme,
                    style,
                    visible_bars,
                    series: &series,
                    indicators: &plots,
                    drawings: &drawings,
                    depth: depth.as_ref(),
                    show_depth_overlay,
                };
                let out_path = PathBuf::from(&artifact.path);
                if let Some(parent) = out_path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(frame) = render_chart_cpu(&scene)
                    && frame.write_png(&out_path).is_ok()
                {
                    let checksum = format!("{:016x}", frame.fnv1a_checksum());
                    done.push((thread_id, entry_idx, tool_idx, checksum));
                }
            }
            done
        };

        for (thread_id, entry_idx, tool_idx, checksum) in rendered {
            self.orchestrator
                .mark_snapshot_rendered(&thread_id, entry_idx, tool_idx, checksum);
            self.expanded_tool_calls
                .insert(format!("{thread_id}-{entry_idx}-{tool_idx}"));
        }
    }

    /// Handles clicking one `A` / `B` / `C` / `D` option on an interactive chat quiz card.
    pub fn answer_chat_quiz(
        &mut self,
        thread_id: &str,
        entry_idx: usize,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(action_prompt) = self.orchestrator.mark_quiz_answered(thread_id, entry_idx, key) {
            self.send_acp_prompt(&action_prompt, cx);
        }
    }

    /// Non-blocking async BYOS + TradingAgents prompt dispatch (never blocks 60fps GPUI while
    /// local CLIs execute, and executes returned `galer-tools` chart/indicator/order actions live).
    pub fn send_acp_prompt(&mut self, text: &str, cx: &mut Context<Self>) {
        let prev_sym = self.engine.active_symbol();
        let prev_tf = self
            .engine
            .workspace
            .active_cell()
            .map(|c| c.timeframe.seconds);

        let prep = self.orchestrator.begin_async_prompt(
            &mut self.acp,
            &mut self.engine,
            &self.acp_session_id,
            text,
        );
        let switched_pre = self.engine.active_symbol() != prev_sym
            || self
                .engine
                .workspace
                .active_cell()
                .map(|c| c.timeframe.seconds)
                != prev_tf;
        if switched_pre && !self.offline_mode {
            self.restart_ws_stream();
            self.trigger_live_sync(cx);
            self.trigger_news_sync(cx);
        }
        if let Some(first_run) = self.orchestrator.runs.first()
            && text.trim().starts_with("/swarm")
        {
            self.selected_workflow_run_id = first_run.run_id.clone();
        }
        self.chat_pinned_bottom = true;
        self.chat_autoscroll_frames = 6;
        self.flush_storage_async(cx);
        match prep {
            AsyncPromptPrep::Immediate(status) => {
                self.materialize_pending_snapshots();
                self.status_banner = status;
                self.persist_orchestrator();
                self.chat_pinned_bottom = true;
                self.chat_autoscroll_frames = 6;
                cx.notify();
            }
            AsyncPromptPrep::Background(job) => {
                self.working_started_at = Some(std::time::Instant::now());
                self.shimmer_tick = self.shimmer_tick.wrapping_add(1);
                self.status_banner = format!("Running {}…", job.provider.label);
                self.chat_pinned_bottom = true;
                self.chat_autoscroll_frames = 4;
                cx.notify();
                cx.spawn(async move |weak, cx| {
                    let outcome = cx
                        .background_executor()
                        .spawn(async move { AgentOrchestrator::run_background_prompt_job(job) })
                        .await;
                    let _ = weak.update(cx, |this, cx| {
                        this.working_started_at = None;
                        let (status, sym_changed) = this
                            .orchestrator
                            .finish_async_prompt_with_engine(&mut this.engine, outcome);
                        this.materialize_pending_snapshots();
                        this.status_banner = status;
                        this.flush_storage_async(cx);
                        this.persist_orchestrator();
                        if this.chat_pinned_bottom {
                            this.chat_autoscroll_frames = 6;
                        }
                        if sym_changed && !this.offline_mode {
                            this.restart_ws_stream();
                            this.trigger_live_sync(cx);
                            this.trigger_news_sync(cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    /// Probes one local BYOS provider's real authentication / quota / ACP status off-thread
    /// (`claude auth status`, `codex login status`, `agy usage`, `opencode auth list`, or ACP `initialize`).
    pub(crate) fn probe_provider_async(
        &mut self,
        provider_id: String,
        switch_to_probe_tab: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(prov) = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .cloned()
        else {
            return;
        };
        let label = prov.label.clone();
        self.status_banner = format!("Probing {label} auth & ACP…");
        if switch_to_probe_tab {
            self.agent_setup_tab = AgentSetupTab::LiveProbe;
        }
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let live = cx
                .background_executor()
                .spawn(async move { galer_acp::probe_provider_auth_live(&prov) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let sid = this.acp_session_id.clone();
                let res = this.orchestrator.apply_live_auth_probe(live, &sid);
                this.acp_handshake_status = res.detail.clone();
                this.status_banner = format!(
                    "{}: {}",
                    res.agent_title,
                    if res.ready {
                        "Ready (verified live)"
                    } else {
                        "Sign-in required"
                    }
                );
                this.persist_orchestrator();
                cx.notify();
            });
        })
        .detach();
    }

    /// Refreshes real live authentication & quota status across all installed local BYOS providers
    /// (`Antigravity`, `Claude Code`, `Codex`, `OpenCode`, `Gemini CLI`) off-thread without blocking GPUI.
    pub(crate) fn refresh_all_provider_auth_async(&mut self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        self.orchestrator.refresh_local_providers();
        let installed: Vec<galer_acp::ProviderInstance> = self
            .orchestrator
            .providers
            .iter()
            .filter(|p| p.resolved_path.is_some())
            .cloned()
            .collect();
        if installed.is_empty() {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let results: Vec<galer_acp::LiveProviderAuthProbe> = cx
                .background_executor()
                .spawn(async move {
                    let mut handles = Vec::new();
                    for p in installed {
                        handles.push(std::thread::spawn(move || {
                            galer_acp::probe_provider_auth_live(&p)
                        }));
                    }
                    handles
                        .into_iter()
                        .filter_map(|h| h.join().ok())
                        .collect()
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let sid = this.acp_session_id.clone();
                for live in results {
                    let _ = this.orchestrator.apply_live_auth_probe(live, &sid);
                }
                this.orchestrator.refresh_initial_greeting(&mut this.engine);
                this.persist_orchestrator();
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs a provider's official CLI sign-out command (`agy logout`, `claude auth logout`, `codex logout`)
    /// off-thread, then immediately re-probes its live auth state.
    pub(crate) fn signout_provider_async(&mut self, provider_id: String, cx: &mut Context<Self>) {
        let Some(prov) = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .cloned()
        else {
            return;
        };
        let label = prov.label.clone();
        self.status_banner = format!("Signing out of {label}…");
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (msg, probe) = cx
                .background_executor()
                .spawn(async move {
                    let msg = match galer_acp::run_provider_signout(&prov) {
                        Ok(ok) => ok,
                        Err(e) => e,
                    };
                    let probe = galer_acp::probe_provider_auth_live(&prov);
                    (msg, probe)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let sid = this.acp_session_id.clone();
                let _ = this.orchestrator.apply_live_auth_probe(probe, &sid);
                this.status_banner = msg;
                this.persist_orchestrator();
                cx.notify();
            });
        })
        .detach();
    }

    fn collect_cell_paint_data(&mut self, cell_idx: usize) -> (CanvasPaintData, Option<RsiPaintData>) {
        let scheme = self.engine.workspace.settings.color_scheme;
        let palette = palette_for(scheme);
        let cell_opt = self
            .engine
            .workspace
            .active_tab()
            .and_then(|t| t.cells.get(cell_idx).cloned())
            .or_else(|| self.engine.workspace.active_cell().cloned());

        let (sym, tf, style, visible, right_offset, indicators, hidden_inds, compares, y_scale_zoom) =
            match cell_opt {
                Some(c) => (
                    c.symbol,
                    c.timeframe,
                    c.price_style,
                    c.visible_bars,
                    c.right_offset,
                    c.indicators,
                    c.hidden_indicators,
                    c.compares,
                    c.y_scale_zoom,
                ),
                None => (
                    galer_types::InstrumentId::new("BINANCE:BTCUSDT")
                        .unwrap_or_else(|_| std::process::abort()),
                    Timeframe::M15,
                    PriceStyle::Candles,
                    120,
                    0,
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    1.0,
                ),
            };

        let show_depth = self.engine.workspace.settings.show_depth_overlay;
        let series = self.engine.ensure_series(&sym, tf).ok().cloned();
        let mut bars = Vec::new();
        let mut start_idx = 0_usize;
        let mut end_idx = 0_usize;
        let mut total_series_len = 0_usize;
        if let Some(ref s) = series {
            if style == PriceStyle::HeikinAshi {
                let mut all: Vec<Bar> = s.to_heikin_ashi();
                if self.engine.workspace.replay.active {
                    let keep = all
                        .len()
                        .saturating_sub(self.engine.workspace.replay.cut_bars_from_end)
                        .max(20.min(all.len()));
                    all.truncate(keep);
                }
                total_series_len = all.len();
                let vis = visible.clamp(15, total_series_len.max(15));
                let back_shift = (-right_offset).max(0) as usize;
                end_idx = total_series_len
                    .saturating_sub(back_shift)
                    .max(vis.min(total_series_len));
                start_idx = end_idx.saturating_sub(vis);
                bars = all.get(start_idx..end_idx).unwrap_or(&all).to_vec();
            } else {
                let raw_len = s.len();
                total_series_len = if self.engine.workspace.replay.active {
                    raw_len
                        .saturating_sub(self.engine.workspace.replay.cut_bars_from_end)
                        .max(20.min(raw_len))
                } else {
                    raw_len
                };
                let vis = visible.clamp(15, total_series_len.max(15));
                let back_shift = (-right_offset).max(0) as usize;
                end_idx = total_series_len
                    .saturating_sub(back_shift)
                    .max(vis.min(total_series_len));
                start_idx = end_idx.saturating_sub(vis);
                bars = s.slice(start_idx, end_idx);
            }
        }

        // Apply silky 60 FPS smoothed live close to the forming right-edge candle (visual only;
        // engine keeps exact unsmoothed wire prices for execution, alerts, and indicators).
        if !self.engine.workspace.replay.active
            && end_idx == total_series_len
            && let Some((ref sp_sym, sp_tf, sp_px)) = self.smooth_price
            && sp_sym == sym.as_str()
            && sp_tf == tf
            && sp_px.is_finite()
            && sp_px > 0.0
            && let Some(last_b) = bars.last_mut()
        {
            last_b.close = sp_px;
            if sp_px > last_b.high {
                last_b.high = sp_px;
            }
            if sp_px < last_b.low {
                last_b.low = sp_px;
            }
        }

        let mut indicator_lines = Vec::new();
        let mut osc_lines: Vec<OscillatorLine> = Vec::new();
        let mut osc_titles: Vec<String> = Vec::new();
        let mut osc_bounded = true;
        if let Some(ref s) = series {
            let last_b = s.last();
            let cache_key = IndicatorCacheKey {
                symbol: sym.as_str().to_owned(),
                tf_secs: tf.seconds,
                bar_count: s.len(),
                last_time_ms: last_b.map_or(0, |b| b.time_ms),
                last_open_bits: last_b.map_or(0, |b| b.open.to_bits()),
                last_high_bits: last_b.map_or(0, |b| b.high.to_bits()),
                last_low_bits: last_b.map_or(0, |b| b.low.to_bits()),
                last_close_bits: last_b.map_or(0, |b| b.close.to_bits()),
                indicators: indicators.clone(),
                hidden_indicators: hidden_inds.clone(),
            };
            let mut cache = self.indicator_cache.borrow_mut();
            let hit = cache.get(&cell_idx).is_some_and(|c| c.key == cache_key);
            if !hit {
                let mut cached_overlays = Vec::new();
                let mut cached_oscs = Vec::new();
                let mut cached_titles = Vec::new();
                for slug in &indicators {
                    if hidden_inds.iter().any(|h| h == slug) {
                        continue;
                    }
                    let is_bounded_slug =
                        matches!(slug.as_str(), "rsi-14" | "stoch-rsi" | "mfi-14" | "adx-14");
                    for plot in galer_indicators::evaluate_slug(s, slug) {
                        if plot.overlay {
                            cached_overlays.push((plot.color_hex, plot.values));
                        } else {
                            let upper_slug = slug.to_uppercase();
                            if !cached_titles.iter().any(|t| t == &upper_slug) {
                                cached_titles.push(upper_slug);
                            }
                            let is_hist = plot.name.to_lowercase().contains("hist");
                            cached_oscs.push(CachedOscLine {
                                name: plot.name,
                                color_hex: plot.color_hex,
                                values: plot.values,
                                histogram: is_hist,
                                bounded_0_100: is_bounded_slug,
                            });
                        }
                    }
                }
                cache.insert(
                    cell_idx,
                    CachedCellIndicators {
                        key: cache_key,
                        overlay_lines: cached_overlays,
                        osc_lines: cached_oscs,
                        osc_titles: cached_titles,
                    },
                );
            }
            if let Some(entry) = cache.get(&cell_idx) {
                for (color_hex, vals) in &entry.overlay_lines {
                    let slice = vals.get(start_idx..end_idx).unwrap_or(vals).to_vec();
                    indicator_lines.push((*color_hex, slice));
                }
                for osc in &entry.osc_lines {
                    if !osc.bounded_0_100 {
                        osc_bounded = false;
                    }
                    let slice = osc.values.get(start_idx..end_idx).unwrap_or(&osc.values).to_vec();
                    osc_lines.push(OscillatorLine {
                        name: osc.name.clone(),
                        color_hex: osc.color_hex,
                        values: slice,
                        histogram: osc.histogram,
                    });
                }
                osc_titles = entry.osc_titles.clone();
            }
            drop(cache);
            // Render custom Pine Script v6 `plot(...)` lines from the latest strategy run on matching symbol/TF.
            if let Some(bt) = &self.engine.last_backtest
                && bt.symbol == sym
                && bt.timeframe == tf
                && !bt.plots.is_empty()
            {
                for plot in &bt.plots {
                    let slice = plot
                        .values
                        .get(start_idx..end_idx)
                        .unwrap_or(&plot.values)
                        .to_vec();
                    if plot.overlay {
                        indicator_lines.push((plot.color_hex, slice));
                    } else if osc_lines.is_empty() {
                        osc_bounded = plot.name.to_uppercase().contains("RSI");
                        if !osc_titles.iter().any(|t| t == &bt.script_title) {
                            osc_titles.push(bt.script_title.clone());
                        }
                        let is_hist = plot.name.to_lowercase().contains("hist");
                        osc_lines.push(OscillatorLine {
                            name: plot.name.clone(),
                            color_hex: plot.color_hex,
                            values: slice,
                            histogram: is_hist,
                        });
                    }
                }
            }
        }
        let rsi_subpane = if osc_lines.is_empty() {
            None
        } else {
            Some(RsiPaintData {
                title: osc_titles.join(" · "),
                lines: osc_lines,
                bounded_0_100: osc_bounded,
                palette,
            })
        };

        let drawing_objs = self.engine.drawings.for_instrument(&sym);
        let drawing_prices: Vec<(u32, f64)> = drawing_objs
            .iter()
            .filter_map(|d| d.points.first().map(|pt| (d.color_hex, pt.price)))
            .collect();
        let drawings: Vec<CanvasDrawing> = drawing_objs
            .iter()
            .map(|d| CanvasDrawing {
                id: d.id.clone(),
                kind: d.kind,
                points: d.points.clone(),
                color_hex: d.color_hex,
                label: d.label.clone(),
                locked: d.locked,
            })
            .collect();

        let pending_drawing = self
            .pending_drawing
            .as_ref()
            .filter(|p| p.cell_idx == cell_idx)
            .cloned();
        let measure_overlay = self
            .measure_overlay
            .as_ref()
            .filter(|m| m.cell_idx == cell_idx)
            .cloned();
        let capture_rect = self.capture_rect.filter(|r| r.cell_idx == cell_idx);

        let compare_lines: Vec<CompareOverlay> = compares
            .iter()
            .filter_map(|cmp| {
                let s = self
                    .engine
                    .series_cache
                    .get(&(cmp.symbol.to_string(), tf.seconds))
                    .or_else(|| {
                        self.engine
                            .series_cache
                            .values()
                            .find(|sv| sv.instrument == cmp.symbol)
                    })?;
                let all_c: Vec<Bar> = s.iter().collect();
                let len = all_c.len();
                let vis_c = visible.clamp(15, len.max(15));
                let back_c = (-right_offset).max(0) as usize;
                let e = len.saturating_sub(back_c).max(vis_c.min(len));
                let st = e.saturating_sub(vis_c);
                let closes = all_c
                    .get(st..e)
                    .unwrap_or(&all_c)
                    .iter()
                    .map(|b| b.close)
                    .collect();
                Some(CompareOverlay {
                    label: cmp.symbol.symbol_part().to_owned(),
                    color_hex: cmp.color_hex,
                    closes,
                })
            })
            .collect();

        let depth = self.engine.liquidity.consolidated_depth(&sym, 10).ok();
        let sync_crosshair = self.engine.workspace.layout_sync.crosshair;
        let crosshair_norm = self
            .hover_state
            .and_then(|(h_cell, rx, ry)| (h_cell == cell_idx || sync_crosshair).then_some((rx, ry)));

        (
            CanvasPaintData {
                bars,
                style,
                timeframe: tf,
                palette,
                indicator_lines,
                drawing_prices,
                drawings,
                pending_drawing,
                measure_overlay,
                capture_rect,
                compare_lines,
                chart_settings: self.engine.workspace.chart_settings.clone(),
                y_scale_zoom,
                depth,
                show_depth,
                crosshair_norm,
                snap_mode: self.engine.workspace.snap,
            },
            rsi_subpane,
        )
    }

    /// Top `36px` App Header matching `final_step_26.png` (`.quant-app-header`).
    fn render_app_header(&self, pal: ThemePalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = self.engine.workspace.tabs.clone();
        let active_id = self.engine.workspace.active_tab_id.clone();
        let quant_open = self.engine.workspace.quant_chat_open;
        let ready_agents = self
            .orchestrator
            .providers
            .iter()
            .filter(|p| p.status == galer_acp::ProviderStatus::Ready)
            .count();
        let is_dark = self.engine.workspace.settings.color_scheme == ColorScheme::Dark;
        let next_theme = if is_dark { "light" } else { "dark" };

        let mut bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .w_full()
            .h(px(38.0))
            .pl(px(12.0))
            .pr(px(8.0))
            .gap(px(8.0))
            .overflow_hidden()
            .bg(to_gpui_rgba(pal.bg))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            // Crisp pure-Rust vector brand mark + GALER wordmark (draggable title region)
            .child(
                div()
                    .id("hdr-brand-drag")
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h_full()
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .child(galer_logo(18.0, to_gpui_rgba(pal.fg_bright)))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(to_gpui_rgba(pal.border_strong))
                            .child("/"),
                    )
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("GALER"),
                    ),
            )
            // Elevated `✦ Quant` toggle pill matching Vela's exact header button
            .child(
                div()
                    .id("hdr-quant-toggle")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(if quant_open {
                        pal.selected_bg
                    } else {
                        pal.surface_elev
                    }))
                    .border_1()
                    .border_color(to_gpui_rgba(if quant_open {
                        pal.quant_text
                    } else {
                        pal.border
                    }))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.dispatch_command("quant:toggle", json!({ "open": !quant_open }), cx);
                    }))
                    .child(icon(
                        IconKind::Sparkle,
                        12.0,
                        to_gpui_rgba(if quant_open { pal.quant_text } else { pal.fg_soft }),
                    ))
                    .child("Quant"),
            )
            // Calm T3-style Workflows trigger with quiet dot indicator (zero loud borders)
            .child({
                let wf_open = self.active_popover == Some(PopoverKind::WorkflowsModal);
                let counts = self.orchestrator.counts();
                let mut btn = div()
                    .id("hdr-workflows-toggle")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(26.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(if wf_open {
                        pal.surface_elev
                    } else {
                        pal.bg
                    }))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(if wf_open {
                        pal.fg_bright
                    } else {
                        pal.fg_soft
                    }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.open_popover(PopoverKind::WorkflowsModal, None, cx);
                    }))
                    .child(icon(
                        IconKind::Workflow,
                        12.0,
                        to_gpui_rgba(if wf_open {
                            pal.fg_bright
                        } else {
                            pal.fg_muted
                        }),
                    ))
                    .child("Workflows");
                if counts.needs_you > 0 {
                    btn = btn.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .ml(px(2.0))
                            .child(
                                div()
                                    .w(px(5.0))
                                    .h(px(5.0))
                                    .rounded(px(99.0))
                                    .bg(to_gpui_rgba(Rgba8::rgb(234, 179, 8))),
                            )
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(format!("{}", counts.needs_you)),
                            ),
                    );
                }
                btn
            });

        // Subtle separator before workspace tabs
        bar = bar.child(div().w(px(1.0)).h(px(16.0)).bg(to_gpui_rgba(pal.chrome_line)));

        // Workspace tabs cleanly integrated into header bar
        for (idx, tab) in tabs.into_iter().enumerate() {
            let is_active = tab.id == active_id;
            let open_id = tab.id.clone();
            let close_id = tab.id.clone();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tab-{idx}")))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(if is_active { pal.surface_elev } else { pal.bg }))
                    .border_1()
                    .border_color(to_gpui_rgba(if is_active {
                        pal.border
                    } else {
                        pal.bg
                    }))
                    .text_size(px(11.5))
                    .text_color(to_gpui_rgba(if is_active {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.dispatch_command(
                            "workspace:open",
                            json!({ "workspaceId": open_id }),
                            cx,
                        );
                    }))
                    .child(tab.title)
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-x-{idx}")))
                            .flex()
                            .items_center()
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                this.dispatch_command(
                                    "workspace:closeTab",
                                    json!({ "workspaceId": close_id }),
                                    cx,
                                );
                            }))
                            .child(icon(IconKind::Close, 10.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            );
        }

        let live = self.live_streaming;
        bar.child(
            div()
                .id("tab-new")
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .text_size(px(13.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.dispatch_command("workspace:newTab", json!({}), cx);
                }))
                .child("+"),
        )
        .child(
            div()
                .id("hdr-drag-spacer")
                .flex_1()
                .h_full()
                .window_control_area(gpui::WindowControlArea::Drag),
        )
        // Right header actions (BYOS ACP indicator replaces Sign in / Sign up!)
        .child({
            let ws_stats = self.ws_stream.as_ref().map(LiveStreamHandle::stats);
            let is_ws_live = ws_stats.is_some_and(|s| s.connected)
                || self.engine.live_feed_source.starts_with("WS");
            let is_exch_live = self.engine.live_feed_source.starts_with("Live");
            let live_lbl = if !live {
                "PAUSED".to_owned()
            } else if is_ws_live {
                match ws_stats {
                    Some(st) if st.connected && st.wire_latency_ms > 0 && st.msgs_per_sec > 0 => {
                        format!("WS · {}ms · {}/s", st.wire_latency_ms, st.msgs_per_sec)
                    }
                    Some(st) if st.connected && st.wire_latency_ms > 0 => {
                        format!("WS · {}ms", st.wire_latency_ms)
                    }
                    _ => "WS · LIVE".to_owned(),
                }
            } else if is_exch_live {
                "LIVE · EXCH".to_owned()
            } else {
                "LIVE".to_owned()
            };
            div()
                .id("hdr-live")
                .flex()
                .items_center()
                .gap(px(5.0))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .text_size(px(11.0))
                .font_family("Consolas")
                .text_color(to_gpui_rgba(if live { pal.up } else { pal.fg_muted }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.live_streaming = !this.live_streaming;
                    if this.live_streaming && !this.offline_mode {
                        this.restart_ws_stream();
                        this.trigger_live_sync(cx);
                    } else {
                        this.ws_stream = None;
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(if live { pal.up } else { pal.fg_muted })),
                )
                .child(live_lbl)
        })
        .child(
            div()
                .id("hdr-tray")
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::TrayPopover) {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    },
                ))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::TrayPopover, None, cx);
                }))
                .child("Tray"),
        )
        .child(
            div()
                .id("hdr-palette")
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::CommandPalette) {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    },
                ))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(
                        PopoverKind::CommandPalette,
                        Some(InputTarget::CommandPaletteSearch),
                        cx,
                    );
                    this.dispatch_command("chart:actions", json!({}), cx);
                }))
                .child("Ctrl+K"),
        )
        .child(
            div()
                .id("tb-theme")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.dispatch_command("theme:set", json!({ "mode": next_theme }), cx);
                }))
                .child(icon(
                    if is_dark { IconKind::Sun } else { IconKind::Moon },
                    14.0,
                    to_gpui_rgba(pal.fg_muted),
                )),
        )
        // Bright white pill matching Vela's Sign-in button geometry, repurposed for BYO-Subscription ACP!
        .child(
            div()
                .id("hdr-acp-connect")
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(to_gpui_rgba(pal.fg_bright))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgba(pal.bg))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::ConnectAgentModal, None, cx);
                }))
                .child(format!("ACP · {ready_agents} Ready")),
        )
        .child(div().w(px(1.0)).h(px(14.0)).bg(to_gpui_rgba(pal.border_faint)))
        // Native top-right window controls (Minimize, Maximize, Close)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(
                    div()
                        .id("win-ctrl-min")
                        .w(px(28.0))
                        .h(px(26.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .hover(move |s| {
                            s.bg(to_gpui_rgba(pal.surface_elev))
                                .text_color(to_gpui_rgba(pal.fg_bright))
                        })
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|_this, _, window, cx| {
                                cx.stop_propagation();
                                window.minimize_window();
                            }),
                        )
                        .child("−"),
                )
                .child(
                    div()
                        .id("win-ctrl-max")
                        .w(px(28.0))
                        .h(px(26.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .hover(move |s| {
                            s.bg(to_gpui_rgba(pal.surface_elev))
                                .text_color(to_gpui_rgba(pal.fg_bright))
                        })
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|_this, _, window, cx| {
                                cx.stop_propagation();
                                window.zoom_window();
                            }),
                        )
                        .child("□"),
                )
                .child(
                    div()
                        .id("win-ctrl-close")
                        .w(px(28.0))
                        .h(px(26.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(14.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .hover(|s| {
                            s.bg(to_gpui_rgba(Rgba8::from_hex(0xE5484D)))
                                .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                        })
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|_this, _, window, cx| {
                                cx.stop_propagation();
                                window.remove_window();
                            }),
                        )
                        .child("×"),
                ),
        )
    }

    /// Chart `39px` Top Toolbar matching exact left-to-right controls & popovers in Vela.
    fn render_chart_topbar(&self, pal: ThemePalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cell = self.engine.workspace.active_cell();
        let sym_short = cell.map_or_else(
            || "BTCUSDT".to_owned(),
            |c| c.symbol.symbol_part().to_owned(),
        );
        let active_tf = cell.map_or(Timeframe::M15, |c| c.timeframe);
        let active_style = cell.map_or(PriceStyle::Candles, |c| c.price_style);
        let active_layout = self
            .engine
            .workspace
            .active_tab()
            .map_or(GridLayout::Single, |t| t.layout);
        let replay_active = self.engine.workspace.replay.active;
        let pinned_tfs: Vec<Timeframe> = if self.engine.workspace.timeframe_favorites.is_empty() {
            vec![
                Timeframe::M1,
                Timeframe::M5,
                Timeframe::M15,
                Timeframe::H1,
                Timeframe::H4,
                Timeframe::D1,
            ]
        } else {
            self.engine.workspace.timeframe_favorites.clone()
        };
        let sep = || div().w(px(1.0)).h(px(18.0)).bg(to_gpui_rgba(pal.chrome_line));

        let mut bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .w_full()
            .h(px(39.0))
            .px(px(8.0))
            .gap(px(3.0))
            .overflow_hidden()
            .bg(to_gpui_rgba(pal.bg))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            // 1. Searchable Symbol modal (`Search BTCUSDT`)
            .child(
                div()
                    .id("tb-symbol-search")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(
                        if self.active_popover == Some(PopoverKind::SymbolSearch) {
                            pal.surface_elev
                        } else {
                            pal.bg
                        },
                    ))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.open_popover(
                            PopoverKind::SymbolSearch,
                            Some(InputTarget::SymbolSearch),
                            cx,
                        );
                    }))
                    .child(icon(IconKind::Search, 14.0, to_gpui_rgba(pal.fg_muted)))
                    .child(sym_short),
            )
            // 2. Compare / add symbol (`PlusCircle`) -> CompareSymbol modal
            .child(
                div()
                    .id("tb-compare")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(
                        if self.active_popover == Some(PopoverKind::CompareSymbol) {
                            pal.surface_elev
                        } else {
                            pal.bg
                        },
                    ))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.open_popover(
                            PopoverKind::CompareSymbol,
                            Some(InputTarget::CompareSearch),
                            cx,
                        );
                    }))
                    .child(icon(IconKind::PlusCircle, 15.0, to_gpui_rgba(pal.fg_muted))),
            )
            .child(sep());

        // 3. Pinned Timeframes inline + Custom Timeframe dropdown (`▾`)
        for tf in pinned_tfs {
            let lbl = tf.label();
            let lbl_c = lbl.clone();
            let selected = tf == active_tf;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tb-tf-{lbl}")))
                    .flex()
                    .items_center()
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(if selected { pal.surface_elev } else { pal.bg }))
                    .text_size(px(12.0))
                    .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(to_gpui_rgba(if selected { pal.fg_bright } else { pal.fg_muted }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.dispatch_command(
                            "chart:setTimeframe",
                            json!({ "timeframe": lbl_c }),
                            cx,
                        );
                    }))
                    .child(lbl),
            );
        }

        bar.child(
            div()
                .id("tb-tf-menu")
                .flex()
                .items_center()
                .gap(px(3.0))
                .h(px(26.0))
                .px(px(5.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::TimeframeMenu) {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(
                        PopoverKind::TimeframeMenu,
                        Some(InputTarget::CustomTimeframe),
                        cx,
                    );
                }))
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
        )
        .child(sep())
        .child(
            // 4. Price style dropdown (all 12 Vela chart styles)
            div()
                .id("tb-style")
                .flex()
                .items_center()
                .gap(px(5.0))
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::ChartStyleMenu) {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::ChartStyleMenu, None, cx);
                }))
                .child(icon(IconKind::Candles, 15.0, to_gpui_rgba(pal.fg_bright)))
                .child(active_style.label())
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
        )
        .child(sep())
        .child(
            // 5. Layout grid + 6 Sync switches popover
            div()
                .id("tb-layout")
                .flex()
                .items_center()
                .gap(px(5.0))
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::LayoutMenu) {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::LayoutMenu, None, cx);
                }))
                .child(icon(IconKind::LayoutGrid, 14.0, to_gpui_rgba(pal.fg_soft)))
                .child(active_layout.id())
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
        )
        .child(sep())
        .child(
            // 6. Indicators Library modal
            div()
                .id("tb-indicators")
                .flex()
                .items_center()
                .gap(px(4.0))
                .h(px(26.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::IndicatorsModal) {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(
                        PopoverKind::IndicatorsModal,
                        Some(InputTarget::IndicatorSearch),
                        cx,
                    );
                }))
                .child(icon(IconKind::Indicators, 15.0, to_gpui_rgba(pal.fg_soft))),
        )
        .child(
            // Favorite indicators quick dropdown
            div()
                .id("tb-fav-indicators")
                .w(px(20.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::FavoriteIndicatorsMenu) {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::FavoriteIndicatorsMenu, None, cx);
                }))
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
        )
        .child(
            // Bookmark / saved indicator templates dropdown
            div()
                .id("tb-bookmark")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::IndicatorTemplatesMenu) {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::IndicatorTemplatesMenu, None, cx);
                }))
                .child(icon(IconKind::Bookmark, 14.0, to_gpui_rgba(pal.fg_muted))),
        )
        .child(
            // 7. Interactive Bar Replay toggle
            div()
                .id("tb-replay")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(if replay_active {
                    pal.selected_bg
                } else {
                    pal.bg
                }))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.dispatch_command("replay:control", json!({ "action": "toggle" }), cx);
                }))
                .child(icon(
                    IconKind::Replay,
                    15.0,
                    to_gpui_rgba(if replay_active {
                        pal.quant_text
                    } else {
                        pal.fg_muted
                    }),
                )),
        )
        .child(sep())
        .child(
            // 8. Undo / Redo
            div()
                .id("tb-undo")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.dispatch_command("chart:undo", json!({}), cx);
                }))
                .child(icon(
                    IconKind::Undo,
                    14.0,
                    to_gpui_rgba(if self.engine.can_undo() {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }),
                )),
        )
        .child(
            div()
                .id("tb-redo")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.dispatch_command("chart:redo", json!({}), cx);
                }))
                .child(icon(
                    IconKind::Redo,
                    14.0,
                    to_gpui_rgba(if self.engine.can_redo() {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }),
                )),
        )
        .child(
            // Workspaces popover
            div()
                .id("tb-monitor")
                .flex()
                .items_center()
                .gap(px(3.0))
                .h(px(26.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(
                    if self.active_popover == Some(PopoverKind::WorkspacesMenu) {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::WorkspacesMenu, None, cx);
                }))
                .child(icon(IconKind::Monitor, 14.0, to_gpui_rgba(pal.fg_muted)))
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
        )
        .child(
            // Fullscreen / chart focus toggle
            div()
                .id("tb-fullscreen")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    let any_open = this.engine.workspace.right_dock_open
                        || this.engine.workspace.quant_chat_open
                        || this.engine.workspace.bottom_open;
                    if any_open {
                        this.dispatch_command("inspector:set", json!({ "open": false }), cx);
                        this.dispatch_command("quant:toggle", json!({ "open": false }), cx);
                        this.dispatch_command("bottom:set", json!({ "open": false }), cx);
                    } else {
                        this.dispatch_command("inspector:set", json!({ "open": true }), cx);
                    }
                }))
                .child(icon(IconKind::Fullscreen, 14.0, to_gpui_rgba(pal.fg_muted))),
        )
        .child(div().flex_1())
        // 9. Right-aligned `+ Trade` bordered pill matching `.lux-broker-button`
        .child(
            div()
                .id("tb-trade")
                .h(px(28.0))
                .px(px(11.0))
                .rounded(px(6.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .items_center()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_gpui_rgba(pal.fg_bright))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.dispatch_command("trading:open", json!({ "tab": "order" }), cx);
                }))
                .child("+ Trade"),
        )
    }

    /// Left `48px` Drawing Rail matching Vela's 7 tool groups + `— more` flyouts, Capture, Measure,
    /// Eraser, Magnet submenu, Stay, Sync across charts, Favorites bar, and Collapse.
    fn render_left_drawing_rail(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let armed = self.engine.workspace.armed_tool.clone();
        let snap = self.engine.workspace.snap;
        let stay = self.engine.workspace.stay_in_drawing;
        let sync_all = self.engine.workspace.sync_drawings_all_charts;
        let fav_bar = self.engine.workspace.settings.favorites_bar;
        let mode = self.engine.workspace.drawing_mode;
        let collapsed = self.engine.workspace.drawing_rail_collapsed;

        if collapsed {
            return div()
                .id("left-drawing-rail-collapsed")
                .flex()
                .flex_col()
                .flex_shrink_0()
                .items_center()
                .justify_end()
                .w(px(24.0))
                .h_full()
                .min_h(px(0.0))
                .overflow_hidden()
                .pb(px(10.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_r_1()
                .border_color(to_gpui_rgba(pal.chrome_line))
                .child(
                    div()
                        .id("dtb-expand")
                        .cursor_pointer()
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                            this.dispatch_command("drawings:toggleRail", json!({}), cx);
                        }))
                        .child(icon(IconKind::ExpandRight, 14.0, to_gpui_rgba(pal.fg_muted))),
                );
        }

        let ptr_active = armed.is_none() && mode.is_none();
        let mut rail = div()
            .id("left-drawing-rail")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .w(px(48.0))
            .h_full()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .py(px(7.0))
            .gap(px(4.0))
            .bg(to_gpui_rgba(pal.bg))
            .border_r_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .child(
                div()
                    .id("tool-pointer")
                    .w(px(34.0))
                    .h(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .bg(to_gpui_rgba(if ptr_active { pal.fg_bright } else { pal.bg }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.pending_drawing = None;
                        this.measure_overlay = None;
                        this.capture_rect = None;
                        this.capture_dragging = false;
                        this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                        this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                    }))
                    .child(icon(
                        IconKind::Cursor,
                        16.0,
                        to_gpui_rgba(if ptr_active { pal.bg } else { pal.fg_muted }),
                    )),
            );

        let catalog = drawing_catalog();
        let groups: [(&str, &str, IconKind); 7] = [
            ("Lines", "trendline", IconKind::Trendline),
            ("Fibonacci", "fib-retracement", IconKind::Fib),
            ("Patterns", "xabcd", IconKind::Patterns),
            ("Measurements", "long-position", IconKind::LongShort),
            ("Shapes", "rect", IconKind::Rect),
            ("Text", "text", IconKind::Text),
            ("Icons", "flag", IconKind::Flag),
        ];

        for (group_name, default_tid, ik) in groups {
            let group_armed_id = armed.as_deref().and_then(|aid| {
                catalog
                    .iter()
                    .find(|s| s.id == aid && s.group == group_name)
                    .map(|s| s.id.clone())
            });
            let is_armed = group_armed_id.is_some();
            let arm_tid = group_armed_id.unwrap_or_else(|| default_tid.to_owned());
            let flyout_open = self.active_popover
                == Some(PopoverKind::DrawingGroupFlyout(group_name.to_owned()));
            let grp_owned = group_name.to_owned();

            let display_ik = if arm_tid == "brush" { IconKind::Brush } else { ik };
            rail = rail.child(
                div()
                    .flex()
                    .items_center()
                    .w(px(44.0))
                    .h(px(28.0))
                    .pl(px(4.0))
                    .gap(px(1.0))
                    .child(
                        // Main icon ARMS the tool (never auto-places on rail click!)
                        div()
                            .id(SharedString::from(format!("tool-grp-{group_name}")))
                            .w(px(29.0))
                            .h(px(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(7.0))
                            .bg(to_gpui_rgba(if is_armed {
                                pal.fg_bright
                            } else if flyout_open {
                                pal.surface_elev
                            } else {
                                pal.bg
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.pending_drawing = None;
                                    this.dispatch_command(
                                        "chart:setMode",
                                        json!({ "mode": null }),
                                        cx,
                                    );
                                    this.dispatch_command(
                                        "chart:setTool",
                                        json!({ "type": arm_tid }),
                                        cx,
                                    );
                                }),
                            )
                            .child(icon(
                                display_ik,
                                15.0,
                                to_gpui_rgba(if is_armed { pal.bg } else { pal.fg_muted }),
                            )),
                    )
                    .child(
                        // Subtle right-side `›` flyout opener for searchable `— more` tool group
                        div()
                            .id(SharedString::from(format!("tool-more-{group_name}")))
                            .w(px(10.0))
                            .h(px(26.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgba(if flyout_open {
                                pal.fg_bright
                            } else {
                                pal.border_strong
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.open_popover(
                                        PopoverKind::DrawingGroupFlyout(grp_owned.clone()),
                                        Some(InputTarget::DrawingFlyoutSearch),
                                        cx,
                                    );
                                }),
                            )
                            .child("›"),
                    ),
            );
        }

        let next_capture = if mode == Some(DrawingMode::Capture) {
            Value::Null
        } else {
            json!("capture")
        };
        let next_measure = if mode == Some(DrawingMode::Measure) {
            Value::Null
        } else {
            json!("measure")
        };
        let next_erase = if mode == Some(DrawingMode::Eraser) {
            Value::Null
        } else {
            json!("eraser")
        };

        rail.child(
            div()
                .w(px(22.0))
                .h(px(1.0))
                .my(px(2.0))
                .bg(to_gpui_rgba(pal.border_faint)),
        )
        .child(
            // Capture area for Quant (drag chart region -> analyze in ACP Quant)
            div()
                .id("tool-quant-capture")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(if mode == Some(DrawingMode::Capture) {
                    pal.selected_bg
                } else {
                    pal.bg
                }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.pending_drawing = None;
                    this.capture_rect = None;
                    this.capture_dragging = false;
                    this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                    this.dispatch_command("chart:setMode", json!({ "mode": next_capture }), cx);
                }))
                .child(icon(
                    IconKind::CaptureFrame,
                    15.0,
                    to_gpui_rgba(if mode == Some(DrawingMode::Capture) {
                        pal.quant_text
                    } else {
                        pal.fg_muted
                    }),
                )),
        )
        .child(
            div()
                .id("tool-measure")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(if mode == Some(DrawingMode::Measure) {
                    pal.fg_bright
                } else {
                    pal.bg
                }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.pending_drawing = None;
                    if mode == Some(DrawingMode::Measure) {
                        this.measure_overlay = None;
                    }
                    this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                    this.dispatch_command("chart:setMode", json!({ "mode": next_measure }), cx);
                }))
                .child(icon(
                    IconKind::Measure,
                    16.0,
                    to_gpui_rgba(if mode == Some(DrawingMode::Measure) {
                        pal.bg
                    } else {
                        pal.fg_muted
                    }),
                )),
        )
        .child(
            div()
                .id("tool-eraser")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(if mode == Some(DrawingMode::Eraser) {
                    pal.fg_bright
                } else {
                    pal.bg
                }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.pending_drawing = None;
                    this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                    this.dispatch_command("chart:setMode", json!({ "mode": next_erase }), cx);
                }))
                .child(icon(
                    IconKind::Eraser,
                    16.0,
                    to_gpui_rgba(if mode == Some(DrawingMode::Eraser) {
                        pal.bg
                    } else {
                        pal.fg_muted
                    }),
                )),
        )
        .child(
            // Magnet snap submenu (`Off | Weak | Strong`)
            div()
                .id("tool-snap")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(
                    if snap != SnapMode::Off
                        || self.active_popover == Some(PopoverKind::MagnetMenu)
                    {
                        pal.surface_elev
                    } else {
                        pal.bg
                    },
                ))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::MagnetMenu, None, cx);
                }))
                .child(icon(
                    IconKind::Magnet,
                    16.0,
                    to_gpui_rgba(if snap != SnapMode::Off {
                        pal.accent_bright
                    } else {
                        pal.fg_muted
                    }),
                )),
        )
        .child(
            div()
                .id("tool-stay")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(if stay { pal.surface_elev } else { pal.bg }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.dispatch_command("chart:setStay", json!({ "on": !stay }), cx);
                }))
                .child(icon(
                    IconKind::Stay,
                    15.0,
                    to_gpui_rgba(if stay { pal.fg_bright } else { pal.fg_muted }),
                )),
        )
        .child(
            // Sync drawings across all charts
            div()
                .id("tool-sync-drawings")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(if sync_all { pal.surface_elev } else { pal.bg }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.dispatch_command(
                        "chart:updateSettings",
                        json!({ "key": "syncDrawings", "value": !sync_all }),
                        cx,
                    );
                }))
                .child(icon(
                    IconKind::SyncArrows,
                    14.0,
                    to_gpui_rgba(if sync_all { pal.accent_bright } else { pal.fg_muted }),
                )),
        )
        .child(div().flex_1())
        .child(
            div()
                .id("tool-favbar")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(if fav_bar { pal.surface_elev } else { pal.bg }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.dispatch_command("chart:setFavoritesBar", json!({ "on": !fav_bar }), cx);
                }))
                .child(icon(
                    IconKind::Star,
                    15.0,
                    to_gpui_rgba(if fav_bar { pal.flare_warm } else { pal.fg_muted }),
                )),
        )
        .child(
            div()
                .id("dtb-collapse")
                .w(px(34.0))
                .h(px(27.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.dispatch_command("drawings:toggleRail", json!({}), cx);
                }))
                .child(icon(IconKind::CollapseLeft, 14.0, to_gpui_rgba(pal.fg_muted))),
        )
    }

    /// Chart Canvas Host with exact Vela floating OHLCV HUD, center watermark, numeric right price axis,
    /// live colored price + countdown pill, numeric bottom time axis, and optional RSI-14 subpane.
    fn render_chart_stage(
        &mut self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (rows, cols) = self
            .engine
            .workspace
            .active_tab()
            .map_or((1, 1), |t| t.layout.dimensions());
        let active_cell_idx = self
            .engine
            .workspace
            .active_tab()
            .map_or(0, |t| t.active_cell);

        let total_cells = rows.saturating_mul(cols);
        self.cell_bounds
            .borrow_mut()
            .retain(|k, _| *k < total_cells);

        let (_, active_rsi) = self.collect_cell_paint_data(active_cell_idx);
        let cs = self.engine.workspace.chart_settings.clone();

        let mut grid_rows = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .w_full()
            .overflow_hidden()
            .gap(px(2.0));
        let mut cell_cursor = 0_usize;

        for _r in 0..rows {
            let mut row_div = div()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .overflow_hidden()
                .gap(px(2.0));
            for _c in 0..cols {
                let idx = cell_cursor;
                cell_cursor = cell_cursor.saturating_add(1);
                let (cell_data, _) = self.collect_cell_paint_data(idx);
                let axis = cell_data.compute_axis_summary();
                let measure_badge = cell_data
                    .measure_overlay
                    .as_ref()
                    .and_then(|m| compute_measure_badge(&cell_data, m));
                let last_bar = cell_data.bars.last().copied();
                let cell_meta = self
                    .engine
                    .workspace
                    .active_tab()
                    .and_then(|t| t.cells.get(idx).cloned())
                    .or_else(|| self.engine.workspace.active_cell().cloned());
                let (sym_short, exch, tf_lbl, inds, hidden_inds, compares) = match cell_meta {
                    Some(c) => (
                        c.symbol.symbol_part().to_owned(),
                        c.symbol.exchange_part().unwrap_or("GLOBAL").to_owned(),
                        c.timeframe.label(),
                        c.indicators,
                        c.hidden_indicators,
                        c.compares,
                    ),
                    None => (
                        "BTCUSDT".to_owned(),
                        "BINANCE".to_owned(),
                        "15m".to_owned(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    ),
                };

                let display_bar = axis.crosshair.as_ref().map(|c| c.bar).or(last_bar);
                let (ohlc_vals, delta_str, vol_str, up) = if let Some(b) = display_bar {
                    let delta = b.close - b.open;
                    let pct = if b.open > 0.0 { (delta / b.open) * 100.0 } else { 0.0 };
                    (
                        Some((
                            format_price(b.open),
                            format_price(b.high),
                            format_price(b.low),
                            format_price(b.close),
                        )),
                        format!("{delta:+.2} ({pct:+.2}%)"),
                        format!("Volume {:.2}", b.volume),
                        b.is_bullish(),
                    )
                } else {
                    (None, String::new(), String::new(), true)
                };

                let focused = idx == active_cell_idx;
                let bounds_rc = Rc::clone(&self.cell_bounds);
                let cell_canvas = canvas(
                    move |bounds, _window, _cx| {
                        bounds_rc.borrow_mut().insert(idx, bounds);
                        bounds
                    },
                    move |bounds: Bounds<Pixels>, _prepaint, window: &mut Window, _cx| {
                        paint_gpui_chart(bounds, &cell_data, window);
                    },
                )
                .size_full();

                // Right numeric price axis (`78px` wide, vertical drag-to-scale + double-click auto-scale reset)
                let mut price_axis = div()
                    .id(SharedString::from(format!("price-axis-{idx}")))
                    .relative()
                    .w(px(78.0))
                    .h_full()
                    .bg(to_gpui_rgba(pal.bg))
                    .border_l_1()
                    .border_color(to_gpui_rgba(pal.chrome_line))
                    .font_family("Consolas")
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(tab) = this.engine.workspace.active_tab_mut() {
                                tab.active_cell = idx;
                            }
                            if ev.click_count >= 2 {
                                this.drag_y_scale = None;
                                this.dispatch_command(
                                    "chart:setYZoom",
                                    json!({ "zoom": 1.0 }),
                                    cx,
                                );
                            } else {
                                this.drag_y_scale = Some((f32::from(ev.position.y), idx));
                            }
                        }),
                    );

                for tick in &axis.price_ticks {
                    let major = tick.major;
                    price_axis = price_axis.child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .right(px(6.0))
                            .top(relative(tick.y_frac))
                            .mt(px(-7.0))
                            .h(px(14.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .w(px(if major { 5.0 } else { 3.0 }))
                                    .h(px(1.0))
                                    .bg(to_gpui_rgba(if major {
                                        pal.fg_soft
                                    } else {
                                        pal.border
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(if major {
                                        pal.fg
                                    } else {
                                        pal.fg_muted
                                    }))
                                    .child(tick.label.clone()),
                            ),
                    );
                }

                // Live colored price + countdown pill pixel-locked to dashed last-price line!
                if cs.show_last_price_label {
                    let badge_bg = if axis.last_bullish { pal.up } else { pal.down };
                    let mut pill = div()
                        .absolute()
                        .left(px(0.0))
                        .right(px(3.0))
                        .top(relative(axis.last_price_y_frac.clamp(0.04, 0.90)))
                        .mt(px(if cs.show_countdown { -15.0 } else { -10.0 }))
                        .px(px(6.0))
                        .py(px(3.0))
                        .rounded(px(3.0))
                        .bg(to_gpui_rgba(badge_bg))
                        .flex()
                        .flex_col()
                        .whitespace_nowrap()
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                                .child(format_price(axis.last_price)),
                        );
                    if cs.show_countdown {
                        pill = pill.child(
                            div()
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgba(Rgba8::rgba(255, 255, 255, 220)))
                                .child(axis.countdown.clone()),
                        );
                    }
                    price_axis = price_axis.child(pill);
                }

                // TradingView interactive crosshair price badge pixel-locked to exact cursor Y
                if let Some(ch) = &axis.crosshair {
                    price_axis = price_axis.child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .right(px(3.0))
                            .top(relative(ch.y_frac.clamp(0.015, 0.985)))
                            .mt(px(-9.0))
                            .h(px(18.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .bg(to_gpui_rgba(pal.border_strong))
                            .flex()
                            .items_center()
                            .justify_end()
                            .whitespace_nowrap()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(ch.price_label.clone()),
                    );
                }

                // Bottom numeric time axis (`22px` tall, TradingView priority-weighted marks)
                let mut time_axis = div()
                    .relative()
                    .flex_shrink_0()
                    .h(px(22.0))
                    .mr(px(78.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .border_t_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .font_family("Consolas");
                for t in &axis.time_ticks {
                    time_axis = time_axis.child(
                        div()
                            .absolute()
                            .top(px(4.0))
                            .left(relative(t.x_frac))
                            .ml(px(-26.0))
                            .w(px(52.0))
                            .flex()
                            .justify_center()
                            .whitespace_nowrap()
                            .text_size(px(10.5))
                            .font_weight(if t.is_major_date {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(to_gpui_rgba(if t.is_major_date {
                                pal.fg
                            } else {
                                pal.fg_muted
                            }))
                            .child(t.label.clone()),
                    );
                }
                if let Some(ch) = &axis.crosshair {
                    time_axis = time_axis.child(
                        div()
                            .absolute()
                            .top(px(2.0))
                            .left(relative(ch.x_frac.clamp(0.04, 0.96)))
                            .ml(px(-44.0))
                            .w(px(88.0))
                            .h(px(18.0))
                            .rounded(px(3.0))
                            .bg(to_gpui_rgba(pal.border_strong))
                            .flex()
                            .items_center()
                            .justify_center()
                            .whitespace_nowrap()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(ch.time_label.clone()),
                    );
                }

                // Floating top-left `.vela-statusline` OHLCV + interactive Indicator & Compare chips
                let mut statusline = div()
                    .absolute()
                    .top(px(8.0))
                    .left(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0));

                if cs.show_symbol_name {
                    statusline = statusline.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded(px(99.0))
                                    .bg(to_gpui_rgba(pal.flare_warm))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgba(pal.bg))
                                    .child(sym_short.chars().next().unwrap_or('G').to_string()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(sym_short.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(format!("· {exch} · {tf_lbl}")),
                            )
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded(px(99.0))
                                    .bg(to_gpui_rgba(pal.up)),
                            ),
                    );
                }

                if cs.show_ohlc || cs.show_bar_change {
                    let val_col = to_gpui_rgba(if up { pal.up } else { pal.down });
                    let lbl_col = to_gpui_rgba(pal.fg_muted);
                    let mut row = div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .font_family("Consolas")
                        .text_size(px(11.0));
                    if cs.show_ohlc
                        && let Some((o, h, l, c)) = ohlc_vals
                    {
                        row = row
                            .child(div().flex().gap(px(2.0)).child(div().text_color(lbl_col).child("O")).child(div().text_color(val_col).child(o)))
                            .child(div().flex().gap(px(2.0)).child(div().text_color(lbl_col).child("H")).child(div().text_color(val_col).child(h)))
                            .child(div().flex().gap(px(2.0)).child(div().text_color(lbl_col).child("L")).child(div().text_color(val_col).child(l)))
                            .child(div().flex().gap(px(2.0)).child(div().text_color(lbl_col).child("C")).child(div().text_color(val_col).child(c)));
                    }
                    if cs.show_bar_change {
                        row = row.child(div().text_color(val_col).child(delta_str));
                    }
                    statusline = statusline.child(row);
                }

                if cs.show_indicator_titles {
                    let mut ind_row = div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .child(div().text_color(to_gpui_rgba(pal.fg_muted)).child(vol_str));

                    for (i_idx, slug) in inds.iter().enumerate() {
                        let is_hidden = hidden_inds.iter().any(|h| h == slug);
                        let slug_vis = slug.clone();
                        let slug_rm = slug.clone();
                        ind_row = ind_row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(to_gpui_rgba(Rgba8::rgba(
                                    pal.surface_elev.r,
                                    pal.surface_elev.g,
                                    pal.surface_elev.b,
                                    195,
                                )))
                                .child(
                                    div()
                                        .text_color(to_gpui_rgba(if is_hidden {
                                            pal.fg_muted
                                        } else {
                                            pal.quant_text
                                        }))
                                        .child(slug.clone()),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("hud-ind-vis-{idx}-{i_idx}")))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.dispatch_command(
                                                    "chart:toggleIndicatorVisibility",
                                                    json!({ "slug": slug_vis }),
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(icon(
                                            if is_hidden { IconKind::EyeOff } else { IconKind::Eye },
                                            10.0,
                                            to_gpui_rgba(pal.fg_muted),
                                        )),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("hud-ind-rm-{idx}-{i_idx}")))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.dispatch_command(
                                                    "chart:removeIndicator",
                                                    json!({ "slug": slug_rm }),
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(icon(IconKind::Close, 9.0, to_gpui_rgba(pal.fg_muted))),
                                ),
                        );
                    }

                    for (c_idx, cmp) in compares.iter().enumerate() {
                        let cmp_full = cmp.symbol.to_string();
                        let cmp_short = cmp.symbol.symbol_part().to_owned();
                        let cmp_col = Rgba8::from_hex(cmp.color_hex);
                        ind_row = ind_row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded(px(99.0))
                                        .bg(to_gpui_rgba(cmp_col)),
                                )
                                .child(
                                    div()
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(cmp_short),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("hud-cmp-rm-{idx}-{c_idx}")))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.dispatch_command(
                                                    "chart:removeCompare",
                                                    json!({ "symbol": cmp_full }),
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(icon(IconKind::Close, 9.0, to_gpui_rgba(pal.fg_muted))),
                                ),
                        );
                    }
                    statusline = statusline.child(ind_row);
                }

                // Subtle bottom-left GALER minimalist geometric mark
                let corner_mark = div()
                    .absolute()
                    .left(px(12.0))
                    .bottom(px(10.0))
                    .child(galer_logo(
                        20.0,
                        to_gpui_rgba(Rgba8::rgba(pal.fg_bright.r, pal.fg_bright.g, pal.fg_bright.b, 175)),
                    ));

                let mut plot_wrap = div()
                    .relative()
                    .flex_1()
                    .size_full()
                    .cursor(CursorStyle::Crosshair)
                    .child(cell_canvas);

                if cs.show_watermark {
                    plot_wrap = plot_wrap.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_size(px(36.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgba(Rgba8::rgba(
                                        pal.fg.r, pal.fg.g, pal.fg.b, 14,
                                    )))
                                    .child(format!("{sym_short} · {tf_lbl}")),
                            ),
                    );
                }

                // Live Measure Ruler floating summary pill (`+1,240.50 (+1.32%) · 18 bars · 4h 30m`)
                if let Some(mb) = measure_badge {
                    let pill_bg = if mb.is_up {
                        Rgba8::rgb(41, 98, 255)
                    } else {
                        Rgba8::rgb(242, 54, 69)
                    };
                    plot_wrap = plot_wrap.child(
                        div()
                            .absolute()
                            .left(relative(mb.x_frac.clamp(0.08, 0.85)))
                            .top(relative(mb.y_frac.clamp(0.06, 0.90)))
                            .ml(px(-95.0))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(pill_bg))
                            .font_family("Consolas")
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                            .whitespace_nowrap()
                            .child(mb.text),
                    );
                }

                plot_wrap = plot_wrap.child(corner_mark).child(statusline);

                let cell_box = div()
                    .id(SharedString::from(format!("chart-cell-{idx}")))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_hidden()
                    .border_1()
                    .border_color(to_gpui_rgba(if focused && (rows > 1 || cols > 1) {
                        pal.accent_bright
                    } else {
                        pal.bg
                    }))
                    .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                        if let Some(tab) = this.engine.workspace.active_tab_mut() {
                            tab.active_cell = idx;
                        }
                        let dy = match ev.delta {
                            ScrollDelta::Pixels(p) => f32::from(p.y),
                            ScrollDelta::Lines(p) => p.y * 16.0,
                        };
                        if dy.abs() < 0.01 {
                            return;
                        }
                        let cur_vis = this
                            .engine
                            .workspace
                            .active_cell()
                            .map_or(120, |c| c.visible_bars)
                            as f64;
                        let base_target = this
                            .smooth_zoom
                            .filter(|z| z.cell_idx == idx)
                            .map_or(cur_vis, |z| z.target_bars);
                        // Proportional smooth zoom (~11% per notch, gentle micro-steps for trackpads)
                        let notches = (f64::from(dy) / 24.0).clamp(-3.0, 3.0);
                        let factor = 0.89_f64.powf(notches);
                        let next_target = (base_target * factor).clamp(20.0, 400.0);
                        let first_delta = ((next_target - cur_vis) * 0.35).round() as i64;
                        let cur_after = (cur_vis + (first_delta as f64)).clamp(20.0, 400.0);
                        this.smooth_zoom = Some(SmoothZoomState {
                            cell_idx: idx,
                            current_bars: cur_after,
                            target_bars: next_target,
                        });
                        let cmd_delta = if first_delta != 0 {
                            first_delta
                        } else if dy > 0.0 {
                            -1
                        } else {
                            1
                        };
                        this.dispatch_command("chart:zoom", json!({ "delta": cmd_delta }), cx);
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, _, _, cx| {
                        this.pending_drawing = None;
                        this.measure_overlay = None;
                        this.capture_rect = None;
                        this.capture_dragging = false;
                        if this.engine.workspace.armed_tool.is_some() {
                            this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                        }
                        if this.engine.workspace.drawing_mode.is_some() {
                            this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.focused_input = None;
                        if let Some(tab) = this.engine.workspace.active_tab_mut() {
                            tab.active_cell = idx;
                        }
                        let mx = f32::from(ev.position.x);
                        let my = f32::from(ev.position.y);
                        let mode = this.engine.workspace.drawing_mode;

                        if mode == Some(DrawingMode::Capture) {
                            if let Some((rx, ry, _, _)) = this.canvas_point_at(idx, mx, my) {
                                this.capture_rect = Some(CaptureRect {
                                    cell_idx: idx,
                                    x0: rx,
                                    y0: ry,
                                    x1: rx,
                                    y1: ry,
                                });
                                this.capture_dragging = true;
                                cx.notify();
                            }
                            return;
                        }

                        if mode == Some(DrawingMode::Measure) {
                            if let Some((_, _, pt, paint_data)) = this.canvas_point_at(idx, mx, my) {
                                if let Some(ref mut m) = this.measure_overlay
                                    && m.cell_idx == idx
                                    && !m.locked
                                {
                                    m.cursor = pt;
                                    m.locked = true;
                                } else {
                                    let tf_ms = i64::from(paint_data.timeframe.seconds)
                                        .saturating_mul(1_000);
                                    this.measure_overlay = Some(MeasureOverlay {
                                        cell_idx: idx,
                                        anchor: pt,
                                        cursor: pt,
                                        locked: false,
                                        timeframe_ms: tf_ms,
                                    });
                                }
                                cx.notify();
                            }
                            return;
                        }

                        if mode == Some(DrawingMode::Eraser) {
                            if let Some((rx, ry, _, paint_data)) = this.canvas_point_at(idx, mx, my)
                                && let Some(hit_id) = hit_test_drawing(&paint_data, rx, ry)
                            {
                                this.dispatch_command(
                                    "chart:removeDrawing",
                                    json!({ "id": hit_id }),
                                    cx,
                                );
                            }
                            return;
                        }

                        if let Some(armed) = this.engine.workspace.armed_tool.clone() {
                            if let Some((_, _, pt, _)) = this.canvas_point_at(idx, mx, my) {
                                let kind = DrawingKind::from_tool_id(&armed)
                                    .unwrap_or(DrawingKind::Trendline);
                                if kind.required_points() <= 1 {
                                    this.dispatch_command(
                                        "chart:addDrawing",
                                        json!({
                                            "type": armed,
                                            "points": [{ "time_ms": pt.time_ms, "price": pt.price }]
                                        }),
                                        cx,
                                    );
                                } else if let Some(pending) = this.pending_drawing.take()
                                    && pending.cell_idx == idx
                                {
                                    this.dispatch_command(
                                        "chart:addDrawing",
                                        json!({
                                            "type": armed,
                                            "points": [
                                                { "time_ms": pending.anchor.time_ms, "price": pending.anchor.price },
                                                { "time_ms": pt.time_ms, "price": pt.price }
                                            ]
                                        }),
                                        cx,
                                    );
                                } else {
                                    this.pending_drawing = Some(PendingDrawing {
                                        cell_idx: idx,
                                        kind,
                                        anchor: pt,
                                        cursor: pt,
                                        color_hex: 0x0038_C0FD,
                                    });
                                    this.status_banner = format!(
                                        "{}: click second anchor point (Esc to cancel)",
                                        kind.label()
                                    );
                                    cx.notify();
                                }
                            }
                        } else {
                            this.pan_inertia = None;
                            this.drag_pan = Some(DragPanState {
                                last_x: mx,
                                cell_idx: idx,
                                residual_px: 0.0,
                                last_at: Instant::now(),
                                velocity_bars_per_sec: 0.0,
                            });
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(0.0))
                            .min_w(px(0.0))
                            .w_full()
                            .overflow_hidden()
                            .child(plot_wrap)
                            .child(price_axis),
                    )
                    .child(time_axis);

                row_div = row_div.child(cell_box);
            }
            grid_rows = grid_rows.child(row_div);
        }

        let mut container = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(260.0))
            .min_h(px(0.0))
            .h_full()
            .overflow_hidden()
            .bg(to_gpui_rgba(pal.bg))
            .child(grid_rows);

        if let Some(rsi_data) = active_rsi {
            let sub_title = rsi_data.title.clone();
            let sub_readout: String = rsi_data
                .lines
                .iter()
                .take(3)
                .filter_map(|l| {
                    l.values
                        .iter()
                        .rev()
                        .flatten()
                        .next()
                        .map(|v| format!("{} {:.2}", l.name, v))
                })
                .collect::<Vec<_>>()
                .join(" · ");
            let rsi_canvas = canvas(
                move |bounds, _window, _cx| bounds,
                move |bounds: Bounds<Pixels>, _prepaint, window: &mut Window, _cx| {
                    paint_rsi_subpane(bounds, &rsi_data, window);
                },
            )
            .size_full();
            container = container.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .h(px(84.0))
                    .border_t_1()
                    .border_color(to_gpui_rgba(pal.chrome_line))
                    .bg(to_gpui_rgba(pal.bg))
                    .child(rsi_canvas)
                    .child(
                        div()
                            .absolute()
                            .top(px(4.0))
                            .left(px(10.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .font_family("Consolas")
                            .text_size(px(10.0))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                    .child(sub_title),
                            )
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(pal.quant_text))
                                    .child(sub_readout),
                            ),
                    ),
            );
        }

        // Quiet T3-style dismissible toast pill when a live price triggers an alert rule
        if let Some(toast) = self.engine.fired_alert_toasts.last().cloned() {
            container = container.child(
                div()
                    .absolute()
                    .right(px(90.0))
                    .bottom(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_strong))
                    .text_size(px(11.0))
                    .child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(99.0))
                            .bg(to_gpui_rgba(pal.up)),
                    )
                    .child(
                        div()
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(format!("Alert · {}", toast.message)),
                    )
                    .child(
                        div()
                            .id("toast-dismiss")
                            .pl(px(4.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .cursor_pointer()
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                                this.dispatch_command(
                                    "market:syncLive",
                                    json!({ "clearToasts": true }),
                                    cx,
                                );
                            }))
                            .child("×"),
                    ),
            );
        }

        // Floating Capture-for-Quant top-center pill
        if self.engine.workspace.drawing_mode == Some(DrawingMode::Capture) {
            container = container.child(
                div()
                    .absolute()
                    .top(px(10.0))
                    .left(relative(0.5))
                    .ml(px(-190.0))
                    .child(self.render_capture_exit_pill(pal, cx)),
            );
        }

        // Floating Favorites Drawing Bar (toggled by Star icon in left rail)
        if self.engine.workspace.settings.favorites_bar {
            container = container.child(
                div()
                    .absolute()
                    .top(px(10.0))
                    .right(px(90.0))
                    .child(self.render_favorites_drawing_bar(pal, cx)),
            );
        }

        // Floating Bar Replay Playback Bar (toggled by Replay button in topbar)
        if self.engine.workspace.replay.active {
            container = container.child(
                div()
                    .absolute()
                    .bottom(px(32.0))
                    .left(relative(0.5))
                    .ml(px(-205.0))
                    .child(self.render_replay_floating_bar(pal, cx)),
            );
        }

        container
    }
}

impl Render for GalerWorkstationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fh = self
            .focus_handle
            .get_or_insert_with(|| {
                let handle = cx.focus_handle();
                window.focus(&handle, cx);
                handle
            })
            .clone();

        let pal = palette_for(self.engine.workspace.settings.color_scheme);
        let app_header = self.render_app_header(pal, cx);
        let chart_topbar = self.render_chart_topbar(pal, cx);
        let left_rail = self.render_left_drawing_rail(pal, cx);
        let chart_stage = self.render_chart_stage(pal, cx);
        let bottom_range = self.render_bottom_range_bar(pal, cx);
        let far_right_rail = self.render_far_right_rail(pal, cx);

        let quant_open = self.engine.workspace.quant_chat_open;
        let quant_on_right = self.engine.workspace.quant_on_right;
        let quant_col = if quant_open {
            Some(self.render_left_quant_chat(pal, cx))
        } else {
            None
        };
        let right_dock = if self.engine.workspace.right_dock_open {
            Some(self.render_right_dock(pal, cx))
        } else {
            None
        };
        let bottom_drawer = if self.engine.workspace.bottom_open {
            Some(self.render_bottom_drawer(pal, cx))
        } else {
            None
        };
        let overlays = self.render_overlays(pal, cx);

        // Center column (`#quant-panel`): Chart Topbar + (Left Drawing Rail | Chart Stage) + Optional Bottom Drawer + Bottom Range Bar
        let mut center_col = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(320.0))
            .min_h(px(0.0))
            .h_full()
            .overflow_hidden()
            .child(chart_topbar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .w_full()
                    .overflow_hidden()
                    .child(left_rail)
                    .child(chart_stage),
            );
        if let Some(drawer) = bottom_drawer {
            center_col = center_col.child(drawer);
        }
        center_col = center_col.child(bottom_range);

        // Main horizontal 5-zone split honoring `quant_on_right` (Left or Right of Chart!)
        let mut workspace_row = div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .w_full()
            .overflow_hidden();
        if !quant_on_right
            && let Some(qcol) = quant_col
        {
            workspace_row = workspace_row.child(qcol);
            workspace_row = workspace_row.child(center_col);
        } else {
            workspace_row = workspace_row.child(center_col);
            if let Some(qcol) = quant_col {
                workspace_row = workspace_row.child(qcol);
            }
        }
        if let Some(dock) = right_dock {
            workspace_row = workspace_row.child(dock);
        }
        workspace_row = workspace_row.child(far_right_rail);

        let fh_click = fh.clone();
        let mut root = div()
            .id("galer-root")
            .track_focus(&fh)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(to_gpui_rgba(pal.bg))
            .text_color(to_gpui_rgba(pal.fg))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |_this, _, window, cx| {
                    window.focus(&fh_click, cx);
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                this.handle_global_keydown(ev, cx);
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                if let Some(dp) = this.drag_pan.take()
                    && dp.last_at.elapsed() < Duration::from_millis(90)
                    && dp.velocity_bars_per_sec.abs() >= 3.0
                {
                    this.pan_inertia = Some(PanInertiaState {
                        cell_idx: dp.cell_idx,
                        velocity_bars_per_sec: dp.velocity_bars_per_sec.clamp(-240.0, 240.0),
                        accum_bars: 0.0,
                    });
                }
                this.drag_y_scale = None;
                if this.capture_dragging {
                    this.capture_dragging = false;
                    if let Some(rect) = this.capture_rect.take() {
                        let sym = this
                            .engine
                            .active_symbol()
                            .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
                        let tf = this.engine.active_timeframe().label();
                        let (paint_data, _) = this.collect_cell_paint_data(rect.cell_idx);
                        let p0 = paint_data.price_and_time_at(rect.x0, rect.y0);
                        let p1 = paint_data.price_and_time_at(rect.x1, rect.y1);
                        let summary = if let (Some((pr0, _)), Some((pr1, _))) = (p0, p1) {
                            let lo = pr0.min(pr1);
                            let hi = pr0.max(pr1);
                            format!("Captured {sym} {tf} region (${lo:.2}–${hi:.2})")
                        } else {
                            format!("Captured {sym} {tf} chart region")
                        };
                        this.quant_attachment = Some(summary.clone());
                        this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                        this.dispatch_command("quant:toggle", json!({ "open": true }), cx);
                        this.send_acp_prompt(
                            &format!(
                                "Analyze this captured chart region: {summary}. Highlight key liquidity & order flow levels."
                            ),
                            cx,
                        );
                    }
                }
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let mx = f32::from(ev.position.x);
                let my = f32::from(ev.position.y);

                // Vertical price-axis drag scaling
                if let Some((last_y, y_cell)) = this.drag_y_scale {
                    let dy = my - last_y;
                    if dy.abs() >= 3.0 {
                        this.drag_y_scale = Some((my, y_cell));
                        let cur_zoom = this
                            .engine
                            .workspace
                            .active_cell()
                            .map_or(1.0, |c| c.y_scale_zoom);
                        let next_zoom = (cur_zoom * (1.0 - f64::from(dy) * 0.008)).clamp(0.35, 3.5);
                        this.dispatch_command("chart:setYZoom", json!({ "zoom": next_zoom }), cx);
                    }
                }

                // Interactive 1:1 pixel-proportional left-drag chart panning + kinetic velocity capture
                if let Some(mut dp) = this.drag_pan {
                    let dx = mx - dp.last_x;
                    let now_mv = Instant::now();
                    let dt = now_mv
                        .saturating_duration_since(dp.last_at)
                        .as_secs_f64()
                        .clamp(0.004, 0.12);
                    let canvas_w = this
                        .cell_bounds
                        .borrow()
                        .get(&dp.cell_idx)
                        .map_or(900.0_f32, |b| f32::from(b.size.width).max(160.0));
                    let vis_bars = this
                        .engine
                        .workspace
                        .active_tab()
                        .and_then(|t| t.cells.get(dp.cell_idx))
                        .map_or(120_usize, |c| c.visible_bars)
                        .max(15) as f32;
                    let px_per_bar = ((canvas_w * 0.91) / vis_bars).clamp(2.5, 48.0);
                    let total_px = dp.residual_px + dx;
                    let bar_delta = (total_px / px_per_bar).trunc() as i32;
                    let rem_px = total_px - (bar_delta as f32) * px_per_bar;
                    let inst_vel = -f64::from(dx / px_per_bar) / dt;
                    dp.velocity_bars_per_sec = dp.velocity_bars_per_sec * 0.45 + inst_vel * 0.55;
                    dp.last_x = mx;
                    dp.residual_px = rem_px;
                    dp.last_at = now_mv;
                    this.drag_pan = Some(dp);
                    if bar_delta != 0 {
                        if let Some(tab) = this.engine.workspace.active_tab_mut() {
                            tab.active_cell = dp.cell_idx;
                        }
                        this.dispatch_command(
                            "chart:pan",
                            json!({ "delta": -bar_delta }),
                            cx,
                        );
                    }
                }

                // Exact hit-test against every chart cell's live GPUI canvas Bounds<Pixels>
                let mut hit: Option<(usize, f32, f32)> = None;
                for (&cell_idx, bounds) in this.cell_bounds.borrow().iter() {
                    let bx = f32::from(bounds.origin.x);
                    let by = f32::from(bounds.origin.y);
                    let bw = f32::from(bounds.size.width);
                    let bh = f32::from(bounds.size.height);
                    if bw > 1.0
                        && bh > 1.0
                        && mx >= bx
                        && mx <= bx + bw
                        && my >= by
                        && my <= by + bh
                    {
                        hit = Some((
                            cell_idx,
                            ((mx - bx) / bw).clamp(0.0, 1.0),
                            ((my - by) / bh).clamp(0.0, 1.0),
                        ));
                        break;
                    }
                }

                let mut need_notify = false;
                if this.hover_state != hit {
                    this.hover_state = hit;
                    need_notify = true;
                }

                if let Some((h_cell, rx, ry)) = hit {
                    if this.capture_dragging
                        && let Some(ref mut rect) = this.capture_rect
                        && rect.cell_idx == h_cell
                    {
                        rect.x1 = rx;
                        rect.y1 = ry;
                        need_notify = true;
                    }
                    if this
                        .pending_drawing
                        .as_ref()
                        .is_some_and(|p| p.cell_idx == h_cell)
                    {
                        let (pd, _) = this.collect_cell_paint_data(h_cell);
                        if let Some((price, time_ms)) = pd.price_and_time_at(rx, ry)
                            && let Some(ref mut pending) = this.pending_drawing
                        {
                            pending.cursor = ChartPoint { time_ms, price };
                            need_notify = true;
                        }
                    }
                    if this
                        .measure_overlay
                        .as_ref()
                        .is_some_and(|m| m.cell_idx == h_cell && !m.locked)
                    {
                        let (pd, _) = this.collect_cell_paint_data(h_cell);
                        if let Some((price, time_ms)) = pd.price_and_time_at(rx, ry)
                            && let Some(ref mut m) = this.measure_overlay
                        {
                            m.cursor = ChartPoint { time_ms, price };
                            need_notify = true;
                        }
                    }
                }

                if need_notify {
                    cx.notify();
                }
            }))
            .child(app_header)
            .child(workspace_row);

        for overlay in overlays {
            root = root.child(overlay);
        }

        let _ = ViewMode::Chart;
        root
    }
}

#[cfg(test)]
mod tests {
    use super::advance_exponential_smooth;

    #[test]
    fn exponential_smoothing_moves_immediately_and_snaps_exact_without_drift() {
        let target = 91_500.0;
        let mut cur = 91_400.0;
        let (first, anim) = advance_exponential_smooth(cur, target, 0.016, 0.045, 1e-5);
        assert!(anim);
        assert!(first > 91_425.0 && first < target, "frame 1 moved to {first}");

        cur = first;
        let mut settled = false;
        for _ in 0..40 {
            let (next, still) = advance_exponential_smooth(cur, target, 0.016, 0.045, 1e-5);
            cur = next;
            if !still {
                settled = true;
                break;
            }
        }
        assert!(settled, "expected convergence within 40 frames (640ms)");
        assert!((cur - target).abs() < 1e-12, "must snap exact to target");
    }
}
