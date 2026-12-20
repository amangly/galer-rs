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
pub(crate) mod motion;
mod panels;
pub mod popovers;
pub mod state;

use crate::chart::{
    CanvasPaintData, ChartPaintOptions, ChartTradeOverlayLine, IndicatorCloud, MagnetMode,
    MeasureBox, OscillatorLine, PriceScaleMode, SubpaneSpec, TradeOverlayKind,
    compute_measure_badge, extract_indicator_clouds, format_price, hit_test_anchor_with_options,
    hit_test_drawing_with_options, hit_test_trade_overlay_line_with_options,
    paint_gpui_chart_with_options, paint_stacked_subpanes, resolve_price_range, to_gpui_rgba,
    zoom_price_range_around_center,
};
use crate::icons::{IconKind, drawing_tool_icon, galer_logo, icon};
use crate::state::{
    AgentSetupTab, AlertConditionKind, CalendarImpactFilter, CanvasDrawing, CaptureRect,
    CompareOverlay, ConnectAgentTab, ContextMenuState, DrawingDragMode, IndicatorCategoryTab,
    InputStore, InputTarget, MeasureOverlay, OrderTicketState, PendingDrawing, PopoverKind,
    QuantPanelView, ScreenerAssetFilter, ScreenerSortField, SettingsTab, StrategyTesterTab,
    SymbolClassTab, TablesDockTab, WatchlistDockTab, WorkflowsScopeTab, ZoomBoxRect,
};
use galer_acp::{
    AcpAgent, AcpChatEntry, AgentOrchestrator, AgentProviderInfo, AsyncPromptPrep, AsyncSwarmJob,
    BgPromptJob, JsonRpcRequest, McpClientKind, McpClientStatus, McpInstallPreview,
    TurnCancelHandle, TurnStreamEvent, detect_mcp_clients, discover_provider_instances,
    discover_subscription_agents, fetch_live_acp_registry, install_mcp_config, preview_mcp_install,
};
use galer_data::{
    AvailableRelease, DEFAULT_RELEASE_REPO, LiveStreamHandle, LiveSymbolMatch, LiveTickerQuote,
    MarketSession, MarketTickerHub, UpdateStatus, check_github_release, default_updates_dir,
    download_and_verify_update, fetch_candles_around, fetch_crypto_derivatives,
    fetch_live_economic_calendar, fetch_live_fundamentals, fetch_live_instrument_snapshot,
    fetch_live_klines, fetch_live_macro_snapshot, fetch_live_market_news,
    fetch_live_multi_market_quotes, fetch_live_secondary_venue_books, fetch_older_candles,
    is_crypto_instrument, launch_update_installer, search_live_symbols_filtered,
    start_multi_venue_ws_stream,
};
use galer_drawings::{ChartPoint, DrawingKind, DrawingStyle, LineStyle, catalog as drawing_catalog};
use galer_engine::{FeedStatus, GalerEngine};
use galer_indicators::IndicatorParams;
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
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Cross-platform monospace font family (`SF Mono` on macOS, `Consolas` on Windows).
#[cfg(target_os = "macos")]
pub(crate) const MONO_FONT: &str = "SF Mono";
/// Cross-platform monospace font family (`SF Mono` on macOS, `Consolas` on Windows).
#[cfg(target_os = "windows")]
pub(crate) const MONO_FONT: &str = "Consolas";
/// Cross-platform monospace font family (`SF Mono` on macOS, `Consolas` on Windows).
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) const MONO_FONT: &str = "monospace";

/// Returns `true` when the platform primary shortcut modifier (`Cmd` on macOS, `Ctrl` on Windows/Linux)
/// is active (accepting either `platform` or `control` ergonomically across desktop environments).
pub(crate) const fn is_primary_modifier(m: &gpui::Modifiers) -> bool {
    m.platform || m.control
}

/// Returns `true` when the keystroke represents Redo (`Cmd+Shift+Z`, `Ctrl+Shift+Z`, `Cmd+Y`, or `Ctrl+Y`).
pub(crate) fn is_redo_shortcut(key: &str, m: &gpui::Modifiers) -> bool {
    is_primary_modifier(m)
        && !m.alt
        && ((key.eq_ignore_ascii_case("z") && m.shift) || key.eq_ignore_ascii_case("y"))
}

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
    params_hash: u64,
}

struct CachedOscLine {
    slug: String,
    name: String,
    color_hex: u32,
    values: Vec<Option<f64>>,
    histogram: bool,
    bounded_0_100: bool,
}

struct CachedCellIndicators {
    key: IndicatorCacheKey,
    overlay_lines: Vec<(u32, Vec<Option<f64>>)>,
    raw_overlay_plots: Vec<galer_indicators::IndicatorPlot>,
    osc_lines: Vec<CachedOscLine>,
}

#[derive(Debug, Clone, Copy)]
struct SmoothZoomState {
    cell_idx: usize,
    current_bars: f64,
    target_bars: f64,
    anchor_x_frac: f32,
    offset_residual: f64,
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

/// Minimum live bar count before automatic off-thread deep history pre-warm kicks in
/// so the Triple-Barrier Walk-Forward Engine (`[e8]`) has rich out-of-sample history.
pub(crate) const DEEP_HISTORY_PREWARM_MIN_BARS: usize = 750;
/// Target bar count for chained deep history pre-warm (`~1,000` bars without blocking UI).
pub(crate) const DEEP_HISTORY_PREWARM_TARGET_BARS: usize = 1_000;
/// Historical candles requested per pre-warm batch via `fetch_older_candles`.
pub(crate) const DEEP_HISTORY_PREWARM_BATCH_SIZE: usize = 400;
/// Maximum chained `fetch_older_candles` requests per active symbol live sync.
pub(crate) const DEEP_HISTORY_PREWARM_MAX_BATCHES: u8 = 2;

/// Fresh pre-decision CPU chart snapshot tagged with exact `(symbol, timeframe, last_bar_ms)`
/// so multimodal BYOS CLIs and `/swarm` specialists never inspect a stale prior-turn PNG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreDecisionSnapshot {
    pub path: String,
    pub symbol: String,
    pub timeframe: String,
    pub last_bar_ms: i64,
}

/// Builds a deterministic, filesystem-safe pre-decision snapshot PNG path tagged with
/// `(symbol, timeframe, last_bar_ms)` under the temp `galer-rs/pre-decision/` directory.
pub(crate) fn pre_decision_snapshot_path(
    symbol: &str,
    tf_label: &str,
    last_bar_ms: i64,
) -> PathBuf {
    let sanitize = |raw: &str| -> String {
        let cleaned: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if cleaned.is_empty() {
            "unknown".to_owned()
        } else {
            cleaned
        }
    };
    let sym_tag = sanitize(symbol);
    let tf_tag = sanitize(tf_label);
    std::env::temp_dir()
        .join("galer-rs")
        .join("pre-decision")
        .join(format!("snap-{sym_tag}-{tf_tag}-{last_bar_ms}.png"))
}

/// Returns `true` when automatic off-thread deep history pre-warm should fetch another batch
/// of older live candles for the active `(symbol, timeframe)`.
#[allow(clippy::too_many_arguments)]
pub(crate) const fn should_prewarm_deep_history(
    offline_mode: bool,
    replay_active: bool,
    is_live_series: bool,
    current_bars: usize,
    target_bars: usize,
    remaining_batches: u8,
    inflight: bool,
    exhausted: bool,
) -> bool {
    !offline_mode
        && !replay_active
        && is_live_series
        && remaining_batches > 0
        && current_bars >= 10
        && current_bars < target_bars
        && !inflight
        && !exhausted
}

/// Visual status tone for the topbar market feed badge (never displays green `"LIVE"`
/// when offline or synthetic sine-wave drift is active).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveBadgeTone {
    Live,
    Reconnecting,
    Simulated,
    Paused,
}

/// Validates that a cached [`RoutePlan`] still matches the active Order Panel ticket
/// (exact instrument, side, and finite positive quantity).
pub(crate) fn route_plan_matches_ticket(
    plan: &RoutePlan,
    active_symbol: &galer_types::InstrumentId,
    expected_side: galer_types::Side,
    qty: f64,
) -> bool {
    plan.instrument == *active_symbol
        && plan.side == expected_side
        && qty.is_finite()
        && qty > 0.0
        && (plan.requested_qty - qty).abs() <= 1e-6
}

/// Computes an honest, asset-aware topbar feed badge `(tone, label)` reflecting real WebSocket /
/// exchange connectivity, TradFi market session (`REG` / `PRE` / `AH` / `CLOSED`), and
/// [`FeedStatus`] vs reconnecting / simulated / offline / paused states.
pub(crate) fn compute_live_badge(
    live_streaming: bool,
    offline_mode: bool,
    feed_status: FeedStatus,
    ws_stats: Option<galer_data::LiveStreamStats>,
    live_feed_source: &str,
    is_crypto: bool,
    session: Option<MarketSession>,
) -> (LiveBadgeTone, String) {
    if !live_streaming {
        return (LiveBadgeTone::Paused, "PAUSED".to_owned());
    }
    if offline_mode || feed_status == FeedStatus::Offline {
        return (LiveBadgeTone::Simulated, "SIM · OFFLINE".to_owned());
    }
    if ws_stats.is_some_and(|s| s.connected) {
        if !is_crypto {
            let sess_lbl = match session {
                Some(MarketSession::PreMarket) => "LIVE · PRE",
                Some(MarketSession::Regular) => "LIVE · REG",
                Some(MarketSession::PostMarket) => "LIVE · AH",
                Some(MarketSession::Closed) => "LIVE · CLOSED",
                Some(MarketSession::Crypto24x7) | None => "LIVE · EXCH",
            };
            return (LiveBadgeTone::Live, sess_lbl.to_owned());
        }
        let label = match ws_stats {
            Some(st) if st.wire_latency_ms > 0 && st.msgs_per_sec > 0 => {
                format!("WS · {}ms · {}/s", st.wire_latency_ms, st.msgs_per_sec)
            }
            Some(st) if st.wire_latency_ms > 0 => {
                format!("WS · {}ms", st.wire_latency_ms)
            }
            _ => "WS · LIVE".to_owned(),
        };
        return (LiveBadgeTone::Live, label);
    }
    match feed_status {
        FeedStatus::Live => {
            let label = if !is_crypto {
                match session {
                    Some(MarketSession::PreMarket) => "LIVE · PRE".to_owned(),
                    Some(MarketSession::Regular) => "LIVE · REG".to_owned(),
                    Some(MarketSession::PostMarket) => "LIVE · AH".to_owned(),
                    Some(MarketSession::Closed) => "LIVE · CLOSED".to_owned(),
                    Some(MarketSession::Crypto24x7) | None => "LIVE · EXCH".to_owned(),
                }
            } else if live_feed_source.starts_with("WS") {
                "WS · LIVE".to_owned()
            } else {
                "LIVE · EXCH".to_owned()
            };
            (LiveBadgeTone::Live, label)
        }
        FeedStatus::Reconnecting => (LiveBadgeTone::Reconnecting, "RECONNECTING".to_owned()),
        FeedStatus::Simulated => (LiveBadgeTone::Simulated, "SIMULATED".to_owned()),
        FeedStatus::Offline => (LiveBadgeTone::Simulated, "SIM · OFFLINE".to_owned()),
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
    /// Expanded Reasoning/Thinking accordions keyed by `{thread_id}-{entry_idx}`.
    pub expanded_thinking: BTreeSet<String>,
    /// Explicitly expanded multi-tool work-group accordions keyed by `{thread_id}-{entry_idx}`.
    pub expanded_work_groups: BTreeSet<String>,
    /// Explicitly collapsed multi-tool work-group accordions keyed by `{thread_id}-{entry_idx}`.
    pub collapsed_work_groups: BTreeSet<String>,
    /// Live streamed assistant tokens while a BYOS/ACP turn is actively generating.
    pub streaming_turn_text: String,
    /// Live streamed reasoning/thinking summary while a turn is working.
    pub streaming_turn_thinking: String,
    /// Live streamed turn status text (replaces static rotating placeholders).
    pub streaming_status: Option<String>,
    /// Live streamed tool execution feed `(tool_name, ok_opt, summary)`.
    pub streaming_tools: Vec<(String, Option<bool>, String)>,
    /// Most recent streamed `(input_tokens, output_tokens)` telemetry.
    pub last_stream_usage: Option<(u64, u64)>,
    /// Live incremental `TurnStreamEvent` receiver drained every 16ms frame.
    active_stream_rx: Option<(String, u64, std::sync::mpsc::Receiver<TurnStreamEvent>)>,
    /// Highlighted row index in the Quant Composer `/` or `@` autocomplete popup.
    pub composer_autocomplete_idx: usize,
    /// Suppresses composer autocomplete until the user types again after pressing Esc.
    pub composer_autocomplete_dismissed: bool,
    /// Keyboard cursor index in the T3 Model Picker center list.
    pub model_picker_cursor: usize,
    /// User-pinned thread IDs sorted to top in Threads panel.
    pub pinned_threads: BTreeSet<String>,
    /// Archived thread IDs hidden from active list unless archived view is toggled.
    pub archived_threads: BTreeSet<String>,
    /// Whether the Threads panel is viewing archived threads.
    pub show_archived_threads: bool,
    /// Thread ID currently being inline-renamed.
    pub renaming_thread_id: Option<String>,
    /// Active sub-tab in the Strategy Backtester bottom drawer.
    pub strategy_tester_tab: StrategyTesterTab,
    /// Currently selected vector drawing ID on the chart canvas (shows anchor handles & style bar).
    pub selected_drawing_id: Option<String>,
    /// Currently hovered drawing anchor `(drawing_id, anchor_index)`.
    pub hovered_anchor: Option<(String, usize)>,
    /// Active drawing drag operation (Move whole drawing or Resize single anchor).
    pub drawing_drag: Option<DrawingDragMode>,
    /// Active drag of an on-chart SL/TP position bracket `(cell_idx, symbol_key, is_tp, live_price)`.
    pub trade_overlay_drag: Option<(usize, String, bool, f64)>,
    /// Active freehand brush drag `(cell_idx, points, color_hex)`.
    pub pending_brush: Option<(usize, Vec<ChartPoint>, u32)>,
    /// Active 3..5-point drawing accumulation `(cell_idx, kind, points, color_hex)`.
    pub pending_multi_points: Option<(usize, DrawingKind, Vec<ChartPoint>, u32)>,
    /// Per-cell Y-axis price scale mode (`Auto` / `Log` / `%` / `100`).
    pub cell_scale_modes: BTreeMap<usize, PriceScaleMode>,
    /// Active right-click context menu (chart canvas or workspace tab).
    pub context_menu: Option<ContextMenuState>,
    /// Active horizontal drag on bottom time axis `(last_mouse_x, cell_idx)`.
    pub drag_time_axis: Option<(f32, usize)>,
    /// Indicator slug currently open in the Parameter Editor popover.
    pub editing_indicator_slug: Option<String>,
    /// User-customized indicator parameters keyed by indicator slug.
    pub indicator_params_map: BTreeMap<String, IndicatorParams>,
    /// Active multi-watchlist tab index.
    pub active_watchlist_idx: usize,
    /// `(symbol, tf_secs)` pairs currently paginating older historical candles off-thread.
    historical_fetch_inflight: BTreeSet<(String, u32)>,
    /// `(symbol, tf_secs)` pairs where exchanges returned no older candles.
    historical_exhausted: BTreeSet<(String, u32)>,
    /// `(symbol, tf_secs)` pairs currently executing `fetch_live_instrument_snapshot` off-thread
    /// (prevents piling up duplicate blocking HTTP jobs on GPUI's background executor pool).
    live_sync_inflight: RefCell<BTreeSet<(String, u32)>>,
    /// Guard preventing overlapping batch Watchlist/Screener quote refreshes.
    multi_quotes_sync_inflight: Cell<bool>,
    /// Guard preventing overlapping secondary-venue L2 REST polls.
    secondary_venues_sync_inflight: Cell<bool>,
    /// Consecutive empty secondary-venue REST polls (drives adaptive backoff when venues are blocked).
    secondary_venues_fail_streak: Cell<u8>,
    /// T3-style GitHub Releases desktop auto-update status.
    pub update_status: UpdateStatus,
    /// Release version explicitly dismissed by the user in this session.
    pub update_dismissed_version: Option<String>,
    /// Last monotonic timestamp an automatic or manual GitHub update check started.
    pub last_update_check_at: Option<Instant>,
    /// Shared live `(downloaded_bytes, total_bytes)` atomics during installer download.
    update_download_progress: Option<Arc<(AtomicU64, AtomicU64)>>,
    /// Cached external MCP client detection statuses (`Claude Code`, `Codex`, `Cursor`).
    pub mcp_clients_cache: Vec<McpClientStatus>,
    /// Currently previewed MCP client install diff inside Agent Settings.
    pub mcp_preview_client: Option<McpClientKind>,
    pub mcp_preview_data: Option<McpInstallPreview>,
    /// Inline Sign-in method selector dropdown open inside Agent Settings Runtime section.
    pub signin_dropdown_open: bool,
    pub show_add_custom_model: bool,
    pub show_add_env_var: bool,
    pub provider_env_sensitive: bool,
    pub show_subagent_details: bool,
    pub shimmer_tick: u64,
    pub working_started_at: Option<std::time::Instant>,
    /// Real monotonic last-activity timestamps per agent thread ID for accurate idle ages.
    pub thread_last_activity: BTreeMap<String, Instant>,
    /// Active in-flight prompt turn ID per thread (for real Stop/Cancel discarding).
    active_turn_by_thread: BTreeMap<String, u64>,
    /// Active backend cancellation handles per thread (kills spawned BYOS CLI subprocess on Stop).
    active_cancel_handles: BTreeMap<String, TurnCancelHandle>,
    /// Monotonic sequence counter for prompt turns.
    next_turn_seq: u64,
    /// Cancelled turn IDs whose late background completions must be silently discarded.
    cancelled_turn_ids: BTreeSet<u64>,
    /// `(symbol, timeframe_seconds)` pairs that have received verified live exchange candles.
    live_synced_series: BTreeSet<(String, u32)>,
    pub providers: Vec<AgentProviderInfo>,
    pub selected_provider_id: String,
    pub chat_history: Vec<AcpChatEntry>,
    pub last_route_plan: Option<RoutePlan>,
    pub order_qty: f64,
    pub live_streaming: bool,
    /// When `true` (`--offline` or `GALER_OFFLINE=1`), keeps deterministic local series without calling exchanges.
    pub offline_mode: bool,
    /// Active real-time multi-venue WebSocket stream handle (Crypto 5-venue + Yahoo Live WS for TradFi/FX/Commodities/Indices/Bonds).
    pub ws_stream: Option<LiveStreamHandle>,
    /// Unified background all-market ticker hub (Binance `!miniTicker@arr` + Yahoo Live Protobuf WS).
    pub ticker_hub: Option<MarketTickerHub>,
    /// Live global symbol search results across Crypto, Stocks, ETFs, Forex, Indices, Commodities & Bonds.
    pub live_search_results: Vec<LiveSymbolMatch>,
    pub live_search_query: String,
    pub live_search_loading: bool,
    live_search_seq: u64,
    /// Active sub-tab in Watchlist right-dock panel (`Watchlist | News | Calendar`).
    pub watchlist_dock_tab: WatchlistDockTab,
    /// Active sub-tab in Tables & Screener right-dock panel (`Screener | News | Calendar`).
    pub tables_dock_tab: TablesDockTab,
    /// Active asset-class filter pill in Live Multi-Market Screener.
    pub screener_asset_filter: ScreenerAssetFilter,
    /// Active sort column in Live Multi-Market Screener.
    pub screener_sort_field: ScreenerSortField,
    /// Sort direction in Live Multi-Market Screener (`true` = descending).
    pub screener_sort_desc: bool,
    /// Impact filter in Live Economic Calendar (`All | High | Med | Low`).
    pub calendar_impact_filter: CalendarImpactFilter,
    /// Whether Live News tab filters to the active chart symbol vs all markets.
    pub news_filter_active_symbol: bool,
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
    pub quant_prompt_scroll: gpui::ScrollHandle,
    /// Last selected child tool ID per left-rail drawing parent group (`Lines`, `Shapes`, etc.).
    pub remembered_group_tools: BTreeMap<String, String>,
    /// Window-space Y anchor captured when opening a left-rail drawing group flyout.
    pub drawing_flyout_anchor_y: Option<f32>,
    chat_autoscroll_frames: u8,
    chat_pinned_bottom: bool,
    chat_last_max_scroll_y: f32,
    chat_scroll_fp: ChatScrollFingerprint,
    pub show_settings_modal: bool,
    pub show_palette_modal: bool,
    pub show_tray_popover: bool,
    pub show_symbol_modal: bool,
    pub show_indicators_modal: bool,
    /// Highlighted keyboard cursor index in the Symbol Search modal.
    pub symbol_search_cursor: usize,
    /// TradingView Magnifier Zoom-In mode (drag box on chart to zoom into bar range).
    pub zoom_in_mode: bool,
    /// Live drag rectangle for Magnifier Zoom-In mode.
    pub zoom_box_rect: Option<ZoomBoxRect>,
    /// TradingView Bar Replay "Pick Bar" mode (click any bar on chart to cut replay there).
    pub replay_pick_bar_mode: bool,
    /// Global Lock All Drawings rail toggle state.
    pub drawings_locked_all: bool,
    /// Global Hide All Drawings rail toggle state.
    pub drawings_hidden_all: bool,
    /// Pending price-axis hover `+` menu anchor `(cell_idx, price, y_frac)`.
    pub price_axis_action: Option<(usize, f64, f32)>,
    /// Selected TradingView chart display timezone offset in minutes from UTC (`0`, `-300`, `480`, `540`, etc.).
    pub timezone_offset_mins: i32,
    /// Short label for the active timezone pill (`"UTC"`, `"UTC-5 NY"`, `"UTC+8 SGP"`, etc.).
    pub timezone_label: String,
    /// Per-cell TradingView Auto-Scale flag (`true` = auto-fit price range, `false` = manual vertical scale).
    pub auto_scale_by_cell: BTreeMap<usize, bool>,
    /// Per-cell manual vertical price range override `(min_price, max_price)` when `auto_scale` is off.
    pub manual_y_range_by_cell: BTreeMap<usize, (f64, f64)>,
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

        let mut orchestrator = db_path
            .as_ref()
            .and_then(|p| GalerStorage::open(p).ok())
            .and_then(|s| s.load_orchestrator_json().ok().flatten())
            .and_then(|v| serde_json::from_value::<AgentOrchestrator>(v).ok())
            .map(|mut hydrated| {
                hydrated.refresh_local_providers();
                for t in &mut hydrated.threads {
                    if t.status == galer_acp::ThreadStatus::Working {
                        t.status = galer_acp::ThreadStatus::Idle;
                        t.active_subagent_status = None;
                    }
                }
                hydrated
            })
            .unwrap_or_else(|| AgentOrchestrator::new_clean(&mut engine));
        if let Some(ref p) = db_path
            && let Ok(storage) = GalerStorage::open(p)
        {
            if let Ok(Some(ledger_val)) = storage.load_decision_ledger_json()
                && let Ok(raw) = serde_json::to_string(&ledger_val)
            {
                let _ = orchestrator.import_decision_memory_json(&raw);
            }
            if let Ok(Some(cal_val)) = storage.load_calibration_model_json() {
                if let Ok(raw) = serde_json::to_string(&cal_val) {
                    let _ = orchestrator.import_calibration_model_json(&raw);
                }
                engine.calibration_model_json = Some(cal_val);
            }
            if let Ok(Some(shadow_val)) = storage.load_shadow_ledger_json()
                && let Ok(parsed) =
                    serde_json::from_value::<galer_router::shadow::ShadowLedger>(shadow_val)
            {
                engine.shadow_ledger = parsed;
            }
        }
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

        let init_now = Instant::now();
        let thread_last_activity: BTreeMap<String, Instant> = orchestrator
            .threads
            .iter()
            .map(|t| (t.id.clone(), init_now))
            .collect();
        let mut remembered_group_tools = BTreeMap::from([
            ("Lines".to_owned(), "trendline".to_owned()),
            ("Fibonacci".to_owned(), "fib-retracement".to_owned()),
            ("Patterns".to_owned(), "xabcd".to_owned()),
            ("Measurements".to_owned(), "long-position".to_owned()),
            ("Shapes".to_owned(), "rect".to_owned()),
            ("Text".to_owned(), "text".to_owned()),
            ("Icons".to_owned(), "flag".to_owned()),
        ]);
        if let Some(ref armed) = engine.workspace.armed_tool
            && let Some(grp) = Self::drawing_group_for_tool(armed)
        {
            remembered_group_tools.insert(grp, armed.clone());
        }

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
            expanded_thinking: BTreeSet::new(),
            expanded_work_groups: BTreeSet::new(),
            collapsed_work_groups: BTreeSet::new(),
            streaming_turn_text: String::new(),
            streaming_turn_thinking: String::new(),
            streaming_status: None,
            streaming_tools: Vec::new(),
            last_stream_usage: None,
            active_stream_rx: None,
            composer_autocomplete_idx: 0,
            composer_autocomplete_dismissed: false,
            model_picker_cursor: 0,
            pinned_threads: BTreeSet::new(),
            archived_threads: BTreeSet::new(),
            show_archived_threads: false,
            renaming_thread_id: None,
            strategy_tester_tab: StrategyTesterTab::Overview,
            selected_drawing_id: None,
            hovered_anchor: None,
            drawing_drag: None,
            trade_overlay_drag: None,
            pending_brush: None,
            pending_multi_points: None,
            cell_scale_modes: BTreeMap::new(),
            context_menu: None,
            drag_time_axis: None,
            editing_indicator_slug: None,
            indicator_params_map: BTreeMap::new(),
            active_watchlist_idx: 0,
            historical_fetch_inflight: BTreeSet::new(),
            historical_exhausted: BTreeSet::new(),
            live_sync_inflight: RefCell::new(BTreeSet::new()),
            multi_quotes_sync_inflight: Cell::new(false),
            secondary_venues_sync_inflight: Cell::new(false),
            secondary_venues_fail_streak: Cell::new(0),
            update_status: UpdateStatus::Idle,
            update_dismissed_version: None,
            last_update_check_at: None,
            update_download_progress: None,
            mcp_clients_cache: Vec::new(),
            mcp_preview_client: None,
            mcp_preview_data: None,
            signin_dropdown_open: false,
            show_add_custom_model: false,
            show_add_env_var: false,
            provider_env_sensitive: true,
            show_subagent_details: false,
            shimmer_tick: 0,
            working_started_at: None,
            thread_last_activity,
            active_turn_by_thread: BTreeMap::new(),
            active_cancel_handles: BTreeMap::new(),
            next_turn_seq: 0,
            cancelled_turn_ids: BTreeSet::new(),
            live_synced_series: BTreeSet::new(),
            providers,
            selected_provider_id: active_chat_pid,
            chat_history,
            last_route_plan: None,
            order_qty: 0.5,
            live_streaming: true,
            offline_mode: std::env::var("GALER_OFFLINE").is_ok(),
            ws_stream: None,
            ticker_hub: None,
            live_search_results: Vec::new(),
            live_search_query: String::new(),
            live_search_loading: false,
            live_search_seq: 0,
            watchlist_dock_tab: WatchlistDockTab::Quotes,
            tables_dock_tab: TablesDockTab::Screener,
            screener_asset_filter: ScreenerAssetFilter::All,
            screener_sort_field: ScreenerSortField::ChangePct,
            screener_sort_desc: true,
            calendar_impact_filter: CalendarImpactFilter::All,
            news_filter_active_symbol: false,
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
            quant_prompt_scroll: gpui::ScrollHandle::new(),
            remembered_group_tools,
            drawing_flyout_anchor_y: None,
            chat_autoscroll_frames: 4,
            chat_pinned_bottom: true,
            chat_last_max_scroll_y: 0.0,
            chat_scroll_fp: ChatScrollFingerprint::default(),
            show_settings_modal: false,
            show_palette_modal: false,
            show_tray_popover: false,
            show_symbol_modal: false,
            show_indicators_modal: false,
            symbol_search_cursor: 0,
            zoom_in_mode: false,
            zoom_box_rect: None,
            replay_pick_bar_mode: false,
            drawings_locked_all: false,
            drawings_hidden_all: false,
            price_axis_action: None,
            timezone_offset_mins: 0,
            timezone_label: "UTC".to_owned(),
            auto_scale_by_cell: BTreeMap::new(),
            manual_y_range_by_cell: BTreeMap::new(),
            status_banner: "GALER Pure-Rust GPUI + ACP Ready".to_owned(),
        }
    }

    /// Invalidates any cached Order Panel smart-route plan so stale side/qty/symbol plans can never execute.
    pub(crate) fn clear_cached_route_plan(&mut self) {
        self.last_route_plan = None;
    }

    /// Returns `true` when any large modal dialog is open.
    pub fn is_modal_open(&self) -> bool {
        self.active_popover.as_ref().is_some_and(PopoverKind::is_modal)
            || self.show_settings_modal
            || self.show_palette_modal
            || self.show_symbol_modal
            || self.show_indicators_modal
    }

    /// Returns `true` when ANY modal, floating popover, or right-click context menu is open and
    /// must isolate mouse-wheel scroll, pan, drag, and crosshair events from the chart behind it.
    pub fn is_any_overlay_blocking_chart(&self) -> bool {
        self.active_popover.is_some()
            || self.context_menu.is_some()
            || self.show_settings_modal
            || self.show_palette_modal
            || self.show_tray_popover
            || self.show_symbol_modal
            || self.show_indicators_modal
    }

    /// Resets the target chart cell's time/price viewport cleanly back to TradingView Auto-Scale.
    pub(crate) fn reset_chart_view(&mut self, cell_idx: usize, cx: &mut Context<Self>) {
        self.drag_time_axis = None;
        self.drag_y_scale = None;
        self.smooth_zoom = None;
        self.pan_inertia = None;
        self.cell_scale_modes.insert(cell_idx, PriceScaleMode::Linear);
        self.auto_scale_by_cell.insert(cell_idx, true);
        self.manual_y_range_by_cell.remove(&cell_idx);
        if let Some(tab) = self.engine.workspace.active_tab_mut()
            && let Some(c) = tab.cells.get_mut(cell_idx)
        {
            c.right_offset = 0;
            c.visible_bars = 120;
            c.y_scale_zoom = 1.0;
        }
        self.dispatch_command(
            "chart:updateSettings",
            json!({ "key": "autoScale", "value": true }),
            cx,
        );
        self.status_banner = "Reset chart time & price view (Auto-Scale)".to_owned();
        cx.notify();
    }

    /// Updates active TradingView display timezone offset and label, persisting to workspace storage.
    pub(crate) fn set_timezone_offset(
        &mut self,
        offset_mins: i32,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        self.timezone_offset_mins = offset_mins;
        self.timezone_label = label.to_owned();
        self.dispatch_command(
            "chart:updateSettings",
            json!({ "key": "timezoneOffsetMins", "value": offset_mins }),
            cx,
        );
        self.status_banner = format!("Chart timezone: {label}");
        cx.notify();
    }

    /// Resolves `self.measure_overlay` (when active on `cell_idx`) into a canvas [`MeasureBox`].
    fn build_measure_box_for_cell(&self, cell_idx: usize, bars: &[Bar]) -> Option<MeasureBox> {
        let m = self
            .measure_overlay
            .as_ref()
            .filter(|m| m.cell_idx == cell_idx)?;
        if bars.is_empty() {
            return None;
        }
        let nearest_idx = |target_ms: i64| -> usize {
            bars.iter()
                .enumerate()
                .min_by_key(|(_, b)| b.time_ms.abs_diff(target_ms))
                .map_or(0, |(i, _)| i)
        };
        Some(MeasureBox {
            start_bar_idx: nearest_idx(m.anchor.time_ms),
            end_bar_idx: nearest_idx(m.cursor.time_ms),
            start_price: m.anchor.price,
            end_price: m.cursor.price,
        })
    }

    /// Builds the unified [`ChartPaintOptions`] used identically by canvas rendering,
    /// axis ticks, crosshair coordinate conversion, and drawing/trade hit-testing.
    fn build_cell_paint_options(
        &self,
        cell_idx: usize,
        cell_data: &CanvasPaintData,
        drawing_styles: BTreeMap<String, DrawingStyle>,
        trade_overlays: Vec<ChartTradeOverlayLine>,
        indicator_clouds: Vec<IndicatorCloud>,
        synced_crosshair_time_ms: Option<i64>,
    ) -> ChartPaintOptions {
        let cs = &self.engine.workspace.chart_settings;
        let app = &cs.appearance;
        let scale_mode = self.cell_scale_mode(cell_idx);
        let (pending_brush_points, pending_brush_color) = self
            .pending_brush
            .as_ref()
            .filter(|(c, _, _)| *c == cell_idx)
            .map_or_else(|| (Vec::new(), 0x0038_C0FD), |(_, pts, col)| (pts.clone(), *col));
        let (pending_multi_kind, pending_multi_points, pending_multi_color) = self
            .pending_multi_points
            .as_ref()
            .filter(|(c, _, _, _)| *c == cell_idx)
            .map_or_else(
                || (None, Vec::new(), 0x0038_C0FD),
                |(_, k, pts, col)| (Some(*k), pts.clone(), *col),
            );
        let cell_sym = self
            .engine
            .workspace
            .active_tab()
            .and_then(|t| t.cells.get(cell_idx))
            .map(|c| c.symbol.as_str())
            .or_else(|| {
                self.engine
                    .workspace
                    .active_cell()
                    .map(|c| c.symbol.as_str())
            });
        let bid_ask = cell_sym
            .and_then(|sym_s| self.engine.quotes.get(sym_s))
            .and_then(|q| {
                (q.bid.is_finite() && q.ask.is_finite() && q.bid > 0.0 && q.ask > 0.0)
                    .then_some((q.bid, q.ask))
            });
        let manual_price_range = self.manual_y_range_by_cell.get(&cell_idx).copied();
        let synced_ts = if self.hover_state.is_some_and(|(hc, _, _)| hc == cell_idx) {
            None
        } else {
            synced_crosshair_time_ms
        };
        let measure_box = self.build_measure_box_for_cell(cell_idx, &cell_data.bars);
        ChartPaintOptions {
            scale_mode,
            selected_drawing_id: self.selected_drawing_id.clone(),
            hovered_anchor: self.hovered_anchor.clone(),
            pending_brush_points,
            pending_brush_color,
            pending_multi_kind,
            pending_multi_points,
            pending_multi_color,
            drawing_styles,
            trade_overlays,
            manual_price_range,
            y_zoom_factor: cell_data.y_scale_zoom,
            y_pan_offset: 0.0,
            magnet_mode: Some(MagnetMode::from_snap_mode(self.engine.workspace.snap)),
            synced_crosshair_time_ms: synced_ts,
            show_session_breaks: app.show_session_breaks,
            show_high_low_markers: app.show_high_low_markers,
            show_bid_ask_lines: cs.show_bid_ask || app.show_bid_ask_lines,
            show_vpvr: app.show_vpvr,
            bid_ask,
            timezone_offset_mins: app.timezone_offset_mins,
            measure_box,
            indicator_clouds,
            ..ChartPaintOptions::default()
        }
    }

    /// Resolves the hovered cell's crosshair timestamp for TradingView multi-pane crosshair sync.
    fn compute_synced_crosshair_time_ms(&mut self) -> Option<i64> {
        let sync_on = self.engine.workspace.chart_settings.appearance.sync_crosshair
            || self.engine.workspace.layout_sync.crosshair;
        if !sync_on {
            return None;
        }
        let (h_cell, rx, ry) = self.hover_state?;
        let (pd, _, ds, clouds) = self.collect_cell_paint_data(h_cell);
        let opts = self.build_cell_paint_options(h_cell, &pd, ds, Vec::new(), clouds, None);
        pd.price_and_time_at_with_options(rx, ry, &opts)
            .map(|(_, ts)| ts)
    }

    /// Fetches historical candles centered around `target_ms` off-thread for `chart:goTo`
    /// when the requested date lies outside the currently cached series window.
    fn trigger_go_to_historical_fetch(&mut self, target_ms: i64, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let Some(sym) = self.engine.active_symbol() else {
            return;
        };
        let tf = self.engine.active_timeframe();
        self.status_banner = format!("Loading historical {} {} bars…", sym.symbol_part(), tf.label());
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let sym_bg = sym.clone();
            let res = cx
                .background_executor()
                .spawn(async move { fetch_candles_around(&sym_bg, tf, target_ms, 240) })
                .await;
            let _ = weak.update(cx, |this, cx| match res {
                Ok(bars) if !bars.is_empty() => {
                    if let Ok(added) = this.engine.merge_historical_bars(&sym, tf, bars) {
                        this.indicator_cache.borrow_mut().clear();
                        let _ = this.engine.center_viewport_on_timestamp(target_ms);
                        this.status_banner = format!(
                            "Jumped to date (+{added} historical {} {} bars)",
                            sym.symbol_part(),
                            tf.label()
                        );
                        cx.notify();
                    }
                }
                Ok(_) => {
                    this.status_banner = "No additional historical bars returned for date".to_owned();
                    cx.notify();
                }
                Err(err) => {
                    this.status_banner = format!("Historical jump fetch failed: {err}");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Moves the Symbol Search keyboard highlight cursor and syncs the right-hand preview card.
    pub(crate) fn move_symbol_search_cursor(&mut self, delta: isize) {
        let ids = crate::popovers::filtered_symbol_search_ids(self);
        if ids.is_empty() {
            self.symbol_search_cursor = 0;
            return;
        }
        let len = ids.len() as isize;
        let cur = (self.symbol_search_cursor as isize).clamp(0, len.saturating_sub(1));
        let next = (cur + delta).rem_euclid(len) as usize;
        self.symbol_search_cursor = next;
        if let Some(sym) = ids.get(next) {
            self.selected_symbol_preview = sym.clone();
        }
    }

    /// Confirms the highlighted Symbol Search instrument and switches the active chart cleanly.
    pub(crate) fn confirm_symbol_search_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let ids = crate::popovers::filtered_symbol_search_ids(self);
        let picked = ids
            .get(self.symbol_search_cursor)
            .cloned()
            .or_else(|| ids.first().cloned());
        let Some(sym) = picked else {
            return false;
        };
        self.selected_symbol_preview = sym.clone();
        self.active_popover = None;
        self.show_symbol_modal = false;
        self.focused_input = None;
        self.inputs.clear(InputTarget::SymbolSearch);
        self.symbol_search_cursor = 0;
        self.dispatch_command("chart:setSymbol", json!({ "symbol": sym }), cx);
        true
    }

    /// Returns the cached Order Panel [`RoutePlan`] ONLY if its instrument, side, and quantity
    /// exactly match the current ticket state.
    pub(crate) fn cached_route_plan_matches(&self, side_buy: bool, qty: f64) -> Option<&RoutePlan> {
        let plan = self.last_route_plan.as_ref()?;
        let active_sym = self.engine.active_symbol()?;
        let expected_side = if side_buy {
            galer_types::Side::Buy
        } else {
            galer_types::Side::Sell
        };
        route_plan_matches_ticket(plan, &active_sym, expected_side, qty).then_some(plan)
    }

    /// Returns the left-rail parent group name (`Lines`, `Fibonacci`, ...) for a drawing tool ID.
    pub(crate) fn drawing_group_for_tool(tool_id: &str) -> Option<String> {
        drawing_catalog()
            .into_iter()
            .find(|spec| spec.id == tool_id)
            .map(|spec| spec.group)
    }

    /// Returns the remembered active child tool ID for a left-rail drawing parent group.
    pub(crate) fn remembered_tool_for_group(&self, group: &str) -> String {
        if let Some(tid) = self.remembered_group_tools.get(group) {
            return tid.clone();
        }
        match group {
            "Fibonacci" => "fib-retracement",
            "Patterns" => "xabcd",
            "Measurements" => "long-position",
            "Shapes" => "rect",
            "Text" => "text",
            "Icons" => "flag",
            _ => "trendline",
        }
        .to_owned()
    }

    /// Deterministic default window-space Y coordinate (px) for each left-rail parent group row.
    ///
    /// App header (`38px`) + Chart topbar (`39px`) + Rail top padding (`7px`) + Pointer (`30px`)
    /// + Gap (`4px`) = `118px` for row 0 (`Lines`), advancing `32px` per row (`28px` + `4px` gap).
    pub(crate) fn drawing_group_default_y(group: &str) -> f32 {
        let idx: usize = match group {
            "Lines" => 0,
            "Fibonacci" => 1,
            "Patterns" => 2,
            "Measurements" => 3,
            "Shapes" => 4,
            "Text" => 5,
            "Icons" => 6,
            _ => 0,
        };
        118.0 + (idx as f32) * 32.0
    }

    /// Records a real monotonic activity timestamp for `thread_id`.
    pub(crate) fn record_thread_activity(&mut self, thread_id: &str) {
        self.thread_last_activity
            .insert(thread_id.to_owned(), Instant::now());
    }

    /// Ensures every current thread has a real monotonic activity timestamp and prunes removed IDs.
    pub(crate) fn sync_thread_activity_timestamps(&mut self) {
        let now = Instant::now();
        let ids: BTreeSet<String> = self
            .orchestrator
            .threads
            .iter()
            .map(|t| t.id.clone())
            .collect();
        for id in &ids {
            self.thread_last_activity.entry(id.clone()).or_insert(now);
        }
        self.thread_last_activity.retain(|k, _| ids.contains(k));
    }

    fn allocate_turn_id(&mut self, thread_id: &str) -> u64 {
        self.next_turn_seq = self.next_turn_seq.saturating_add(1);
        let turn_id = self.next_turn_seq;
        if let Some(prev) = self
            .active_turn_by_thread
            .insert(thread_id.to_owned(), turn_id)
        {
            self.cancelled_turn_ids.insert(prev);
        }
        turn_id
    }

    fn is_turn_cancelled(&self, thread_id: &str, turn_id: u64) -> bool {
        self.cancelled_turn_ids.contains(&turn_id)
            || self.active_turn_by_thread.get(thread_id) != Some(&turn_id)
    }

    /// Cancels the active thread's in-flight turn (signalling [`TurnCancelHandle`] +
    /// [`AgentOrchestrator::cancel_active_thread_turns`] to terminate any spawned CLI process)
    /// and marks the turn cancelled so any late completion is silently discarded and never
    /// appends text or executes `galer-tools`.
    pub(crate) fn cancel_active_turn_if_working(&mut self) -> bool {
        let active_tid = self.orchestrator.active_thread_id.clone();
        let was_working = self
            .orchestrator
            .active_thread()
            .is_some_and(|t| t.status == galer_acp::ThreadStatus::Working);
        let orch_cancelled = self.orchestrator.cancel_active_thread_turns();
        let handle_cancelled = self.active_cancel_handles.remove(&active_tid);
        if let Some(ref handle) = handle_cancelled {
            handle.cancel();
        }
        let had_turn = self.active_turn_by_thread.remove(&active_tid);
        if let Some(turn_id) = had_turn {
            self.cancelled_turn_ids.insert(turn_id);
        }
        if was_working
            || had_turn.is_some()
            || handle_cancelled.is_some()
            || !orch_cancelled.is_empty()
        {
            if let Some(t) = self.orchestrator.active_thread_mut() {
                t.status = galer_acp::ThreadStatus::Idle;
            }
            let any_still_working = self
                .orchestrator
                .threads
                .iter()
                .any(|t| t.status == galer_acp::ThreadStatus::Working);
            if !any_still_working {
                self.working_started_at = None;
            }
            self.record_thread_activity(&active_tid);
            return true;
        }
        false
    }

    /// Cancels the active thread's in-flight turn, persists orchestrator state, and updates UI.
    pub(crate) fn cancel_active_turn(&mut self, cx: &mut Context<Self>) {
        if self.cancel_active_turn_if_working() {
            self.clear_streaming_turn_state();
            self.persist_orchestrator();
            self.status_banner = "Stopped in-flight turn".to_owned();
            cx.notify();
        }
    }

    pub(crate) fn clear_streaming_turn_state(&mut self) {
        self.streaming_turn_text.clear();
        self.streaming_turn_thinking.clear();
        self.streaming_status = None;
        self.streaming_tools.clear();
        self.active_stream_rx = None;
    }

    /// Fetches the live official ACP Agent Registry off-thread and merges into `orchestrator.registry`.
    pub(crate) fn refresh_acp_registry_async(&mut self, cx: &mut Context<Self>) {
        if self.offline_mode {
            self.status_banner = "Offline mode — using bundled ACP registry".to_owned();
            cx.notify();
            return;
        }
        let existing = self.orchestrator.registry.clone();
        self.status_banner = "Refreshing ACP Agent Registry…".to_owned();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (entries, live, note) = cx
                .background_executor()
                .spawn(async move { fetch_live_acp_registry(&existing) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !entries.is_empty() {
                    this.orchestrator.apply_live_acp_registry(entries);
                    this.persist_orchestrator();
                }
                this.status_banner = if live {
                    format!("ACP Registry synced live ({note})")
                } else {
                    note
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Clears all messages, queued prompts, and pending approvals on the active Quant thread.
    pub(crate) fn clear_active_chat_thread(&mut self, cx: &mut Context<Self>) {
        let _ = self.cancel_active_turn_if_working();
        self.clear_streaming_turn_state();
        if let Some(t) = self.orchestrator.active_thread_mut() {
            t.entries.clear();
            t.pending_approval = None;
            t.queued_prompts.clear();
            t.status = galer_acp::ThreadStatus::Idle;
        }
        self.chat_history.clear();
        self.expanded_thinking.clear();
        self.expanded_work_groups.clear();
        self.collapsed_work_groups.clear();
        self.persist_orchestrator();
        self.status_banner = "Cleared active chat history".to_owned();
        cx.notify();
    }

    /// Dispatches a prompt immediately when idle, or appends to `queued_prompts` when the active
    /// thread is already working (auto-drained as soon as the current turn completes).
    pub(crate) fn enqueue_or_send_acp_prompt(&mut self, text: &str, cx: &mut Context<Self>) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let is_working = self
            .orchestrator
            .active_thread()
            .is_some_and(|t| t.status == galer_acp::ThreadStatus::Working);
        if is_working {
            if let Some(t) = self.orchestrator.active_thread_mut() {
                t.queued_prompts.push(trimmed.to_owned());
                let count = t.queued_prompts.len();
                self.status_banner = format!("Queued prompt (#{count}) — runs after current turn");
            }
            self.persist_orchestrator();
            cx.notify();
            return;
        }
        self.send_acp_prompt(trimmed, cx);
    }

    /// Regenerates the assistant reply at `assistant_idx` by locating its preceding user prompt,
    /// truncating the thread back to before that user turn, and re-sending cleanly.
    pub(crate) fn regenerate_chat_turn(&mut self, assistant_idx: usize, cx: &mut Context<Self>) {
        let _ = self.cancel_active_turn_if_working();
        self.clear_streaming_turn_state();
        let prompt_to_resend = {
            let Some(t) = self.orchestrator.active_thread_mut() else {
                return;
            };
            let clamped = assistant_idx.min(t.entries.len().saturating_sub(1));
            let user_idx = t
                .entries
                .iter()
                .take(clamped.saturating_add(1))
                .rposition(|e| e.role.eq_ignore_ascii_case("user"));
            let Some(u_idx) = user_idx else {
                return;
            };
            let text = t
                .entries
                .get(u_idx)
                .map(|e| e.text.clone())
                .unwrap_or_default();
            if text.trim().is_empty() {
                return;
            }
            t.entries.truncate(u_idx);
            t.pending_approval = None;
            t.status = galer_acp::ThreadStatus::Idle;
            text
        };
        self.persist_orchestrator();
        self.send_acp_prompt(&prompt_to_resend, cx);
    }

    /// Forks the active Quant thread up through `up_to_idx` into a new independent branch thread.
    pub(crate) fn fork_chat_thread_at(&mut self, up_to_idx: usize, cx: &mut Context<Self>) {
        let Some(src) = self.orchestrator.active_thread().cloned() else {
            return;
        };
        let keep_len = up_to_idx.saturating_add(1).min(src.entries.len());
        let mut forked = src.clone();
        self.next_turn_seq = self.next_turn_seq.saturating_add(1);
        let new_id = format!(
            "fork-{}-{}",
            self.orchestrator.threads.len().saturating_add(1),
            self.next_turn_seq
        );
        forked.id = new_id.clone();
        forked.title = format!("{} (fork)", src.title);
        forked.parent_thread_id = Some(src.id.clone());
        forked.entries.truncate(keep_len);
        forked.pending_approval = None;
        forked.queued_prompts.clear();
        forked.status = galer_acp::ThreadStatus::Idle;
        self.orchestrator.threads.push(forked);
        self.orchestrator.active_thread_id = new_id.clone();
        self.record_thread_activity(&new_id);
        self.persist_orchestrator();
        self.chat_pinned_bottom = true;
        self.chat_autoscroll_frames = 4;
        self.status_banner = "Forked conversation into new thread".to_owned();
        cx.notify();
    }

    /// Deletes a Quant thread by ID (or clears it when it is the sole remaining thread).
    pub(crate) fn delete_quant_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if self.orchestrator.active_thread_id == thread_id {
            let _ = self.cancel_active_turn_if_working();
            self.clear_streaming_turn_state();
        }
        if self.orchestrator.threads.len() <= 1 {
            if let Some(t) = self.orchestrator.threads.first_mut() {
                t.entries.clear();
                t.pending_approval = None;
                t.queued_prompts.clear();
                t.status = galer_acp::ThreadStatus::Idle;
            }
            self.persist_orchestrator();
            self.status_banner = "Cleared last remaining thread".to_owned();
            cx.notify();
            return;
        }
        self.orchestrator.threads.retain(|t| t.id != thread_id);
        self.pinned_threads.remove(thread_id);
        self.archived_threads.remove(thread_id);
        self.thread_last_activity.remove(thread_id);
        if self.renaming_thread_id.as_deref() == Some(thread_id) {
            self.renaming_thread_id = None;
        }
        if self.orchestrator.active_thread_id == thread_id
            && let Some(first) = self.orchestrator.threads.first()
        {
            self.orchestrator.active_thread_id = first.id.clone();
        }
        self.persist_orchestrator();
        self.status_banner = "Deleted thread".to_owned();
        cx.notify();
    }

    /// Computes the ordered `(provider_id, provider_label, model_id, model_name)` list currently
    /// visible in the T3 Model Picker center column for ArrowUp/ArrowDown/Enter keyboard navigation.
    pub(crate) fn model_picker_visible_candidates(&self) -> Vec<(String, String, String, String)> {
        let search_query = self
            .inputs
            .get(InputTarget::ModelPickerSearch)
            .trim()
            .to_lowercase();
        let active_prov = self
            .orchestrator
            .active_thread()
            .map_or_else(|| self.selected_provider_id.clone(), |t| t.provider_id.clone());
        let enabled_ids: Vec<&str> = self
            .orchestrator
            .providers
            .iter()
            .filter(|p| p.enabled)
            .map(|p| p.id.as_str())
            .collect();
        let effective_tab = if self.model_picker_tab == "favorites" {
            "favorites".to_owned()
        } else if enabled_ids.iter().any(|id| *id == self.model_picker_tab) {
            self.model_picker_tab.clone()
        } else if enabled_ids.iter().any(|id| *id == active_prov) {
            active_prov
        } else {
            enabled_ids
                .first()
                .map(|id| (*id).to_owned())
                .unwrap_or_else(|| "favorites".to_owned())
        };

        let mut out = Vec::new();
        if !search_query.is_empty() {
            for prov in &self.orchestrator.providers {
                if !prov.enabled {
                    continue;
                }
                for m in &prov.models {
                    if !m.enabled {
                        continue;
                    }
                    let hits = m.name.to_lowercase().contains(&search_query)
                        || m.id.to_lowercase().contains(&search_query)
                        || prov.label.to_lowercase().contains(&search_query)
                        || m.sub_provider
                            .as_deref()
                            .is_some_and(|s| s.to_lowercase().contains(&search_query));
                    if hits {
                        out.push((
                            prov.id.clone(),
                            prov.label.clone(),
                            m.id.clone(),
                            m.name.clone(),
                        ));
                    }
                }
            }
        } else if effective_tab == "favorites" {
            for prov in &self.orchestrator.providers {
                if !prov.enabled {
                    continue;
                }
                for m in &prov.models {
                    if m.enabled && m.favorite {
                        out.push((
                            prov.id.clone(),
                            prov.label.clone(),
                            m.id.clone(),
                            m.name.clone(),
                        ));
                    }
                }
            }
        } else if let Some(prov) = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == effective_tab)
        {
            for m in prov
                .models
                .iter()
                .filter(|m| m.enabled && (!m.is_legacy || m.favorite))
            {
                out.push((
                    prov.id.clone(),
                    prov.label.clone(),
                    m.id.clone(),
                    m.name.clone(),
                ));
            }
            if self.model_picker_show_legacy {
                for m in prov
                    .models
                    .iter()
                    .filter(|m| m.enabled && m.is_legacy && !m.favorite)
                {
                    out.push((
                        prov.id.clone(),
                        prov.label.clone(),
                        m.id.clone(),
                        m.name.clone(),
                    ));
                }
            }
        }
        out
    }

    pub(crate) fn move_model_picker_cursor(&mut self, delta: isize) {
        let len = self.model_picker_visible_candidates().len();
        if len == 0 {
            self.model_picker_cursor = 0;
            return;
        }
        let cur = self.model_picker_cursor.min(len.saturating_sub(1));
        self.model_picker_cursor = if delta < 0 {
            if cur == 0 {
                len.saturating_sub(1)
            } else {
                cur.saturating_sub(1)
            }
        } else {
            cur.saturating_add(1) % len
        };
    }

    pub(crate) fn activate_model_picker_cursor(&mut self) -> bool {
        let candidates = self.model_picker_visible_candidates();
        if candidates.is_empty() {
            return false;
        }
        let idx = self.model_picker_cursor.min(candidates.len().saturating_sub(1));
        let Some((pid, plabel, mid, mname)) = candidates.get(idx) else {
            return false;
        };
        self.orchestrator.select_provider_model(pid, mid);
        self.selected_provider_id = pid.clone();
        self.model_picker_perms_open = false;
        self.active_popover = None;
        self.focused_input = None;
        self.persist_orchestrator();
        self.status_banner = format!("Switched model to {mname} ({plabel})");
        true
    }

    /// Returns the active [`PriceScaleMode`] for `cell_idx`.
    pub(crate) fn cell_scale_mode(&self, cell_idx: usize) -> PriceScaleMode {
        self.cell_scale_modes
            .get(&cell_idx)
            .copied()
            .unwrap_or(PriceScaleMode::Linear)
    }

    /// Returns the active [`PriceScaleMode`] for the currently focused chart cell.
    pub(crate) fn active_cell_scale_mode(&self) -> PriceScaleMode {
        let idx = self
            .engine
            .workspace
            .active_tab()
            .map_or(0, |t| t.active_cell);
        self.cell_scale_mode(idx)
    }

    /// Sets the [`PriceScaleMode`] for the active cell (and synced cells if time/scale sync is enabled).
    pub(crate) fn set_active_cell_scale_mode(&mut self, mode: PriceScaleMode, cx: &mut Context<Self>) {
        let active_idx = self
            .engine
            .workspace
            .active_tab()
            .map_or(0, |t| t.active_cell);
        if self.engine.workspace.layout_sync.time {
            let count = self
                .engine
                .workspace
                .active_tab()
                .map_or(1, |t| t.cells.len());
            for i in 0..count {
                self.cell_scale_modes.insert(i, mode);
            }
        } else {
            self.cell_scale_modes.insert(active_idx, mode);
        }
        self.status_banner = format!("Price scale set to {}", mode.label());
        cx.notify();
    }

    /// Creates a new named watchlist tab via `watchlists:create` and switches to it.
    pub(crate) fn create_watchlist_named(&mut self, name: &str, cx: &mut Context<Self>) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        self.dispatch_command("watchlists:create", json!({ "name": trimmed }), cx);
        self.active_watchlist_idx = self.engine.workspace.watchlists.len().saturating_sub(1);
    }

    /// Renames the currently selected watchlist tab via `watchlists:rename`.
    pub(crate) fn rename_active_watchlist(&mut self, name: &str, cx: &mut Context<Self>) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let active_id = self
            .engine
            .workspace
            .active_watchlist()
            .map(|w| w.id.clone());
        let payload = match active_id {
            Some(id) => json!({ "id": id, "name": trimmed }),
            None => json!({ "name": trimmed }),
        };
        self.dispatch_command("watchlists:rename", payload, cx);
    }

    /// Deletes the currently selected watchlist via `watchlists:delete` (keeping at least one).
    pub(crate) fn delete_active_watchlist(&mut self, cx: &mut Context<Self>) {
        if self.engine.workspace.watchlists.len() <= 1 {
            self.status_banner = "Cannot delete the last remaining watchlist".to_owned();
            cx.notify();
            return;
        }
        let active_id = self
            .engine
            .workspace
            .active_watchlist()
            .map(|w| w.id.clone());
        let payload = match active_id {
            Some(id) => json!({ "id": id }),
            None => json!({}),
        };
        self.dispatch_command("watchlists:delete", payload, cx);
        self.active_watchlist_idx = self
            .active_watchlist_idx
            .min(self.engine.workspace.watchlists.len().saturating_sub(1));
    }

    /// Returns the effective [`IndicatorParams`] for `slug` (custom override or canonical default).
    pub(crate) fn indicator_params_for(&self, slug: &str) -> IndicatorParams {
        self.indicator_params_map
            .get(slug)
            .cloned()
            .unwrap_or_else(|| IndicatorParams::for_slug(slug))
    }

    fn indicator_params_hash(&self, slugs: &[String]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for slug in slugs {
            if let Some(p) = self.indicator_params_map.get(slug) {
                for b in slug.as_bytes() {
                    h ^= u64::from(*b);
                    h = h.wrapping_mul(0x1000_0000_01b3);
                }
                let fields = [
                    p.period as u64,
                    p.fast_period as u64,
                    p.slow_period as u64,
                    p.signal_period as u64,
                    p.std_dev.to_bits(),
                    p.color_hex.unwrap_or(0) as u64,
                    p.line_width.to_bits() as u64,
                    p.source as u64,
                ];
                for f in fields {
                    h ^= f;
                    h = h.wrapping_mul(0x1000_0000_01b3);
                }
            }
        }
        h
    }

    /// Opens the interactive Indicator Parameter & Style Editor popover for `slug`.
    pub(crate) fn open_indicator_params_editor(&mut self, slug: &str, cx: &mut Context<Self>) {
        let params = self.indicator_params_for(slug);
        self.editing_indicator_slug = Some(slug.to_owned());
        self.inputs
            .set(InputTarget::IndicatorPeriod, params.period.to_string());
        self.inputs.set(
            InputTarget::IndicatorFastPeriod,
            params.fast_period.to_string(),
        );
        self.inputs.set(
            InputTarget::IndicatorSlowPeriod,
            params.slow_period.to_string(),
        );
        self.inputs.set(
            InputTarget::IndicatorSignalPeriod,
            params.signal_period.to_string(),
        );
        self.inputs.set(
            InputTarget::IndicatorStdDev,
            format!("{:.2}", params.std_dev),
        );
        self.open_popover(
            PopoverKind::IndicatorParamsPopover(slug.to_owned()),
            Some(InputTarget::IndicatorPeriod),
            cx,
        );
    }

    /// Parses edited indicator parameter inputs and live-updates the chart overlay/subpane.
    pub(crate) fn apply_indicator_params_from_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(slug) = self.editing_indicator_slug.clone() else {
            return;
        };
        let mut params = self.indicator_params_for(&slug);
        if let Ok(v) = self
            .inputs
            .get(InputTarget::IndicatorPeriod)
            .trim()
            .parse::<usize>()
        {
            params.period = v.clamp(1, 500);
        }
        if let Ok(v) = self
            .inputs
            .get(InputTarget::IndicatorFastPeriod)
            .trim()
            .parse::<usize>()
        {
            params.fast_period = v.clamp(1, 500);
        }
        if let Ok(v) = self
            .inputs
            .get(InputTarget::IndicatorSlowPeriod)
            .trim()
            .parse::<usize>()
        {
            params.slow_period = v.clamp(1, 500);
        }
        if let Ok(v) = self
            .inputs
            .get(InputTarget::IndicatorSignalPeriod)
            .trim()
            .parse::<usize>()
        {
            params.signal_period = v.clamp(1, 500);
        }
        if let Ok(v) = self
            .inputs
            .get(InputTarget::IndicatorStdDev)
            .trim()
            .parse::<f64>()
            && v.is_finite()
        {
            params.std_dev = v.clamp(0.01, 20.0);
        }
        self.indicator_params_map.insert(slug.clone(), params);
        self.indicator_cache.borrow_mut().clear();
        self.status_banner = format!("Updated parameters for {slug}");
        cx.notify();
    }

    /// Checks GitHub Releases off-thread for a newer GALER desktop release.
    pub(crate) fn check_for_updates_async(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update_status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. }
        ) {
            return;
        }
        if self.offline_mode {
            if manual {
                self.update_status = UpdateStatus::Error(
                    "Offline mode enabled — unset GALER_OFFLINE to check for updates".to_owned(),
                );
                self.status_banner = "Update check skipped (offline mode)".to_owned();
                cx.notify();
            }
            return;
        }
        self.last_update_check_at = Some(Instant::now());
        self.update_status = UpdateStatus::Checking;
        if manual {
            self.update_dismissed_version = None;
            self.status_banner = "Checking GitHub Releases for GALER updates…".to_owned();
        }
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let status = cx
                .background_executor()
                .spawn(async move {
                    check_github_release(DEFAULT_RELEASE_REPO, env!("CARGO_PKG_VERSION"))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let UpdateStatus::Available(ref rel) = status
                    && this.update_dismissed_version.as_deref() != Some(rel.latest_version.as_str())
                    && manual
                {
                    this.status_banner = format!(
                        "GALER v{} available (current v{})",
                        rel.latest_version, rel.current_version
                    );
                } else if manual {
                    match &status {
                        UpdateStatus::UpToDate {
                            current_version, ..
                        } => {
                            this.status_banner =
                                format!("GALER v{current_version} is up to date");
                        }
                        UpdateStatus::Error(err) => {
                            this.status_banner = format!("Update check error: {err}");
                        }
                        _ => {}
                    }
                }
                this.update_status = status;
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads and SHA-256 verifies the Windows installer for `release` off-thread.
    pub(crate) fn download_available_update_async(
        &mut self,
        release: AvailableRelease,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.update_status, UpdateStatus::Downloading { .. }) {
            return;
        }
        let latest_version = release.latest_version.clone();
        let sha_present = release.installer_sha256.is_some();
        let progress = Arc::new((AtomicU64::new(0), AtomicU64::new(0)));
        let progress_bg = Arc::clone(&progress);
        self.update_download_progress = Some(progress);
        self.update_status = UpdateStatus::Downloading {
            latest_version: latest_version.clone(),
            downloaded_bytes: 0,
            total_bytes: None,
        };
        self.status_banner = format!("Downloading GALER v{latest_version}…");
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let dest = default_updates_dir();
                    download_and_verify_update(&release, &dest, move |dl, total| {
                        progress_bg.0.store(dl, Ordering::Relaxed);
                        progress_bg.1.store(total.unwrap_or(0), Ordering::Relaxed);
                    })
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.update_download_progress = None;
                match res {
                    Ok(path) => {
                        this.update_status = UpdateStatus::ReadyToInstall {
                            latest_version: latest_version.clone(),
                            installer_path: path,
                            sha256_verified: sha_present,
                        };
                        this.status_banner = format!(
                            "GALER v{latest_version} ready — click Restart & Install"
                        );
                    }
                    Err(err) => {
                        this.update_status = UpdateStatus::Error(err.clone());
                        this.status_banner = format!("Update download failed: {err}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Launches the verified platform update installer detached and exits GALER cleanly.
    pub(crate) fn install_ready_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let installer_path = match &self.update_status {
            UpdateStatus::ReadyToInstall { installer_path, .. } => installer_path.clone(),
            _ => return,
        };
        if let Some(ref db_path) = self.db_path
            && let Ok(storage) = GalerStorage::open(db_path)
        {
            let _ = self.engine.persist_to_storage(&storage);
            if let Ok(val) = serde_json::to_value(&self.orchestrator) {
                let _ = storage.save_orchestrator_json(&val);
            }
            if let Ok(raw_ledger) = self.orchestrator.export_decision_memory_json()
                && let Ok(ledger_val) = serde_json::from_str::<Value>(&raw_ledger)
            {
                let _ = storage.save_decision_ledger_json(&ledger_val);
            }
            if let Ok(raw_cal) = self.orchestrator.export_calibration_model_json()
                && let Ok(cal_val) = serde_json::from_str::<Value>(&raw_cal)
            {
                let _ = storage.save_calibration_model_json(&cal_val);
            }
        }
        match launch_update_installer(&installer_path) {
            Ok(()) => {
                window.remove_window();
                cx.quit();
            }
            Err(err) => {
                self.update_status = UpdateStatus::Error(err.clone());
                self.status_banner = format!("Installer launch failed: {err}");
                cx.notify();
            }
        }
    }

    /// Checks whether `cell_idx` has panned close to the oldest loaded candle and fetches
    /// 240 older candles off-thread via [`fetch_older_candles`] for seamless infinite scrollback.
    fn maybe_trigger_historical_pagination(&mut self, cell_idx: usize, cx: &mut Context<Self>) {
        if self.offline_mode || self.engine.workspace.replay.active {
            return;
        }
        let Some(cell) = self
            .engine
            .workspace
            .active_tab()
            .and_then(|t| t.cells.get(cell_idx))
            .cloned()
        else {
            return;
        };
        let key = (cell.symbol.as_str().to_owned(), cell.timeframe.seconds);
        if self.historical_fetch_inflight.contains(&key)
            || self.historical_exhausted.contains(&key)
        {
            return;
        }
        let Some(series) = self.engine.series_cache.get(&key) else {
            return;
        };
        let total = series.len();
        if total < 20 {
            return;
        }
        let vis = cell.visible_bars.clamp(15, total.max(15));
        let back_shift = (-cell.right_offset).max(0) as usize;
        let end_idx = total.saturating_sub(back_shift).max(vis.min(total));
        let start_idx = end_idx.saturating_sub(vis);
        if start_idx > 14 {
            return;
        }
        let Some(oldest) = series.iter().next() else {
            return;
        };
        let before_ms = oldest.time_ms;
        let sym = cell.symbol.clone();
        let tf = cell.timeframe;
        self.historical_fetch_inflight.insert(key.clone());
        cx.spawn(async move |weak, cx| {
            let sym_bg = sym.clone();
            let older_res = cx
                .background_executor()
                .spawn(async move { fetch_older_candles(&sym_bg, tf, before_ms, 240) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.historical_fetch_inflight.remove(&key);
                match older_res {
                    Ok(older) if !older.is_empty() => {
                        match this.engine.prepend_historical_bars(&sym, tf, older) {
                            Ok(added) if added > 0 => {
                                this.indicator_cache.borrow_mut().clear();
                                this.status_banner = format!(
                                    "Loaded +{added} historical {} {} bars",
                                    sym.symbol_part(),
                                    tf.label()
                                );
                                cx.notify();
                            }
                            _ => {
                                this.historical_exhausted.insert(key);
                            }
                        }
                    }
                    _ => {
                        this.historical_exhausted.insert(key);
                    }
                }
            });
        })
        .detach();
    }

    /// Automatically chains 1–2 off-thread [`fetch_older_candles`] batches into
    /// [`GalerEngine::prepend_historical_bars`] whenever the active live series has fewer than
    /// 750 bars so the Triple-Barrier Walk-Forward Engine (`[e8]`) gets `~1,000` live bars
    /// with 0.0ms UI-thread blocking.
    fn maybe_prewarm_deep_history(
        &mut self,
        sym: galer_types::InstrumentId,
        tf: Timeframe,
        target_bars: usize,
        remaining_batches: u8,
        cx: &mut Context<Self>,
    ) {
        let key = (sym.as_str().to_owned(), tf.seconds);
        let is_live = self.engine.has_live_series(&sym, tf);
        let current_bars = self
            .engine
            .series_cache
            .get(&key)
            .map_or(0, galer_series::BarSeries::len);
        if !should_prewarm_deep_history(
            self.offline_mode,
            self.engine.workspace.replay.active,
            is_live,
            current_bars,
            target_bars,
            remaining_batches,
            self.historical_fetch_inflight.contains(&key),
            self.historical_exhausted.contains(&key),
        ) {
            return;
        }
        let Some(before_ms) = self
            .engine
            .series_cache
            .get(&key)
            .and_then(|s| s.iter().next())
            .map(|b| b.time_ms)
        else {
            return;
        };
        if before_ms <= 0 {
            return;
        }
        self.historical_fetch_inflight.insert(key.clone());
        let next_remaining = remaining_batches.saturating_sub(1);
        cx.spawn(async move |weak, cx| {
            let sym_bg = sym.clone();
            let older_res = cx
                .background_executor()
                .spawn(async move {
                    fetch_older_candles(
                        &sym_bg,
                        tf,
                        before_ms,
                        DEEP_HISTORY_PREWARM_BATCH_SIZE,
                    )
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.historical_fetch_inflight.remove(&key);
                match older_res {
                    Ok(older) if !older.is_empty() => {
                        match this.engine.prepend_historical_bars(&sym, tf, older) {
                            Ok(added) if added > 0 => {
                                this.indicator_cache.borrow_mut().clear();
                                let new_len = this
                                    .engine
                                    .series_cache
                                    .get(&key)
                                    .map_or(0, galer_series::BarSeries::len);
                                let still_active = this.engine.active_symbol().as_ref()
                                    == Some(&sym)
                                    && this.engine.active_timeframe() == tf;
                                if still_active
                                    && next_remaining > 0
                                    && new_len < DEEP_HISTORY_PREWARM_TARGET_BARS
                                {
                                    this.maybe_prewarm_deep_history(
                                        sym.clone(),
                                        tf,
                                        DEEP_HISTORY_PREWARM_TARGET_BARS,
                                        next_remaining,
                                        cx,
                                    );
                                }
                                cx.notify();
                            }
                            _ => {
                                this.historical_exhausted.insert(key);
                            }
                        }
                    }
                    _ => {
                        this.historical_exhausted.insert(key);
                    }
                }
            });
        })
        .detach();
    }

    /// Builds on-chart horizontal position / working order / SL / TP overlay lines for `sym`.
    fn build_cell_trade_overlays(
        &self,
        sym: &galer_types::InstrumentId,
        last_price: f64,
    ) -> Vec<ChartTradeOverlayLine> {
        let mut lines = Vec::new();
        let key = sym.as_str();
        if let Some(pos) = self.engine.router.positions.get(key)
            && pos.net_qty.abs() > 1e-9
        {
            let side_buy = pos.net_qty > 0.0;
            let qty = pos.net_qty.abs();
            let upnl = if last_price.is_finite() && last_price > 0.0 {
                (last_price - pos.avg_entry_price) * pos.net_qty
            } else {
                0.0
            };
            let dir = if side_buy { "LONG" } else { "SHORT" };
            lines.push(ChartTradeOverlayLine {
                id: format!("pos-{key}"),
                kind: TradeOverlayKind::PositionEntry,
                price: pos.avg_entry_price,
                qty,
                side_buy,
                label: format!("{dir} {qty:.4}"),
                pnl_text: Some(format!("{upnl:+.2}")),
            });
            if let Some(sl) = pos.stop_loss
                && sl.is_finite()
                && sl > 0.0
            {
                let sl_pnl = (sl - pos.avg_entry_price) * pos.net_qty;
                lines.push(ChartTradeOverlayLine {
                    id: format!("sl-{key}"),
                    kind: TradeOverlayKind::StopLoss,
                    price: sl,
                    qty,
                    side_buy,
                    label: format!("SL {}", format_price(sl)),
                    pnl_text: Some(format!("{sl_pnl:+.2}")),
                });
            }
            if let Some(tp) = pos.take_profit
                && tp.is_finite()
                && tp > 0.0
            {
                let tp_pnl = (tp - pos.avg_entry_price) * pos.net_qty;
                lines.push(ChartTradeOverlayLine {
                    id: format!("tp-{key}"),
                    kind: TradeOverlayKind::TakeProfit,
                    price: tp,
                    qty,
                    side_buy,
                    label: format!("TP {}", format_price(tp)),
                    pnl_text: Some(format!("{tp_pnl:+.2}")),
                });
            }
        }
        for ord in &self.engine.router.pending_orders {
            if ord.instrument != *sym {
                continue;
            }
            let side_buy = ord.side == galer_types::Side::Buy;
            let eff_type = ord.effective_order_type();
            let kind = match eff_type {
                galer_router::OrderType::Limit => TradeOverlayKind::LimitOrder,
                _ => TradeOverlayKind::StopOrder,
            };
            let price = ord.limit_price.unwrap_or(ord.trigger_price);
            lines.push(ChartTradeOverlayLine {
                id: ord.order_id.clone(),
                kind,
                price,
                qty: ord.quantity,
                side_buy,
                label: format!(
                    "{} {} {:.4}",
                    eff_type.as_str().to_uppercase(),
                    if side_buy { "BUY" } else { "SELL" },
                    ord.quantity
                ),
                pnl_text: None,
            });
        }
        lines
    }

    /// Floating drawing style toolbar anchored at top-center of chart stage when a drawing is selected.
    fn render_floating_drawing_toolbar(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let sel_id = self.selected_drawing_id.as_ref()?;
        let drw = self.engine.drawings.get(sel_id)?.clone();
        let swatches: [u32; 7] = [
            0x0038_C0FD,
            0x0022_AB94,
            0x00F2_3645,
            0x00FF_C060,
            0x00A7_8BFA,
            0x00EC_4899,
            0x00E5_E7EB,
        ];
        let mut bar = div()
            .id("floating-drawing-toolbar")
            .flex()
            .items_center()
            .gap(px(5.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_1()
            .border_color(to_gpui_rgba(pal.border_strong))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child(drw.kind.label()),
            );

        // Color swatches
        let mut sw_row = div().flex().items_center().gap(px(3.0));
        for (idx, hex) in swatches.into_iter().enumerate() {
            let did = drw.id.clone();
            let active = drw.color_hex == hex;
            let sw_col = Rgba8::from_hex(hex);
            let sw_hover = motion::accent_hover(sw_col);
            let sw_active = motion::accent_active(sw_col);
            sw_row = sw_row.child(
                div()
                    .id(SharedString::from(format!("drw-sw-{idx}")))
                    .w(px(14.0))
                    .h(px(14.0))
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(sw_col))
                    .border_1()
                    .border_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.border
                    }))
                    .hover(move |s| {
                        s.bg(to_gpui_rgba(sw_hover))
                            .border_color(to_gpui_rgba(pal.fg_bright))
                    })
                    .active(move |s| s.bg(to_gpui_rgba(sw_active)))
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let _ = this.engine.set_drawing_color(&did, hex);
                            this.flush_storage_async(cx);
                            cx.notify();
                        }),
                    ),
            );
        }
        bar = bar.child(sw_row);

        // Line widths (1px, 2px, 3px)
        let cur_style = drw.style;
        for (w_idx, lw) in [1.0_f32, 2.0, 3.0].into_iter().enumerate() {
            let did = drw.id.clone();
            let active = (cur_style.line_width - lw).abs() < 0.45;
            let lw_bg = if active { pal.fg_bright } else { pal.bg };
            bar = bar.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("drw-lw-{w_idx}")))
                    .px(px(4.5))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(lw_bg))
                    .text_size(px(9.5))
                    .font_family(MONO_FONT)
                    .text_color(to_gpui_rgba(if active { pal.bg } else { pal.fg_muted }))
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let mut next = cur_style;
                            next.line_width = lw;
                            let _ = this.engine.set_drawing_style(&did, next);
                            this.flush_storage_async(cx);
                            cx.notify();
                        }),
                    )
                    .child(format!("{}px", lw as u32)),
                lw_bg,
                pal,
            ));
        }

        // Line styles (Solid / Dashed / Dotted)
        for (s_idx, ls) in LineStyle::ALL.into_iter().enumerate() {
            let did = drw.id.clone();
            let active = cur_style.line_style == ls;
            let ls_bg = if active { pal.fg_bright } else { pal.bg };
            let glyph = match ls {
                LineStyle::Solid => "—",
                LineStyle::Dashed => "--",
                LineStyle::Dotted => "··",
            };
            bar = bar.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("drw-ls-{s_idx}")))
                    .px(px(4.5))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(ls_bg))
                    .text_size(px(9.5))
                    .font_family(MONO_FONT)
                    .text_color(to_gpui_rgba(if active { pal.bg } else { pal.fg_muted }))
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let mut next = cur_style;
                            next.line_style = ls;
                            let _ = this.engine.set_drawing_style(&did, next);
                            this.flush_storage_async(cx);
                            cx.notify();
                        }),
                    )
                    .child(glyph),
                ls_bg,
                pal,
            ));
        }

        // Inline Label input
        bar = bar.child(div().w(px(96.0)).child(crate::input::render_compact_input(
            self,
            "in-drw-label",
            InputTarget::DrawingLabelEdit,
            "Label…",
            pal,
            cx,
        )));

        // Lock / Unlock
        let did_lock = drw.id.clone();
        let locked = drw.locked;
        let lock_bg = if locked { pal.selected_bg } else { pal.bg };
        bar = bar.child(motion::interactive_pill(
            div()
                .id("drw-tb-lock")
                .px(px(6.0))
                .py(px(2.5))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(lock_bg))
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(if locked {
                    pal.flare_warm
                } else {
                    pal.fg_muted
                }))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let _ = this.engine.set_drawing_locked(&did_lock, !locked);
                        this.flush_storage_async(cx);
                        cx.notify();
                    }),
                )
                .child(if locked { "Locked" } else { "Lock" }),
            lock_bg,
            pal,
        ));

        // Clone / Duplicate drawing (undoable via `drawings:duplicate`)
        let did_clone = drw.id.clone();
        bar = bar.child(motion::interactive_pill(
            div()
                .id("drw-tb-clone")
                .px(px(6.0))
                .py(px(2.5))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(pal.bg))
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_command(
                            "drawings:duplicate",
                            json!({ "id": did_clone }),
                            cx,
                        );
                    }),
                )
                .child("Clone"),
            pal.bg,
            pal,
        ));

        // Delete drawing
        let did_del = drw.id.clone();
        bar = bar.child(motion::interactive_pill(
            div()
                .id("drw-tb-del")
                .px(px(6.0))
                .py(px(2.5))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(pal.bg))
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(pal.down))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.selected_drawing_id = None;
                        this.dispatch_command(
                            "chart:removeDrawing",
                            json!({ "id": did_del }),
                            cx,
                        );
                    }),
                )
                .child("Delete"),
            pal.bg,
            pal,
        ));

        // Close toolbar
        bar = bar.child(motion::interactive_pill(
            div()
                .id("drw-tb-close")
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.selected_drawing_id = None;
                        this.hovered_anchor = None;
                        cx.notify();
                    }),
                )
                .child("×"),
            Rgba8::rgba(0, 0, 0, 0),
            pal,
        ));

        let anim_key = motion::fnv_hash_str(&drw.id);
        let is_dark = pal.scheme == ColorScheme::Dark;
        Some(
            motion::animate_enter_y_elevated(
                ("drw-tb-enter", anim_key),
                -6.0,
                motion::DUR_ENTER,
                motion::surface_shadow_lg(is_dark),
                bar,
            )
            .into_any_element(),
        )
    }

    /// Renders floating right-click context menu for Chart Canvas or Workspace Tab.
    fn render_context_menu_overlay(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let menu = self.context_menu.clone()?;
        let is_dark = pal.scheme == ColorScheme::Dark;
        let ctx_key = match &menu {
            ContextMenuState::ChartCanvas {
                x, y, cell_idx, ..
            } => motion::fnv_hash_str(&format!(
                "canvas:{cell_idx}:{}:{}",
                x.round() as i32,
                y.round() as i32
            )),
            ContextMenuState::WorkspaceTab { x, y, tab_id } => motion::fnv_hash_str(&format!(
                "tab:{tab_id}:{}:{}",
                x.round() as i32,
                y.round() as i32
            )),
        };
        type ContextMenuAction =
            Box<dyn Fn(&mut GalerWorkstationView, &mut Context<GalerWorkstationView>)>;
        let row_item = |id: &'static str,
                        label: String,
                        accent: Option<Rgba8>,
                        on_click: ContextMenuAction,
                        cx: &mut Context<Self>| {
            motion::interactive_row(
                div()
                    .id(id)
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .text_size(px(11.5))
                    .text_color(to_gpui_rgba(accent.unwrap_or(pal.fg_bright)))
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.context_menu = None;
                            on_click(this, cx);
                        }),
                    )
                    .child(label),
                pal.surface_elev,
                pal,
            )
        };

        let panel = match menu {
            ContextMenuState::ChartCanvas {
                x,
                y,
                cell_idx,
                price,
                ..
            } => {
                let px_str = format_price(price);
                let px_copy = px_str.clone();
                let cur_scale = self.cell_scale_mode(cell_idx);
                let next_scale = match cur_scale {
                    PriceScaleMode::Linear => PriceScaleMode::Logarithmic,
                    PriceScaleMode::Logarithmic => PriceScaleMode::Percent,
                    PriceScaleMode::Percent => PriceScaleMode::IndexedTo100,
                    PriceScaleMode::IndexedTo100 => PriceScaleMode::Linear,
                };
                div()
                    .id("ctx-chart-menu")
                    .absolute()
                    .left(px(x.clamp(12.0, 960.0)))
                    .top(px(y.clamp(44.0, 560.0)))
                    .w(px(214.0))
                    .p(px(5.0))
                    .rounded(px(8.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_strong))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .occlude()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(row_item(
                        "ctx-add-alert",
                        format!("Add Alert @ {px_str}"),
                        Some(pal.flare_warm),
                        Box::new(move |this, cx| {
                            this.dispatch_command(
                                "alerts:create",
                                json!({
                                    "condition": "crossing",
                                    "price": price,
                                    "message": format!("Price crossed {}", format_price(price))
                                }),
                                cx,
                            );
                        }),
                        cx,
                    ))
                    .child(row_item(
                        "ctx-limit-buy",
                        format!("Limit Buy @ {px_str}"),
                        Some(pal.up),
                        Box::new(move |this, cx| {
                            this.order_ticket.side_buy = true;
                            this.order_ticket.kind = galer_types::OrderKind::Limit;
                            this.order_ticket.stop_limit_mode = false;
                            this.order_ticket.trailing_stop_mode = false;
                            this.inputs
                                .set(InputTarget::OrderLimitPrice, format!("{price:.2}"));
                            this.clear_cached_route_plan();
                            this.dispatch_command("trading:open", json!({ "tab": "order" }), cx);
                        }),
                        cx,
                    ))
                    .child(row_item(
                        "ctx-limit-sell",
                        format!("Limit Sell @ {px_str}"),
                        Some(pal.down),
                        Box::new(move |this, cx| {
                            this.order_ticket.side_buy = false;
                            this.order_ticket.kind = galer_types::OrderKind::Limit;
                            this.order_ticket.stop_limit_mode = false;
                            this.order_ticket.trailing_stop_mode = false;
                            this.inputs
                                .set(InputTarget::OrderLimitPrice, format!("{price:.2}"));
                            this.clear_cached_route_plan();
                            this.dispatch_command("trading:open", json!({ "tab": "order" }), cx);
                        }),
                        cx,
                    ))
                    .child(
                        div()
                            .h(px(1.0))
                            .my(px(2.0))
                            .bg(to_gpui_rgba(pal.border_faint)),
                    )
                    .child(row_item(
                        "ctx-copy-price",
                        format!("Copy Price ({px_str})"),
                        None,
                        Box::new(move |this, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(px_copy.clone()));
                            this.status_banner = format!("Copied price {px_copy}");
                            cx.notify();
                        }),
                        cx,
                    ))
                    .child(row_item(
                        "ctx-cycle-scale",
                        format!("Scale: {} → {}", cur_scale.short_label(), next_scale.short_label()),
                        None,
                        Box::new(move |this, cx| {
                            this.set_active_cell_scale_mode(next_scale, cx);
                        }),
                        cx,
                    ))
                    .child(row_item(
                        "ctx-reset-view",
                        "Reset Chart View".to_owned(),
                        None,
                        Box::new(move |this, cx| {
                            this.cell_scale_modes
                                .insert(cell_idx, PriceScaleMode::Linear);
                            this.dispatch_command("chart:setYZoom", json!({ "zoom": 1.0 }), cx);
                            this.dispatch_command("chart:setRange", json!({ "range": "1M" }), cx);
                        }),
                        cx,
                    ))
            }
            ContextMenuState::WorkspaceTab { x, y, tab_id } => {
                let dup_id = tab_id.clone();
                let close_id = tab_id.clone();
                let others_id = tab_id.clone();
                div()
                    .id("ctx-tab-menu")
                    .absolute()
                    .left(px(x.clamp(12.0, 960.0)))
                    .top(px(y.clamp(36.0, 260.0)))
                    .w(px(176.0))
                    .p(px(5.0))
                    .rounded(px(8.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_strong))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .occlude()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(row_item(
                        "ctx-tab-dup",
                        "Duplicate Tab".to_owned(),
                        None,
                        Box::new(move |this, cx| {
                            let src = this
                                .engine
                                .workspace
                                .tabs
                                .iter()
                                .find(|t| t.id == dup_id)
                                .cloned();
                            this.dispatch_command("workspace:newTab", json!({}), cx);
                            if let Some(src_tab) = src
                                && let Some(new_tab) = this.engine.workspace.active_tab_mut()
                            {
                                new_tab.title = format!("{} (copy)", src_tab.title);
                                new_tab.layout = src_tab.layout;
                                new_tab.cells = src_tab.cells;
                                new_tab.active_cell = src_tab.active_cell;
                                this.flush_storage_async(cx);
                                this.trigger_visible_cells_live_sync(cx);
                                cx.notify();
                            }
                        }),
                        cx,
                    ))
                    .child(row_item(
                        "ctx-tab-close",
                        "Close Tab".to_owned(),
                        None,
                        Box::new(move |this, cx| {
                            this.dispatch_command(
                                "workspace:closeTab",
                                json!({ "workspaceId": close_id }),
                                cx,
                            );
                        }),
                        cx,
                    ))
                    .child(row_item(
                        "ctx-tab-close-others",
                        "Close Other Tabs".to_owned(),
                        Some(pal.down),
                        Box::new(move |this, cx| {
                            let others: Vec<String> = this
                                .engine
                                .workspace
                                .tabs
                                .iter()
                                .filter(|t| t.id != others_id)
                                .map(|t| t.id.clone())
                                .collect();
                            for oid in others {
                                this.dispatch_command(
                                    "workspace:closeTab",
                                    json!({ "workspaceId": oid }),
                                    cx,
                                );
                            }
                        }),
                        cx,
                    ))
            }
        };

        let panel = motion::animate_enter_y_elevated(
            ("ctx-menu-in", ctx_key),
            -6.0,
            motion::DUR_ENTER,
            motion::surface_shadow_lg(is_dark),
            panel,
        );

        Some(
            div()
                .id("ctx-menu-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    /// Toggles live market streaming cleanly from either the topbar badge or Tray popover.
    pub(crate) fn set_live_streaming(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.live_streaming = enabled;
        if self.live_streaming && !self.offline_mode {
            self.sync_ticker_hub_symbols();
            self.restart_ws_stream();
            self.trigger_visible_cells_live_sync(cx);
            self.trigger_multi_market_quotes_sync(cx);
        } else {
            self.ws_stream = None;
            self.ticker_hub = None;
        }
        cx.notify();
    }

    /// Starts or updates the unified background `MarketTickerHub` (Binance `!miniTicker@arr` +
    /// Yahoo Finance Live Protobuf WS) subscribed to ALL Watchlist + Screener + Multi-Pane symbols.
    pub fn sync_ticker_hub_symbols(&mut self) {
        if self.offline_mode || !self.live_streaming {
            self.ticker_hub = None;
            return;
        }
        let syms = self.engine.all_watched_symbols();
        if let Some(ref hub) = self.ticker_hub {
            hub.update_watched_symbols(&syms);
        } else {
            self.ticker_hub = Some(MarketTickerHub::start(&syms));
        }
    }

    /// Fetches real live public exchange candles, 4-venue L2 orderbooks, and aggTrades
    /// for a specific `(symbol, timeframe)` on GPUI's background executor.
    pub fn trigger_live_sync_for(
        &self,
        sym: galer_types::InstrumentId,
        tf: Timeframe,
        cx: &mut Context<Self>,
    ) {
        if self.offline_mode {
            return;
        }
        let inflight_key = (sym.as_str().to_owned(), tf.seconds);
        if !self.live_sync_inflight.borrow_mut().insert(inflight_key.clone()) {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let sym_bg = sym.clone();
            let snap = cx
                .background_executor()
                .spawn(async move { fetch_live_instrument_snapshot(&sym_bg, tf, 240) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.live_sync_inflight.borrow_mut().remove(&inflight_key);
                if snap.live {
                    let src = snap.source_label.clone();
                    let sym_key = sym.as_str().to_owned();
                    let prev_fills = this.engine.recent_fills.len();
                    let fired = this.engine.ingest_live_snapshot(snap);
                    this.live_synced_series.insert((sym_key, tf.seconds));
                    let is_active_pair = this.engine.active_symbol().as_ref() == Some(&sym)
                        && this.engine.active_timeframe() == tf;
                    if is_active_pair {
                        this.orchestrator.refresh_initial_greeting(&mut this.engine);
                        this.maybe_prewarm_deep_history(
                            sym.clone(),
                            tf,
                            DEEP_HISTORY_PREWARM_MIN_BARS,
                            DEEP_HISTORY_PREWARM_MAX_BATCHES,
                            cx,
                        );
                    }
                    let settled_decisions = this.settle_decision_memory_for_live_bars(&sym, tf);
                    if settled_decisions > 0 {
                        this.persist_orchestrator();
                    }
                    let new_fills = this.engine.recent_fills.len().saturating_sub(prev_fills);
                    let engine_dirty = this.engine.take_storage_dirty();
                    if new_fills > 0 {
                        this.status_banner = format!(
                            "Auto-filled {new_fills} resting/bracket order(s) · {src}"
                        );
                        this.flush_storage_async(cx);
                    } else if !fired.is_empty() {
                        this.status_banner = format!("Alert triggered ({}) · {src}", fired.len());
                        this.flush_storage_async(cx);
                    } else if engine_dirty {
                        this.flush_storage_async(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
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
        self.trigger_live_sync_for(sym, tf, cx);
    }

    /// Syncs live candles/orderbooks for every visible cell in the active workspace tab
    /// (deduplicated by `(symbol, timeframe)`), preventing secondary `2x2` panes or switched
    /// tabs from staying frozen on 2025 mock data.
    pub fn trigger_visible_cells_live_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let mut seen = BTreeSet::new();
        let mut targets = Vec::new();
        if let Some(tab) = self.engine.workspace.active_tab() {
            for cell in &tab.cells {
                let key = (cell.symbol.as_str().to_owned(), cell.timeframe.seconds);
                if seen.insert(key) {
                    targets.push((cell.symbol.clone(), cell.timeframe));
                }
            }
        }
        if targets.is_empty()
            && let Some(sym) = self.engine.active_symbol()
        {
            targets.push((sym, self.engine.active_timeframe()));
        }
        for (sym, tf) in targets {
            self.trigger_live_sync_for(sym, tf, cx);
        }
    }

    /// Synchronizes cached route plan, WebSocket subscription, `MarketTickerHub` universe,
    /// live candle fetch, quote hydration, fundamentals/derivatives, and news whenever the
    /// active cell, tab, layout, symbol, or timeframe changes.
    fn on_active_instrument_changed(
        &mut self,
        sym_changed: bool,
        tf_changed: bool,
        sync_all_visible: bool,
        cx: &mut Context<Self>,
    ) {
        if sym_changed {
            self.clear_cached_route_plan();
            self.secondary_venues_fail_streak.set(0);
        }
        if !self.offline_mode && self.live_streaming {
            if sym_changed || sync_all_visible {
                self.sync_ticker_hub_symbols();
            }
            if sym_changed || tf_changed {
                self.restart_ws_stream();
            }
            if sync_all_visible {
                self.trigger_visible_cells_live_sync(cx);
                self.trigger_multi_market_quotes_sync(cx);
            } else if sym_changed || tf_changed {
                self.trigger_live_sync(cx);
            }
            if sym_changed {
                if let Some(sym) = self.engine.active_symbol() {
                    self.trigger_single_symbol_quote_sync(sym, cx);
                }
                self.trigger_fundamentals_sync(cx);
                self.trigger_news_sync(cx);
            }
        }
    }

    /// Focuses `idx` in the active multi-chart tab and refreshes WS/live data if its instrument differs.
    fn set_active_cell(&mut self, idx: usize, cx: &mut Context<Self>) {
        let already_active = self
            .engine
            .workspace
            .active_tab()
            .is_some_and(|t| t.active_cell == idx);
        if already_active {
            return;
        }
        let prev_sym = self.engine.active_symbol();
        let prev_tf = self.engine.active_timeframe();
        if let Some(tab) = self.engine.workspace.active_tab_mut() {
            tab.active_cell = idx;
        }
        let new_sym = self.engine.active_symbol();
        let new_tf = self.engine.active_timeframe();
        let sym_changed = new_sym != prev_sym;
        let tf_changed = new_tf != prev_tf;
        if sym_changed || tf_changed {
            self.on_active_instrument_changed(sym_changed, tf_changed, false, cx);
        }
    }

    /// Batch-hydrates real live quotes across ALL markets (Crypto + Stocks + ETFs + Indices +
    /// Forex + Commodities + Bonds) off-thread so Watchlist, Screener, and Multi-Pane charts
    /// start 100% live immediately and newly added tickers never freeze at `100.0`.
    pub fn trigger_multi_market_quotes_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode || self.multi_quotes_sync_inflight.get() {
            return;
        }
        let syms = self.engine.all_watched_symbols();
        if syms.is_empty() {
            return;
        }
        self.multi_quotes_sync_inflight.set(true);
        cx.spawn(async move |weak, cx| {
            let live_quotes = cx
                .background_executor()
                .spawn(async move { fetch_live_multi_market_quotes(&syms) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.multi_quotes_sync_inflight.set(false);
                if live_quotes.is_empty() {
                    return;
                }
                let (alerts, fills) = this.engine.ingest_live_multi_quotes(&live_quotes);
                if !fills.is_empty() {
                    this.status_banner = format!("Auto-filled {} resting/bracket order(s)", fills.len());
                    this.flush_storage_async(cx);
                } else if !alerts.is_empty() {
                    this.status_banner = format!("Alert triggered ({})", alerts.len());
                    this.flush_storage_async(cx);
                } else if this.engine.take_storage_dirty() {
                    this.flush_storage_async(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fast single-instrument quote hydration off-thread when selecting or adding any fresh global ticker.
    pub fn trigger_single_symbol_quote_sync(
        &self,
        sym: galer_types::InstrumentId,
        cx: &mut Context<Self>,
    ) {
        if self.offline_mode {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let live_quotes = cx
                .background_executor()
                .spawn(async move { fetch_live_multi_market_quotes(&[sym]) })
                .await;
            if live_quotes.is_empty() {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                let _ = this.engine.ingest_live_multi_quotes(&live_quotes);
                cx.notify();
            });
        })
        .detach();
    }

    /// Settles open non-synthetic decisions in `orchestrator.decision_memory` strictly against
    /// closed live OHLCV bars (`settle_decision_memory_bars`, never premature scalar ticks),
    /// refreshing `engine.calibration_model_json` when any decision closes.
    pub(crate) fn settle_decision_memory_for_live_bars(
        &mut self,
        sym: &galer_types::InstrumentId,
        tf: Timeframe,
    ) -> usize {
        if self.offline_mode
            || self.engine.workspace.replay.active
            || !self.engine.has_live_series(sym, tf)
        {
            return 0;
        }
        let key = (sym.as_str().to_owned(), tf.seconds);
        let Some(series) = self.engine.series_cache.get(&key) else {
            return 0;
        };
        let total_bars = series.len();
        if total_bars <= 1 {
            return 0;
        }
        // Exclude the rightmost still-forming candle so settlement only evaluates closed live bars.
        let closed_bars: Vec<Bar> = series.iter().take(total_bars.saturating_sub(1)).collect();
        if closed_bars.is_empty() {
            return 0;
        }
        let spread_bps = self
            .engine
            .liquidity
            .nbbo(sym)
            .ok()
            .map(|n| n.spread_bps.clamp(0.5, 50.0))
            .unwrap_or_else(|| {
                if is_crypto_instrument(sym) {
                    2.0
                } else {
                    4.0
                }
            });
        let fee_bps = if is_crypto_instrument(sym) {
            let venue = sym.exchange_part().unwrap_or("BINANCE");
            galer_liquidity::default_venue_maker_taker_fees(venue).1
        } else {
            1.0
        };
        let tf_label = tf.label();
        let settled = self.orchestrator.settle_decision_memory_bars(
            sym.as_str(),
            &tf_label,
            &closed_bars,
            fee_bps,
            spread_bps,
        );
        if settled > 0
            && let Ok(raw_cal) = self.orchestrator.export_calibration_model_json()
            && let Ok(cal_val) = serde_json::from_str::<Value>(&raw_cal)
        {
            self.engine.calibration_model_json = Some(cal_val);
            self.engine.mark_storage_dirty();
        }
        settled
    }

    /// Persists the local T3-style AgentOrchestrator threads, workflow runs, custom ACP providers,
    /// AND dedicated `decision_ledger:v2` + `calibration_model:v1` keys to `redb` off-thread so
    /// UI frames never stall on disk fsync.
    pub fn persist_orchestrator(&self) {
        if let Some(ref db_path) = self.db_path
            && let Ok(val) = serde_json::to_value(&self.orchestrator)
        {
            let ledger_val = self
                .orchestrator
                .export_decision_memory_json()
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
            let cal_val = self
                .orchestrator
                .export_calibration_model_json()
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
            let path = db_path.clone();
            let lock = Arc::clone(&self.storage_lock);
            let _ = std::thread::Builder::new()
                .name("galer-db-orch".to_owned())
                .spawn(move || {
                    let _guard = lock.lock();
                    if let Ok(storage) = GalerStorage::open(&path) {
                        let _ = storage.save_orchestrator_json(&val);
                        if let Some(ref lv) = ledger_val {
                            let _ = storage.save_decision_ledger_json(lv);
                        }
                        if let Some(ref cv) = cal_val {
                            let _ = storage.save_calibration_model_json(cv);
                        }
                    }
                });
        }
    }

    /// Flushes a `Send` persistence snapshot of engine state to `redb` on GPUI's background
    /// executor (0.0ms UI-thread blocking, serialized under `storage_lock`), surfacing any
    /// lock-contention or write warnings instead of silently dropping writes.
    pub fn flush_storage_async(&mut self, cx: &mut Context<Self>) {
        self.storage_dirty = false;
        self.storage_dirty_since = None;
        let _ = self.engine.take_storage_dirty();
        let Some(path) = self.db_path.clone() else {
            return;
        };
        let snap = self.engine.persist_snapshot();
        let lock = Arc::clone(&self.storage_lock);
        cx.spawn(async move |weak, cx| {
            let write_res: Result<(), (bool, String)> = cx
                .background_executor()
                .spawn(async move {
                    let _guard = lock.lock();
                    match GalerStorage::open(&path) {
                        Ok(storage) => snap
                            .write_to_storage(&storage)
                            .map_err(|e| (GalerStorage::is_lock_contention_error(&e), e.to_string())),
                        Err(e) => Err((GalerStorage::is_lock_contention_error(&e), e.to_string())),
                    }
                })
                .await;
            let _ = weak.update(cx, |this, cx| match write_res {
                Ok(()) => {
                    if this.engine.storage_warning().is_some() {
                        this.engine.clear_storage_warning();
                        cx.notify();
                    }
                }
                Err((is_lock, msg)) => {
                    let warn = if is_lock {
                        format!("Storage lock busy (retry pending): {msg}")
                    } else {
                        format!("Storage write warning: {msg}")
                    };
                    this.engine.set_storage_warning(warn.clone());
                    this.status_banner = warn;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Refreshes secondary L2 exchange books (OKX, Bybit, Kraken) off-thread without touching
    /// Binance's real-time 100ms WebSocket candles or book.
    pub fn trigger_secondary_venues_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode || self.secondary_venues_sync_inflight.get() {
            return;
        }
        let Some(sym) = self.engine.active_symbol() else {
            return;
        };
        self.secondary_venues_sync_inflight.set(true);
        cx.spawn(async move |weak, cx| {
            let books = cx
                .background_executor()
                .spawn(async move { fetch_live_secondary_venue_books(&sym, 16) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.secondary_venues_sync_inflight.set(false);
                if books.is_empty() {
                    let next = this.secondary_venues_fail_streak.get().saturating_add(1);
                    this.secondary_venues_fail_streak.set(next);
                    return;
                }
                this.secondary_venues_fail_streak.set(0);
                this.engine.ingest_ws_secondary_books(books);
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts or restarts the real-time low-latency multi-venue WebSocket stream (Binance + Bybit + OKX + Kraken).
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
            self.ws_stream = start_multi_venue_ws_stream(sym, tf);
        }
    }

    /// Fetches real live breaking News headlines across Crypto & TradFi off-thread
    /// (merges active-symbol headlines with global breaking feed, deduplicated newest-first).
    pub fn trigger_news_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let active_sym_str = self
            .engine
            .active_symbol()
            .map(|s| s.as_str().to_owned());
        cx.spawn(async move |weak, cx| {
            let merged = cx
                .background_executor()
                .spawn(async move {
                    let mut items = fetch_live_market_news(None, 30);
                    if let Some(ref sym_s) = active_sym_str {
                        let sym_items = fetch_live_market_news(Some(sym_s), 15);
                        let mut seen: BTreeSet<String> =
                            items.iter().map(|i| i.title.to_ascii_lowercase()).collect();
                        for it in sym_items {
                            if seen.insert(it.title.to_ascii_lowercase()) {
                                items.push(it);
                            }
                        }
                    }
                    items.sort_by_key(|a| std::cmp::Reverse(a.published_at_ms));
                    items.truncate(45);
                    items
                })
                .await;
            if merged.is_empty() {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                this.engine.set_live_news(merged);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches the real current-week macroeconomic calendar off-thread (High/Medium/Low impact events).
    pub fn trigger_calendar_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let events = cx
                .background_executor()
                .spawn(async move { fetch_live_economic_calendar() })
                .await;
            if events.is_empty() {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                this.engine.set_live_calendar(events);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches the real live global macro snapshot (`DXY`, `US10Y`, `VIX`, `BTC.D`, `F&G`) off-thread.
    pub fn trigger_macro_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { fetch_live_macro_snapshot() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.engine.set_live_macro(snap);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches live Fundamentals (and Crypto Perpetual Derivatives when active symbol is crypto)
    /// for the active chart instrument strictly off-thread.
    pub fn trigger_fundamentals_sync(&self, cx: &mut Context<Self>) {
        if self.offline_mode {
            return;
        }
        let Some(sym) = self.engine.active_symbol() else {
            return;
        };
        let sym_key = sym.as_str().to_owned();
        let crypto = is_crypto_instrument(&sym);
        cx.spawn(async move |weak, cx| {
            let (fund, deriv_opt) = cx
                .background_executor()
                .spawn(async move {
                    let fund = fetch_live_fundamentals(&sym);
                    let deriv = if crypto {
                        Some(fetch_crypto_derivatives(sym.as_str()))
                    } else {
                        None
                    };
                    (fund, deriv)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.engine.set_live_fundamentals(&sym_key, fund);
                if let Some(deriv) = deriv_opt {
                    this.engine.set_live_derivatives(&sym_key, deriv);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Debounced (`180ms`) off-thread live global symbol search across Crypto (Binance/Coinbase/Bybit),
    /// Stocks, ETFs, Indices, Forex, Commodities & Bonds (Yahoo Finance autocomplete).
    pub fn trigger_live_symbol_search(&mut self, query: String, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_owned();
        self.live_search_seq = self.live_search_seq.wrapping_add(1);
        let seq = self.live_search_seq;
        if self.offline_mode || trimmed.len() < 2 {
            self.live_search_query = trimmed;
            self.live_search_loading = false;
            if self.live_search_query.is_empty() {
                self.live_search_results.clear();
            }
            return;
        }
        if self.live_search_query == trimmed && !self.live_search_results.is_empty() {
            return;
        }
        self.live_search_query = trimmed.clone();
        self.live_search_loading = true;
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let still_current = weak
                .update(cx, |this, _| this.live_search_seq == seq)
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let q_bg = trimmed.clone();
            let results = cx
                .background_executor()
                .spawn(async move { search_live_symbols_filtered(&q_bg, None, 40) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.live_search_seq == seq && this.live_search_query == trimmed {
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

    /// Starts the real-time 60 FPS (`16ms`) coalesced WebSocket drain, unified all-market
    /// `MarketTickerHub` drain, smooth price/zoom/pan animation driver, off-thread debounced
    /// `redb` persistence, secondary-venue depth refresh, multi-market batch quote hydration,
    /// live news/calendar/macro/fundamentals refresh, and Bar Replay loop inside GPUI's async executor.
    pub fn start_live_ticker(&mut self, cx: &mut Context<Self>) {
        if !self.offline_mode {
            self.engine
                .set_feed_status(FeedStatus::Reconnecting, Some("Connecting to live feed…"));
            self.sync_ticker_hub_symbols();
            self.restart_ws_stream();
            self.trigger_visible_cells_live_sync(cx);
            self.trigger_multi_market_quotes_sync(cx);
            self.trigger_news_sync(cx);
            self.trigger_calendar_sync(cx);
            self.trigger_macro_sync(cx);
            self.trigger_fundamentals_sync(cx);
            self.refresh_all_provider_auth_async(cx);
        } else {
            self.engine
                .set_feed_status(FeedStatus::Offline, Some("Offline (Simulated)"));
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

                    // 0a. T3-style GitHub Releases Auto-Updater:
                    // - Live byte progress polling during installer download
                    // - Silent background check ~3s after launch + every 30 minutes
                    if let Some(ref prog) = this.update_download_progress
                        && let UpdateStatus::Downloading {
                            ref mut downloaded_bytes,
                            ref mut total_bytes,
                            ..
                        } = this.update_status
                    {
                        let dl = prog.0.load(Ordering::Relaxed);
                        let tot = prog.1.load(Ordering::Relaxed);
                        let tot_opt = (tot > 0).then_some(tot);
                        if *downloaded_bytes != dl || *total_bytes != tot_opt {
                            *downloaded_bytes = dl;
                            *total_bytes = tot_opt;
                            dirty = true;
                        }
                    }
                    if !this.offline_mode {
                        let initial_check_due =
                            frame_tick == 180 && matches!(this.update_status, UpdateStatus::Idle);
                        let periodic_check_due = frame_tick.is_multiple_of(3600)
                            && matches!(
                                this.update_status,
                                UpdateStatus::Idle
                                    | UpdateStatus::UpToDate { .. }
                                    | UpdateStatus::Error(_)
                            )
                            && this.last_update_check_at.is_none_or(|t| {
                                now.saturating_duration_since(t) >= Duration::from_secs(1800)
                            });
                        if initial_check_due || periodic_check_due {
                            this.check_for_updates_async(false, cx);
                        }
                    }

                    // 0a-stream. Drain live incremental BYOS/ACP `TurnStreamEvent` channel at 60 FPS!
                    {
                        let mut stream_events = Vec::new();
                        let mut stream_closed = false;
                        if let Some((ref s_tid, s_turn_id, ref rx)) = this.active_stream_rx {
                            if this.is_turn_cancelled(s_tid, s_turn_id) {
                                stream_closed = true;
                            } else {
                                loop {
                                    match rx.try_recv() {
                                        Ok(ev) => stream_events.push(ev),
                                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                            stream_closed = true;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        if stream_closed {
                            this.active_stream_rx = None;
                        }
                        if !stream_events.is_empty() {
                            for ev in stream_events {
                                match ev {
                                    TurnStreamEvent::TextDelta(chunk) => {
                                        this.streaming_turn_text.push_str(&chunk);
                                    }
                                    TurnStreamEvent::ThinkingDelta(chunk) => {
                                        this.streaming_turn_thinking.push_str(&chunk);
                                    }
                                    TurnStreamEvent::ToolStart { name, args, .. } => {
                                        this.streaming_status = Some(format!("Running {name}…"));
                                        this.streaming_tools.push((name, None, args));
                                    }
                                    TurnStreamEvent::ToolEnd {
                                        name, summary, ok, ..
                                    } => {
                                        if let Some(slot) = this
                                            .streaming_tools
                                            .iter_mut()
                                            .rev()
                                            .find(|(n, done, _)| n == &name && done.is_none())
                                        {
                                            slot.1 = Some(ok);
                                            slot.2 = summary;
                                        } else {
                                            this.streaming_tools.push((name, Some(ok), summary));
                                        }
                                    }
                                    TurnStreamEvent::Usage {
                                        input_tokens,
                                        output_tokens,
                                    } => {
                                        this.last_stream_usage = Some((input_tokens, output_tokens));
                                    }
                                    TurnStreamEvent::Status(s) => {
                                        this.streaming_status = Some(s);
                                    }
                                    TurnStreamEvent::SessionId(_) => {}
                                }
                            }
                            if this.chat_pinned_bottom {
                                this.chat_autoscroll_frames = 3;
                            }
                            dirty = true;
                        }
                    }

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
                                this.engine
                                    .set_feed_status(FeedStatus::Live, Some(&label));
                            }
                            if let Some((inst, bid, bid_q, ask, ask_q, ts)) =
                                batch.latest_book_ticker
                            {
                                this.engine.ingest_ws_book_ticker(
                                    &inst, bid, bid_q, ask, ask_q, ts,
                                );
                            }
                            if !batch.latest_depths.is_empty() {
                                for (_, book) in batch.latest_depths {
                                    this.engine.ingest_ws_depth(book);
                                }
                            } else if let Some((_, book)) = batch.latest_depth {
                                this.engine.ingest_ws_depth(book);
                            }
                            let mut ws_mutated_durable = false;
                            let mut settled_any_decisions = false;
                            for (inst, tf, bar) in batch.closed_klines {
                                let (alerts, fills) =
                                    this.engine.ingest_ws_bar_closed(&inst, tf, bar, true);
                                this.live_synced_series
                                    .insert((inst.as_str().to_owned(), tf.seconds));
                                if this.settle_decision_memory_for_live_bars(&inst, tf) > 0 {
                                    settled_any_decisions = true;
                                }
                                if !fills.is_empty() {
                                    ws_mutated_durable = true;
                                    this.status_banner = format!(
                                        "Auto-filled {} resting/bracket order(s) @ {:.2}",
                                        fills.len(),
                                        bar.close
                                    );
                                } else if !alerts.is_empty() {
                                    ws_mutated_durable = true;
                                    this.status_banner =
                                        format!("Alert triggered ({})", alerts.len());
                                }
                            }
                            if settled_any_decisions {
                                this.persist_orchestrator();
                            }
                            if let Some((inst, tf, bar)) = batch.latest_kline {
                                let (alerts, fills) = this.engine.ingest_ws_bar(&inst, tf, bar);
                                this.live_synced_series
                                    .insert((inst.as_str().to_owned(), tf.seconds));
                                if !fills.is_empty() {
                                    ws_mutated_durable = true;
                                    this.status_banner = format!(
                                        "Auto-filled {} resting/bracket order(s) @ {:.2}",
                                        fills.len(),
                                        bar.close
                                    );
                                } else if !alerts.is_empty() {
                                    ws_mutated_durable = true;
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
                                    if !fills.is_empty() {
                                        ws_mutated_durable = true;
                                        if let Some(sum) = batch.trade_summary.as_ref() {
                                            this.status_banner = format!(
                                                "Auto-filled {} resting/bracket order(s) @ {:.2}",
                                                fills.len(),
                                                sum.close
                                            );
                                        }
                                    } else if !alerts.is_empty() {
                                        ws_mutated_durable = true;
                                        this.status_banner =
                                            format!("Alert triggered ({})", alerts.len());
                                    }
                                }
                            }
                            if let Some(lq) = batch.latest_live_quote {
                                let venue = if is_crypto_instrument(&lq.instrument) {
                                    lq.instrument
                                        .exchange_part()
                                        .unwrap_or("BINANCE")
                                        .to_owned()
                                } else {
                                    "YAHOO".to_owned()
                                };
                                let existing_q = this.engine.live_quote(lq.instrument.as_str());
                                let ticker_q = LiveTickerQuote {
                                    symbol_key: lq.instrument.as_str().to_owned(),
                                    instrument: lq.instrument,
                                    price: lq.price,
                                    change_pct: lq
                                        .change_24h_pct
                                        .or_else(|| existing_q.map(|q| q.change_pct))
                                        .unwrap_or(0.0),
                                    volume: lq
                                        .volume_24h
                                        .or_else(|| existing_q.map(|q| q.volume_24h))
                                        .unwrap_or(0.0),
                                    bid: lq.bid,
                                    ask: lq.ask,
                                    session: lq.session,
                                    venue,
                                    ts_ms: lq.ts_ms,
                                };
                                let (alerts, fills) =
                                    this.engine.ingest_live_ticker_quotes(&[ticker_q]);
                                if !fills.is_empty() {
                                    ws_mutated_durable = true;
                                    this.status_banner = format!(
                                        "Auto-filled {} resting/bracket order(s)",
                                        fills.len()
                                    );
                                } else if !alerts.is_empty() {
                                    ws_mutated_durable = true;
                                    this.status_banner =
                                        format!("Alert triggered ({})", alerts.len());
                                }
                            }
                            if ws_mutated_durable || this.engine.take_storage_dirty() {
                                this.flush_storage_async(cx);
                            }
                            dirty = true;
                        }
                    }

                    // 1b. Drain unified background `MarketTickerHub` (Binance `!miniTicker@arr` +
                    //     Yahoo Finance Live Protobuf WS) so EVERY Watchlist row, Screener row,
                    //     and secondary multi-pane grid cell ticks live at 60 FPS!
                    if this.live_streaming
                        && !this.offline_mode
                        && !this.engine.workspace.replay.active
                        && let Some(ref hub) = this.ticker_hub
                    {
                        let hub_quotes = hub.drain_quotes();
                        if !hub_quotes.is_empty() {
                            let (alerts, fills) =
                                this.engine.ingest_live_ticker_quotes(&hub_quotes);
                            if !fills.is_empty() {
                                this.status_banner = format!(
                                    "Auto-filled {} resting/bracket order(s)",
                                    fills.len()
                                );
                                this.flush_storage_async(cx);
                            } else if !alerts.is_empty() {
                                this.status_banner =
                                    format!("Alert triggered ({})", alerts.len());
                                this.flush_storage_async(cx);
                            } else if this.engine.take_storage_dirty() {
                                this.flush_storage_async(cx);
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

                    // 3. Smooth 60 FPS cursor-anchored scroll-wheel zoom easing.
                    if let Some(mut sz) = this.smooth_zoom {
                        let prev_vis = (sz.current_bars.round() as usize).clamp(20, 400);
                        let (next_bars, animating) = advance_exponential_smooth(
                            sz.current_bars,
                            sz.target_bars,
                            dt_secs,
                            0.055,
                            0.002,
                        );
                        sz.current_bars = next_bars;
                        let next_vis = (next_bars.round() as usize).clamp(20, 400);
                        let delta_vis = (next_vis as f64) - (prev_vis as f64);
                        let right_weight = f64::from((1.0 - sz.anchor_x_frac).clamp(0.0, 1.0));
                        sz.offset_residual += delta_vis * right_weight * 0.5;
                        let off_shift = sz.offset_residual.trunc() as i32;
                        if off_shift != 0 {
                            sz.offset_residual -= f64::from(off_shift);
                        }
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
                                    if off_shift != 0 && cell.right_offset < 0 {
                                        cell.right_offset = cell
                                            .right_offset
                                            .saturating_add(off_shift)
                                            .clamp(-5000, 120);
                                        changed = true;
                                    }
                                }
                            } else if let Some(cell) = tab.cells.get_mut(sz.cell_idx) {
                                if cell.visible_bars != next_vis {
                                    cell.visible_bars = next_vis;
                                    changed = true;
                                }
                                if off_shift != 0 && cell.right_offset < 0 {
                                    cell.right_offset = cell
                                        .right_offset
                                        .saturating_add(off_shift)
                                        .clamp(-5000, 120);
                                    changed = true;
                                }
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

                    // 4. Smooth 60 FPS kinetic chart pan glide after drag release + left-pan history pagination.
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
                                    .clamp(-5000, 120);
                                if sync_time {
                                    for cell in &mut tab.cells {
                                        cell.right_offset = new_off;
                                    }
                                } else if let Some(cell) = tab.cells.get_mut(pi.cell_idx) {
                                    cell.right_offset = new_off;
                                }
                            }
                            if whole < 0 {
                                this.maybe_trigger_historical_pagination(pi.cell_idx, cx);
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

                    // 5. Off-thread debounced `redb` persistence flush (zero UI frame stall)
                    //    + immediate flush whenever `galer-engine` marks `storage_dirty` (fills/SL-TP/alerts).
                    if this.engine.take_storage_dirty()
                        || (this.storage_dirty
                            && this.storage_dirty_since.is_some_and(|t| {
                                now.saturating_duration_since(t) >= Duration::from_millis(600)
                            }))
                    {
                        this.flush_storage_async(cx);
                    }

                    // 5b. Smooth TradingView variable-cadence Bar Replay playback (`1x` / `2x` / `5x` / `10x`)
                    if this.engine.workspace.replay.active
                        && this.engine.workspace.replay.playing
                    {
                        let replay_interval: u64 = match this.engine.workspace.replay.speed_x {
                            10.. => 6,
                            5..=9 => 12,
                            2..=4 => 30,
                            _ => 60,
                        };
                        if frame_tick.is_multiple_of(replay_interval) {
                            let _ = this.engine.dispatch(
                                "replay:control",
                                json!({ "action": "step", "bars": 1 }),
                            );
                            dirty = true;
                        }
                    }

                    // 6. 1-second cadence (~60 × 16ms): secondary-venue depth sync,
                    //    multi-market batch quote hydration, live News/Calendar/Macro/Fundamentals,
                    //    live WS badge refresh, and offline fallback drift.
                    if frame_tick.is_multiple_of(60) {
                        let sec = frame_tick / 60;
                        if this.live_streaming && !this.engine.workspace.replay.active {
                            if !this.offline_mode {
                                let active_is_crypto = this
                                    .engine
                                    .active_symbol()
                                    .as_ref()
                                    .is_none_or(is_crypto_instrument);
                                if ws_connected {
                                    if active_is_crypto {
                                        // WebSocket drives active crypto depth + candles;
                                        // adaptively back off REST secondary-venue polls if those venues
                                        // are blocked on the user's network so background threads stay free.
                                        let sec_interval: u64 =
                                            match this.secondary_venues_fail_streak.get() {
                                                0 => 4,
                                                1..=2 => 16,
                                                _ => 48,
                                            };
                                        if sec.is_multiple_of(sec_interval) {
                                            this.trigger_secondary_venues_sync(cx);
                                        }
                                        // If WS connected before REST historical candles hydrated (or REST
                                        // failed transiently), keep retrying historical hydration every 8s.
                                        if sec.is_multiple_of(8)
                                            && let Some(active_sym) = this.engine.active_symbol()
                                        {
                                            let active_tf = this.engine.active_timeframe();
                                            let active_key =
                                                (active_sym.as_str().to_owned(), active_tf.seconds);
                                            let bar_len = this
                                                .engine
                                                .series_cache
                                                .get(&active_key)
                                                .map_or(0, galer_series::BarSeries::len);
                                            if !this.live_synced_series.contains(&active_key)
                                                || bar_len < 20
                                            {
                                                this.trigger_visible_cells_live_sync(cx);
                                            }
                                        }
                                    } else if sec.is_multiple_of(45) {
                                        // Yahoo Live WS drives sub-second TradFi/FX/Commodity ticks;
                                        // periodically reconcile exact bar OHLCV history off-thread.
                                        this.trigger_visible_cells_live_sync(cx);
                                    }
                                    // Keep topbar WS telemetry (`ms` / `msg/s` / session) & candle countdown fresh
                                    dirty = true;
                                } else {
                                    // WS reconnecting -> HTTP snapshot every 8s (NEVER inject synthetic
                                    // `market:tick` drift in online mode while a live feed reconnects!)
                                    if sec.is_multiple_of(8) {
                                        this.trigger_visible_cells_live_sync(cx);
                                    }
                                    dirty = true;
                                }
                                if sec.is_multiple_of(20) {
                                    this.trigger_multi_market_quotes_sync(cx);
                                }
                                if sec.is_multiple_of(30)
                                    && let Some(active_sym) = this.engine.active_symbol()
                                {
                                    let active_tf = this.engine.active_timeframe();
                                    if this.settle_decision_memory_for_live_bars(&active_sym, active_tf) > 0 {
                                        this.persist_orchestrator();
                                        this.flush_storage_async(cx);
                                        dirty = true;
                                    }
                                }
                                if sec.is_multiple_of(120) {
                                    this.trigger_news_sync(cx);
                                }
                                if sec.is_multiple_of(180) {
                                    this.trigger_macro_sync(cx);
                                    this.trigger_fundamentals_sync(cx);
                                }
                                if sec.is_multiple_of(600) {
                                    this.trigger_calendar_sync(cx);
                                }
                            } else {
                                let _ = this.engine.dispatch("market:tick", json!({}));
                                dirty = true;
                            }
                        }
                        if this.engine.workspace.quant_chat_open
                            && this.quant_panel_view == QuantPanelView::Swarm
                            && sec.is_multiple_of(15)
                        {
                            dirty = true;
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
        self.context_menu = None;
        self.show_settings_modal = false;
        self.show_palette_modal = false;
        self.show_tray_popover = false;
        self.show_symbol_modal = false;
        self.show_indicators_modal = false;
        if self.active_popover.as_ref() == Some(&kind) {
            self.active_popover = None;
            self.focused_input = None;
            self.drawing_flyout_anchor_y = None;
            if matches!(kind, PopoverKind::DrawingGroupFlyout(_)) {
                self.inputs.clear(InputTarget::DrawingFlyoutSearch);
            }
        } else {
            if matches!(kind, PopoverKind::DrawingGroupFlyout(_)) {
                self.inputs.clear(InputTarget::DrawingFlyoutSearch);
            } else {
                self.drawing_flyout_anchor_y = None;
            }
            if kind == PopoverKind::QuantModelMenu {
                self.model_picker_cursor = 0;
                let has_favorites = self
                    .orchestrator
                    .providers
                    .iter()
                    .filter(|p| p.enabled)
                    .any(|p| p.models.iter().any(|m| m.enabled && m.favorite));
                if has_favorites {
                    self.model_picker_tab = "favorites".to_owned();
                }
            } else if kind == PopoverKind::ConnectAgentModal {
                self.refresh_mcp_clients_async(false, cx);
            }
            self.active_popover = Some(kind);
            self.focused_input = focus;
        }
        cx.notify();
    }

    /// Resolves window coordinates `(mx, my)` on `cell_idx` into
    /// `(rx, ry, ChartPoint, CanvasPaintData, ChartPaintOptions)` honoring manual Y-range,
    /// scale mode, and TradingView OHLC Magnet snapping.
    fn canvas_point_at(
        &mut self,
        cell_idx: usize,
        mx: f32,
        my: f32,
    ) -> Option<(f32, f32, ChartPoint, CanvasPaintData, ChartPaintOptions)> {
        let b = self.cell_bounds.borrow().get(&cell_idx).copied()?;
        let bx = f32::from(b.origin.x);
        let by = f32::from(b.origin.y);
        let bw = f32::from(b.size.width).max(1.0);
        let bh = f32::from(b.size.height).max(1.0);
        let rx = ((mx - bx) / bw).clamp(0.0, 1.0);
        let ry = ((my - by) / bh).clamp(0.0, 1.0);
        let (paint_data, _, drawing_styles, clouds) = self.collect_cell_paint_data(cell_idx);
        let paint_opts = self.build_cell_paint_options(
            cell_idx,
            &paint_data,
            drawing_styles,
            Vec::new(),
            clouds,
            None,
        );
        let (price, time_ms) = paint_data.price_and_time_at_with_options(rx, ry, &paint_opts)?;
        Some((rx, ry, ChartPoint { time_ms, price }, paint_data, paint_opts))
    }

    /// Handles global workstation keyboard shortcuts (when no editable text input captures the key).
    fn handle_global_keydown(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if crate::input::handle_input_keydown(self, ev, cx) {
            return;
        }
        let key = ev.keystroke.key.as_str();
        let mods = &ev.keystroke.modifiers;
        let primary = is_primary_modifier(mods);

        if key == "escape" {
            self.active_popover = None;
            self.drawing_flyout_anchor_y = None;
            self.inputs.clear(InputTarget::DrawingFlyoutSearch);
            self.context_menu = None;
            self.show_settings_modal = false;
            self.show_palette_modal = false;
            self.show_tray_popover = false;
            self.show_symbol_modal = false;
            self.show_indicators_modal = false;
            self.focused_input = None;
            self.pending_drawing = None;
            self.pending_brush = None;
            self.pending_multi_points = None;
            self.drawing_drag = None;
            self.trade_overlay_drag = None;
            self.drag_time_axis = None;
            self.selected_drawing_id = None;
            self.hovered_anchor = None;
            self.measure_overlay = None;
            self.capture_rect = None;
            self.capture_dragging = false;
            self.zoom_in_mode = false;
            self.zoom_box_rect = None;
            self.replay_pick_bar_mode = false;
            self.price_axis_action = None;
            if self.engine.workspace.armed_tool.is_some() {
                self.dispatch_command("chart:setTool", json!({ "type": null }), cx);
            }
            if self.engine.workspace.drawing_mode.is_some() {
                self.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
            }
            cx.notify();
            return;
        }

        if (key == "delete" || key == "backspace")
            && !primary
            && !mods.alt
            && let Some(sel_id) = self.selected_drawing_id.take()
        {
            self.hovered_anchor = None;
            self.drawing_drag = None;
            self.dispatch_command("chart:removeDrawing", json!({ "id": sel_id }), cx);
            return;
        }

        if primary && !mods.alt && key.eq_ignore_ascii_case("k") {
            self.open_popover(
                PopoverKind::CommandPalette,
                Some(InputTarget::CommandPaletteSearch),
                cx,
            );
            return;
        }
        if primary && !mods.alt && key == "," {
            self.open_popover(PopoverKind::ChartSettingsModal, None, cx);
            return;
        }
        if primary && !mods.alt && key.eq_ignore_ascii_case("s") {
            self.flush_storage_async(cx);
            self.persist_orchestrator();
            self.status_banner = "Workspace & Quant state saved".to_owned();
            cx.notify();
            return;
        }
        if primary && !mods.alt && !mods.shift && key.eq_ignore_ascii_case("t") {
            self.dispatch_command("workspace:newTab", json!({}), cx);
            return;
        }
        if primary && !mods.alt && mods.shift && key.eq_ignore_ascii_case("w") {
            self.open_popover(PopoverKind::WorkflowsModal, None, cx);
            return;
        }
        if primary && !mods.alt && !mods.shift && key.eq_ignore_ascii_case("w") {
            if self.engine.workspace.tabs.len() > 1 {
                let close_id = self.engine.workspace.active_tab_id.clone();
                self.dispatch_command(
                    "workspace:closeTab",
                    json!({ "workspaceId": close_id }),
                    cx,
                );
            }
            return;
        }
        if primary && !mods.alt && mods.shift && key.eq_ignore_ascii_case("a") {
            self.open_popover(PopoverKind::ConnectAgentModal, None, cx);
            return;
        }
        if is_redo_shortcut(key, mods) {
            if self.engine.can_redo_drawing() {
                self.dispatch_command("drawings:redo", json!({}), cx);
            } else {
                self.dispatch_command("chart:redo", json!({}), cx);
            }
            return;
        }
        if primary && !mods.alt && key.eq_ignore_ascii_case("z") {
            if self.engine.can_undo_drawing() {
                self.dispatch_command("drawings:undo", json!({}), cx);
            } else {
                self.dispatch_command("chart:undo", json!({}), cx);
            }
            return;
        }
        if primary && !mods.alt {
            match key {
                "+" | "=" => {
                    self.dispatch_command("chart:zoom", json!({ "delta": -14 }), cx);
                    return;
                }
                "-" => {
                    self.dispatch_command("chart:zoom", json!({ "delta": 14 }), cx);
                    return;
                }
                "0" => {
                    let active_idx = self
                        .engine
                        .workspace
                        .active_tab()
                        .map_or(0, |t| t.active_cell);
                    self.reset_chart_view(active_idx, cx);
                    return;
                }
                _ => {}
            }
        }
        if mods.alt && !primary {
            if key.eq_ignore_ascii_case("r") {
                let active_idx = self
                    .engine
                    .workspace
                    .active_tab()
                    .map_or(0, |t| t.active_cell);
                self.reset_chart_view(active_idx, cx);
                return;
            }
            if key.eq_ignore_ascii_case("g") {
                self.open_popover(
                    PopoverKind::GoToDateModal,
                    Some(InputTarget::GoToDate),
                    cx,
                );
                return;
            }
            let tool = match key.to_ascii_lowercase().as_str() {
                "t" => Some("trendline"),
                "h" => Some("hline"),
                "v" => Some("vline"),
                "f" => Some("fib-retracement"),
                _ => None,
            };
            if let Some(tid) = tool {
                self.pending_drawing = None;
                self.zoom_in_mode = false;
                self.zoom_box_rect = None;
                self.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                self.dispatch_command("chart:setTool", json!({ "type": tid }), cx);
                return;
            }
            if key.eq_ignore_ascii_case("m") {
                self.zoom_in_mode = false;
                self.zoom_box_rect = None;
                self.dispatch_command("chart:setMode", json!({ "mode": "measure" }), cx);
                return;
            }
        }
        if !primary && !mods.alt {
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
                    let active_idx = self
                        .engine
                        .workspace
                        .active_tab()
                        .map_or(0, |t| t.active_cell);
                    self.reset_chart_view(active_idx, cx);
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
        let prev_sym = self.engine.active_symbol();
        let prev_tf = self.engine.active_timeframe();
        let added_wl_sym = if command_id == "watchlist:config" {
            payload
                .get("addSymbol")
                .and_then(Value::as_str)
                .and_then(|s| galer_types::InstrumentId::new(s).ok())
        } else {
            None
        };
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
                    self.clear_cached_route_plan();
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
                if command_id == "chart:setTool"
                    && let Some(ref tid) = self.engine.workspace.armed_tool
                    && let Some(grp) = Self::drawing_group_for_tool(tid)
                {
                    self.remembered_group_tools.insert(grp, tid.clone());
                }
                let new_sym = self.engine.active_symbol();
                let new_tf = self.engine.active_timeframe();
                let sym_changed = new_sym != prev_sym
                    || matches!(command_id, "chart:setSymbol" | "tray:openSymbol");
                let tf_changed = new_tf != prev_tf
                    || command_id == "chart:setTimeframe"
                    || (command_id == "chart:setRange"
                        && val
                            .get("timeframeChanged")
                            .and_then(Value::as_bool)
                            .unwrap_or(false));
                let sync_all_visible = matches!(
                    command_id,
                    "workspace:open" | "workspace:newTab" | "workspace:closeTab" | "chart:setLayout"
                );
                if sym_changed || tf_changed || sync_all_visible {
                    self.on_active_instrument_changed(sym_changed, tf_changed, sync_all_visible, cx);
                }
                if command_id == "chart:goTo"
                    && val
                        .get("needsHistoricalFetch")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    && let Some(target_ms) = val.get("targetMs").and_then(Value::as_i64)
                {
                    self.trigger_go_to_historical_fetch(target_ms, cx);
                }
                if command_id == "drawings:lockAll" {
                    self.drawings_locked_all = self.engine.are_all_drawings_locked();
                } else if command_id == "drawings:hideAll" {
                    self.drawings_hidden_all = self.engine.are_drawings_hidden();
                }
                if command_id == "chart:addCompare"
                    && !self.offline_mode
                    && let Some(sym_s) = val.get("symbol").and_then(Value::as_str)
                    && let Ok(cmp_id) = galer_types::InstrumentId::new(sym_s)
                {
                    let tf = self.engine.active_timeframe();
                    self.sync_ticker_hub_symbols();
                    self.trigger_compare_live_sync(cmp_id.clone(), tf, cx);
                    self.trigger_single_symbol_quote_sync(cmp_id, cx);
                }
                if matches!(
                    command_id,
                    "watchlist:config"
                        | "watchlists:create"
                        | "watchlists:delete"
                        | "watchlists:select"
                ) {
                    self.sync_ticker_hub_symbols();
                    if let Some(new_wl_sym) = added_wl_sym {
                        self.trigger_single_symbol_quote_sync(new_wl_sym, cx);
                    }
                }
                match command_id {
                    "markets:refreshQuotes" => self.trigger_multi_market_quotes_sync(cx),
                    "markets:news" => self.trigger_news_sync(cx),
                    "markets:calendar" => self.trigger_calendar_sync(cx),
                    "markets:fundamentals" => self.trigger_fundamentals_sync(cx),
                    _ => {}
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
                            traffic_light_position: if cfg!(target_os = "macos") {
                                Some(gpui::point(px(12.0), px(12.0)))
                            } else {
                                None
                            },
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

    /// Renders a fresh pure-CPU pre-decision chart snapshot PNG (<15ms) tagged with exact
    /// `(symbol, timeframe, last_bar_ms)` for immediate vision grounding on `BgPromptJob` and
    /// `AsyncSwarmJob` launches (eliminating stale prior-turn PNGs).
    pub(crate) fn render_pre_decision_snapshot(&mut self) -> Option<PreDecisionSnapshot> {
        let series = self.engine.active_series().ok()?;
        let last_bar_ms = series.last()?.time_ms;
        let sym = series.instrument.clone();
        let tf_label = series.timeframe.label();
        let plots = self.engine.active_indicator_plots().unwrap_or_default();
        let drawings = self.engine.drawings.for_instrument(&sym);
        let depth = self.engine.liquidity.consolidated_depth(&sym, 12).ok();
        let style = self
            .engine
            .workspace
            .active_cell()
            .map_or(PriceStyle::Candles, |c| c.price_style);
        let scheme = self.engine.workspace.settings.color_scheme;
        let scene = ChartScene {
            width: 1024,
            height: 576,
            scheme,
            style,
            visible_bars: 120,
            series: &series,
            indicators: &plots,
            drawings: &drawings,
            depth: depth.as_ref(),
            show_depth_overlay: self.engine.workspace.settings.show_depth_overlay,
        };
        let out_path = pre_decision_snapshot_path(sym.as_str(), &tf_label, last_bar_ms);
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        let frame = render_chart_cpu(&scene).ok()?;
        frame.write_png(&out_path).ok()?;
        Some(PreDecisionSnapshot {
            path: out_path.to_string_lossy().into_owned(),
            symbol: sym.as_str().to_owned(),
            timeframe: tf_label,
            last_bar_ms,
        })
    }

    fn refresh_pre_decision_snapshot_on_orchestrator(&mut self) -> Option<PreDecisionSnapshot> {
        let snap = self.render_pre_decision_snapshot();
        match snap.as_ref() {
            Some(s) => self.orchestrator.set_pre_decision_snapshot(
                s.path.clone(),
                &s.symbol,
                &s.timeframe,
                s.last_bar_ms,
            ),
            None => self.orchestrator.set_latest_snapshot_path(None),
        }
        snap
    }

    fn attach_pre_decision_snapshot_to_prompt(&mut self, job: &mut BgPromptJob) {
        if let Some(snap) = self.refresh_pre_decision_snapshot_on_orchestrator() {
            let _ = job.set_pre_decision_snapshot(
                snap.path,
                &snap.symbol,
                &snap.timeframe,
                snap.last_bar_ms,
            );
        }
    }

    fn attach_pre_decision_snapshot_to_swarm(&mut self, job: &mut AsyncSwarmJob) {
        if let Some(snap) = self.refresh_pre_decision_snapshot_on_orchestrator() {
            let _ = job.set_pre_decision_snapshot(
                snap.path,
                &snap.symbol,
                &snap.timeframe,
                snap.last_bar_ms,
            );
        }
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
    /// local CLIs execute, fetches fresh live candles first on timeframe switches so quant
    /// analysis never runs on 240 PRNG fake bars, and discards cancelled turns cleanly).
    pub fn send_acp_prompt(&mut self, text: &str, cx: &mut Context<Self>) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let perm = self
            .orchestrator
            .active_thread()
            .map_or(galer_acp::RuntimePermissionMode::ApprovalRequired, |t| {
                t.permission_mode
            });
        // Defect #12: When the prompt requests a timeframe switch (or the requested symbol+TF
        // has not yet been live-synced), fetch fresh live exchange candles off-thread BEFORE
        // running `begin_async_prompt` so quant technicals & TradingAgents never analyze PRNG bars.
        if !self.offline_mode
            && perm != galer_acp::RuntimePermissionMode::PlanOnly
            && !trimmed.starts_with("/cmd ")
            && !trimmed
                .get(..6)
                .is_some_and(|p| p.eq_ignore_ascii_case("/swarm"))
            && let Some(req_tf_str) = galer_acp::detect_requested_timeframe(trimmed)
            && let Ok(target_tf) = Timeframe::parse(req_tf_str)
            && let Some(sym) = self.engine.active_symbol()
        {
            let cur_tf = self.engine.active_timeframe();
            let needs_live_fetch = target_tf != cur_tf
                || !self.engine.has_live_series(&sym, target_tf)
                || !self
                    .live_synced_series
                    .contains(&(sym.as_str().to_owned(), target_tf.seconds));
            if needs_live_fetch {
                let active_tid = self.orchestrator.active_thread_id.clone();
                let turn_id = self.allocate_turn_id(&active_tid);
                if let Some(t) = self.orchestrator.active_thread_mut() {
                    t.status = galer_acp::ThreadStatus::Working;
                }
                self.record_thread_activity(&active_tid);
                self.working_started_at = Some(Instant::now());
                self.shimmer_tick = self.shimmer_tick.wrapping_add(1);
                self.status_banner = format!(
                    "Syncing live {} {} candles before analysis…",
                    sym.symbol_part(),
                    target_tf.label()
                );
                self.chat_pinned_bottom = true;
                self.chat_autoscroll_frames = 4;
                cx.notify();

                let prompt_owned = trimmed.to_owned();
                let sym_bg = sym.clone();
                let tf_label = target_tf.label();
                cx.spawn(async move |weak, cx| {
                    let snap = cx
                        .background_executor()
                        .spawn(async move { fetch_live_instrument_snapshot(&sym_bg, target_tf, 240) })
                        .await;
                    let _ = weak.update(cx, |this, cx| {
                        if this.is_turn_cancelled(&active_tid, turn_id) {
                            this.cancelled_turn_ids.remove(&turn_id);
                            return;
                        }
                        if snap.live {
                            let prev_fills = this.engine.recent_fills.len();
                            let fired = this.engine.ingest_live_snapshot(snap);
                            this.live_synced_series
                                .insert((sym.as_str().to_owned(), target_tf.seconds));
                            if !fired.is_empty()
                                || this.engine.recent_fills.len() > prev_fills
                                || this.engine.take_storage_dirty()
                            {
                                this.flush_storage_async(cx);
                            }
                        }
                        if this.engine.active_timeframe() != target_tf {
                            let _ = this
                                .engine
                                .dispatch("chart:setTimeframe", json!({ "timeframe": tf_label }));
                            if this.live_streaming && !this.offline_mode {
                                this.restart_ws_stream();
                            }
                        }
                        this.dispatch_prepared_acp_prompt(
                            &prompt_owned,
                            Some((active_tid, turn_id)),
                            cx,
                        );
                    });
                })
                .detach();
                return;
            }
        }

        self.dispatch_prepared_acp_prompt(text, None, cx);
    }

    fn dispatch_prepared_acp_prompt(
        &mut self,
        text: &str,
        preallocated_turn: Option<(String, u64)>,
        cx: &mut Context<Self>,
    ) {
        let prev_sym = self.engine.active_symbol();
        let prev_tf = self
            .engine
            .workspace
            .active_cell()
            .map(|c| c.timeframe.seconds);

        let _ = self.refresh_pre_decision_snapshot_on_orchestrator();
        let prep = self.orchestrator.begin_async_prompt(
            &mut self.acp,
            &mut self.engine,
            &self.acp_session_id,
            text,
        );
        self.sync_thread_activity_timestamps();
        let active_tid_now = self.orchestrator.active_thread_id.clone();
        self.record_thread_activity(&active_tid_now);

        let sym_changed_pre = self.engine.active_symbol() != prev_sym;
        let tf_changed_pre = self
            .engine
            .workspace
            .active_cell()
            .map(|c| c.timeframe.seconds)
            != prev_tf;
        if sym_changed_pre {
            self.clear_cached_route_plan();
        }
        if (sym_changed_pre || tf_changed_pre) && !self.offline_mode && self.live_streaming {
            self.restart_ws_stream();
            self.trigger_live_sync(cx);
            if sym_changed_pre {
                self.trigger_news_sync(cx);
            }
        }
        self.chat_pinned_bottom = true;
        self.chat_autoscroll_frames = 6;
        self.flush_storage_async(cx);
        match prep {
            AsyncPromptPrep::Immediate(status) => {
                if let Some((tid, turn_id)) = preallocated_turn
                    && self.active_turn_by_thread.get(&tid) == Some(&turn_id)
                {
                    self.active_turn_by_thread.remove(&tid);
                }
                let any_working = self
                    .orchestrator
                    .threads
                    .iter()
                    .any(|t| t.status == galer_acp::ThreadStatus::Working);
                if !any_working {
                    self.working_started_at = None;
                }
                self.materialize_pending_snapshots();
                self.status_banner = status;
                self.persist_orchestrator();
                self.chat_pinned_bottom = true;
                self.chat_autoscroll_frames = 6;
                cx.notify();
            }
            AsyncPromptPrep::BackgroundSwarm(job) => {
                self.spawn_bg_swarm_job(*job, preallocated_turn, cx);
            }
            AsyncPromptPrep::Background(mut job) => {
                let turn_thread_id = job.thread_id.clone();
                let ui_turn_id = match preallocated_turn {
                    Some((tid, id)) if tid == turn_thread_id => id,
                    _ => self.allocate_turn_id(&turn_thread_id),
                };
                if let Some(prev_handle) = self
                    .active_cancel_handles
                    .insert(turn_thread_id.clone(), job.cancel_handle.clone())
                {
                    prev_handle.cancel();
                }
                self.working_started_at = Some(std::time::Instant::now());
                self.shimmer_tick = self.shimmer_tick.wrapping_add(1);
                self.chat_pinned_bottom = true;
                self.chat_autoscroll_frames = 4;

                // Defect #12 fallback guard: if `begin_async_prompt` flagged synthetic/unsynced
                // candles (e.g., via a quiz action or implicit TF switch), fetch live candles
                // off-thread and refresh `job` BEFORE invoking the BYOS CLI / fallback reply.
                if job.needs_live_sync
                    && !self.offline_mode
                    && let Some(sym) = self.engine.active_symbol()
                {
                    let tf = self.engine.active_timeframe();
                    let cancel_h = job.cancel_handle.clone();
                    let orch_turn_id = job.turn_id;
                    self.status_banner = format!(
                        "Syncing live {} {} candles for {}…",
                        sym.symbol_part(),
                        tf.label(),
                        job.provider.label
                    );
                    cx.notify();
                    let sym_bg = sym.clone();
                    cx.spawn(async move |weak, cx| {
                        let snap = cx
                            .background_executor()
                            .spawn(async move {
                                fetch_live_instrument_snapshot(&sym_bg, tf, 240)
                            })
                            .await;
                        let _ = weak.update(cx, |this, cx| {
                            if cancel_h.is_cancelled()
                                || this.orchestrator.is_turn_cancelled(orch_turn_id)
                                || this.is_turn_cancelled(&turn_thread_id, ui_turn_id)
                            {
                                this.cancelled_turn_ids.remove(&ui_turn_id);
                                return;
                            }
                            if snap.live {
                                let prev_fills = this.engine.recent_fills.len();
                                let fired = this.engine.ingest_live_snapshot(snap);
                                this.live_synced_series
                                    .insert((sym.as_str().to_owned(), tf.seconds));
                                if !fired.is_empty()
                                    || this.engine.recent_fills.len() > prev_fills
                                    || this.engine.take_storage_dirty()
                                {
                                    this.flush_storage_async(cx);
                                }
                                this.orchestrator
                                    .refresh_job_after_live_sync(&mut this.engine, &mut job);
                            }
                            this.spawn_bg_prompt_job(job, ui_turn_id, cx);
                        });
                    })
                    .detach();
                } else {
                    self.spawn_bg_prompt_job(job, ui_turn_id, cx);
                }
            }
        }
    }

    fn spawn_bg_prompt_job(
        &mut self,
        mut job: BgPromptJob,
        ui_turn_id: u64,
        cx: &mut Context<Self>,
    ) {
        self.attach_pre_decision_snapshot_to_prompt(&mut job);
        let turn_thread_id = job.thread_id.clone();
        let orch_turn_id = job.turn_id;
        let cancel_handle = job.cancel_handle.clone();
        self.clear_streaming_turn_state();
        let (stream_tx, stream_rx) = std::sync::mpsc::channel();
        self.active_stream_rx = Some((turn_thread_id.clone(), ui_turn_id, stream_rx));
        self.streaming_status = Some(format!("Running {}…", job.provider.label));
        self.status_banner = format!("Running {}…", job.provider.label);
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    AgentOrchestrator::run_background_prompt_job_streaming(job, stream_tx)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                // Defect #4: Silently discard late completions from stopped/superseded turns
                // so cancelled turns NEVER append text or execute `galer-tools`.
                let was_cancelled = outcome.is_cancelled()
                    || cancel_handle.is_cancelled()
                    || this.orchestrator.is_turn_cancelled(orch_turn_id)
                    || this.is_turn_cancelled(&turn_thread_id, ui_turn_id);
                if this
                    .active_cancel_handles
                    .get(&turn_thread_id)
                    .is_some_and(|h| h.turn_id() == orch_turn_id)
                {
                    this.active_cancel_handles.remove(&turn_thread_id);
                }
                if was_cancelled {
                    this.cancelled_turn_ids.remove(&ui_turn_id);
                    this.clear_streaming_turn_state();
                    return;
                }
                if this.active_turn_by_thread.get(&turn_thread_id) == Some(&ui_turn_id) {
                    this.active_turn_by_thread.remove(&turn_thread_id);
                }
                this.clear_streaming_turn_state();
                let (status, sym_changed) = this
                    .orchestrator
                    .finish_async_prompt_with_engine(&mut this.engine, outcome);
                this.record_thread_activity(&turn_thread_id);
                this.sync_thread_activity_timestamps();
                let any_still_working = this
                    .orchestrator
                    .threads
                    .iter()
                    .any(|t| t.status == galer_acp::ThreadStatus::Working);
                if !any_still_working {
                    this.working_started_at = None;
                }
                this.materialize_pending_snapshots();
                this.status_banner = status;
                this.flush_storage_async(cx);
                this.persist_orchestrator();
                if this.chat_pinned_bottom {
                    this.chat_autoscroll_frames = 6;
                }
                if sym_changed {
                    this.clear_cached_route_plan();
                    if !this.offline_mode && this.live_streaming {
                        this.restart_ws_stream();
                        this.trigger_live_sync(cx);
                        this.trigger_news_sync(cx);
                    }
                }
                // Auto-drain next queued prompt on the active thread if one was queued while working
                let next_queued = if this.orchestrator.active_thread_id == turn_thread_id {
                    this.orchestrator.active_thread_mut().and_then(|t| {
                        if t.status != galer_acp::ThreadStatus::Working
                            && !t.queued_prompts.is_empty()
                        {
                            Some(t.queued_prompts.remove(0))
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                if let Some(next_prompt) = next_queued {
                    this.persist_orchestrator();
                    this.send_acp_prompt(&next_prompt, cx);
                    return;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Launches a 4-worker parallel `TradingAgents` swarm 100% asynchronously off the GPUI UI
    /// thread with immediate working shimmer, live streamed specialist progress, and working Stop
    /// (`■`) cancellation. Used by `+ Swarm`, `InputTarget::SwarmGoal`, and Workflows `Run swarm`.
    pub(crate) fn launch_async_swarm(&mut self, goal: &str, cx: &mut Context<Self>) {
        let _ = self.refresh_pre_decision_snapshot_on_orchestrator();
        let job = self.orchestrator.begin_async_swarm(
            &mut self.acp,
            &mut self.engine,
            &self.acp_session_id,
            goal,
        );
        self.sync_thread_activity_timestamps();
        let active_tid_now = self.orchestrator.active_thread_id.clone();
        self.record_thread_activity(&active_tid_now);
        self.chat_pinned_bottom = true;
        self.chat_autoscroll_frames = 6;
        self.flush_storage_async(cx);
        self.spawn_bg_swarm_job(job, None, cx);
    }

    fn spawn_bg_swarm_job(
        &mut self,
        mut job: AsyncSwarmJob,
        preallocated_turn: Option<(String, u64)>,
        cx: &mut Context<Self>,
    ) {
        self.attach_pre_decision_snapshot_to_swarm(&mut job);
        let turn_thread_id = job.thread_id.clone();
        let orch_turn_id = job.turn_id;
        let cancel_handle = job.cancel_handle.clone();
        let sym_short = job.symbol_short.clone();
        let ui_turn_id = match preallocated_turn {
            Some((tid, id)) if tid == turn_thread_id => id,
            _ => self.allocate_turn_id(&turn_thread_id),
        };
        if let Some(prev_handle) = self
            .active_cancel_handles
            .insert(turn_thread_id.clone(), cancel_handle.clone())
        {
            prev_handle.cancel();
        }
        self.working_started_at = Some(std::time::Instant::now());
        self.shimmer_tick = self.shimmer_tick.wrapping_add(1);
        self.chat_pinned_bottom = true;
        self.chat_autoscroll_frames = 6;
        self.clear_streaming_turn_state();
        let (stream_tx, stream_rx) = std::sync::mpsc::channel();
        self.active_stream_rx = Some((turn_thread_id.clone(), ui_turn_id, stream_rx));
        let start_status = format!("Running 4 TradingAgents specialists on {sym_short}…");
        self.streaming_status = Some(start_status.clone());
        self.status_banner = start_status;
        self.persist_orchestrator();
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    AgentOrchestrator::run_background_swarm_job_streaming(job, stream_tx)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let was_cancelled = outcome.is_cancelled()
                    || cancel_handle.is_cancelled()
                    || this.orchestrator.is_turn_cancelled(orch_turn_id)
                    || this.is_turn_cancelled(&turn_thread_id, ui_turn_id);
                if this
                    .active_cancel_handles
                    .get(&turn_thread_id)
                    .is_some_and(|h| h.turn_id() == orch_turn_id)
                {
                    this.active_cancel_handles.remove(&turn_thread_id);
                }
                if was_cancelled {
                    this.cancelled_turn_ids.remove(&ui_turn_id);
                    this.clear_streaming_turn_state();
                    let _ = this
                        .orchestrator
                        .finish_async_swarm_with_engine(&mut this.engine, outcome);
                    let any_still_working = this
                        .orchestrator
                        .threads
                        .iter()
                        .any(|t| t.status == galer_acp::ThreadStatus::Working);
                    if !any_still_working {
                        this.working_started_at = None;
                    }
                    cx.notify();
                    return;
                }
                if this.active_turn_by_thread.get(&turn_thread_id) == Some(&ui_turn_id) {
                    this.active_turn_by_thread.remove(&turn_thread_id);
                }
                this.clear_streaming_turn_state();
                let status = this
                    .orchestrator
                    .finish_async_swarm_with_engine(&mut this.engine, outcome);
                if let Some(first_run) = this.orchestrator.runs.first() {
                    this.selected_workflow_run_id = first_run.run_id.clone();
                }
                this.record_thread_activity(&turn_thread_id);
                this.sync_thread_activity_timestamps();
                let any_still_working = this
                    .orchestrator
                    .threads
                    .iter()
                    .any(|t| t.status == galer_acp::ThreadStatus::Working);
                if !any_still_working {
                    this.working_started_at = None;
                }
                this.materialize_pending_snapshots();
                this.status_banner = status;
                this.flush_storage_async(cx);
                this.persist_orchestrator();
                if this.chat_pinned_bottom {
                    this.chat_autoscroll_frames = 6;
                }
                // Auto-drain next queued prompt on the active thread if one was queued while working
                let next_queued = if this.orchestrator.active_thread_id == turn_thread_id {
                    this.orchestrator.active_thread_mut().and_then(|t| {
                        if t.status != galer_acp::ThreadStatus::Working
                            && !t.queued_prompts.is_empty()
                        {
                            Some(t.queued_prompts.remove(0))
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                if let Some(next_prompt) = next_queued {
                    this.persist_orchestrator();
                    this.send_acp_prompt(&next_prompt, cx);
                    return;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Detects external MCP clients (`Claude Code`, `Codex`, `Cursor`) off-thread so opening
    /// Provider Settings or clicking `Detect` never scans PATH/disk synchronously on the UI thread.
    pub(crate) fn refresh_mcp_clients_async(
        &mut self,
        notify_banner: bool,
        cx: &mut Context<Self>,
    ) {
        if notify_banner {
            self.status_banner = "Scanning local MCP client configs…".to_owned();
            cx.notify();
        }
        cx.spawn(async move |weak, cx| {
            let clients = cx
                .background_executor()
                .spawn(async move { detect_mcp_clients() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.mcp_clients_cache = clients;
                if notify_banner {
                    this.status_banner = "Refreshed MCP client detection".to_owned();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Toggles and loads an MCP client install preview snippet off-thread.
    pub(crate) fn preview_mcp_client_async(
        &mut self,
        client: McpClientKind,
        cx: &mut Context<Self>,
    ) {
        if self.mcp_preview_client == Some(client) {
            self.mcp_preview_client = None;
            self.mcp_preview_data = None;
            cx.notify();
            return;
        }
        self.mcp_preview_client = Some(client);
        self.mcp_preview_data = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let preview = cx
                .background_executor()
                .spawn(async move { preview_mcp_install(client) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.mcp_preview_client == Some(client) {
                    this.mcp_preview_data = Some(preview);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Installs `galer-cli mcp` into `client`'s config file off-thread and refreshes the MCP cache.
    pub(crate) fn install_mcp_client_async(
        &mut self,
        client: McpClientKind,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.status_banner = format!("Installing GALER MCP into {label}…");
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match install_mcp_config(client) {
                        Ok(updated) => {
                            let clients = detect_mcp_clients();
                            let preview = preview_mcp_install(client);
                            Ok((updated, clients, preview))
                        }
                        Err(err) => Err(err.to_string()),
                    }
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok((updated, clients, preview)) => {
                        this.mcp_clients_cache = clients;
                        if this.mcp_preview_client == Some(client) {
                            this.mcp_preview_data = Some(preview);
                        }
                        this.status_banner = format!(
                            "Installed GALER MCP into {label} ({})",
                            updated.config_path
                        );
                    }
                    Err(err) => {
                        this.status_banner = format!("MCP install for {label} failed: {err}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Launches a provider's interactive CLI OAuth sign-in flow off-thread so spawning `cmd.exe`
    /// never hitches the GPUI main UI thread.
    pub(crate) fn launch_provider_signin_async(
        &mut self,
        prov: galer_acp::ProviderInstance,
        cx: &mut Context<Self>,
    ) {
        self.status_banner = format!("Launching {} sign-in…", prov.label);
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { galer_acp::launch_provider_signin(&prov) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.status_banner = match outcome {
                    Ok(msg) => msg,
                    Err(e) => e,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens an external HTTP(S) URL in the default browser off-thread (using `CREATE_NO_WINDOW`
    /// on Windows, `open` on macOS, and `xdg-open` on Linux) so links never block the UI thread.
    pub(crate) fn open_external_url_async(&mut self, url: String, cx: &mut Context<Self>) {
        let trimmed = url.trim().to_owned();
        let valid_scheme = trimmed.starts_with("https://") || trimmed.starts_with("http://");
        let has_unsafe = trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '"' | '\'' | '`' | '|' | ';' | '<' | '>')
        });
        if !valid_scheme || has_unsafe {
            self.status_banner = "Blocked invalid external URL".to_owned();
            cx.notify();
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(trimmed.clone()));
        self.status_banner = format!("Opened URL: {trimmed}");
        cx.notify();
        cx.background_executor()
            .spawn(async move {
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    let mut cmd = std::process::Command::new("rundll32");
                    cmd.args(["url.dll,FileProtocolHandler", &trimmed])
                        .creation_flags(0x0800_0000);
                    let _ = cmd.spawn();
                }
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open").arg(&trimmed).spawn();
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    let _ = std::process::Command::new("xdg-open").arg(&trimmed).spawn();
                }
                #[cfg(not(any(target_os = "windows", unix)))]
                {
                    let _ = trimmed;
                }
            })
            .detach();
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
        let existing_providers = self.orchestrator.providers.clone();
        cx.spawn(async move |weak, cx| {
            let (discovered, results): (
                Vec<galer_acp::ProviderInstance>,
                Vec<galer_acp::LiveProviderAuthProbe>,
            ) = cx
                .background_executor()
                .spawn(async move {
                    let discovered = discover_provider_instances();
                    let mut to_probe: Vec<galer_acp::ProviderInstance> = Vec::new();
                    let mut seen_ids: BTreeSet<String> = BTreeSet::new();
                    for existing in &existing_providers {
                        let mut merged = existing.clone();
                        if let Some(fresh) = discovered.iter().find(|d| d.id == existing.id)
                            && merged.binary_path_override.is_none()
                        {
                            merged.resolved_path = fresh.resolved_path.clone();
                        }
                        if merged.effective_binary().is_some()
                            && seen_ids.insert(merged.id.clone())
                        {
                            to_probe.push(merged);
                        }
                    }
                    for fresh in &discovered {
                        if fresh.resolved_path.is_some() && seen_ids.insert(fresh.id.clone()) {
                            to_probe.push(fresh.clone());
                        }
                    }
                    let mut handles = Vec::new();
                    for p in to_probe {
                        handles.push(std::thread::spawn(move || {
                            galer_acp::probe_provider_auth_live(&p)
                        }));
                    }
                    let probes = handles
                        .into_iter()
                        .filter_map(|h| h.join().ok())
                        .collect();
                    (discovered, probes)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.orchestrator.apply_discovered_local_providers(discovered);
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

    fn collect_cell_paint_data(
        &mut self,
        cell_idx: usize,
    ) -> (
        CanvasPaintData,
        Vec<SubpaneSpec>,
        BTreeMap<String, DrawingStyle>,
        Vec<IndicatorCloud>,
    ) {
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
        let mut indicator_clouds: Vec<IndicatorCloud> = Vec::new();
        let mut subpanes: Vec<SubpaneSpec> = Vec::new();
        if let Some(ref s) = series {
            let last_b = s.last();
            let params_hash = self.indicator_params_hash(&indicators);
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
                params_hash,
            };
            let mut cache = self.indicator_cache.borrow_mut();
            let hit = cache.get(&cell_idx).is_some_and(|c| c.key == cache_key);
            if !hit {
                let mut cached_overlays = Vec::new();
                let mut cached_raw_overlays = Vec::new();
                let mut cached_oscs = Vec::new();
                for slug in &indicators {
                    if hidden_inds.iter().any(|h| h == slug) {
                        continue;
                    }
                    let is_bounded_slug =
                        matches!(slug.as_str(), "rsi-14" | "stoch-rsi" | "mfi-14" | "adx-14");
                    let eval_plots = if let Some(custom_p) = self.indicator_params_map.get(slug) {
                        galer_indicators::evaluate_with_params(s, slug, custom_p)
                    } else {
                        galer_indicators::evaluate_slug(s, slug)
                    };
                    for plot in eval_plots {
                        if plot.overlay {
                            cached_overlays.push((plot.color_hex, plot.values.clone()));
                            cached_raw_overlays.push(plot);
                        } else {
                            let is_hist = plot.name.to_lowercase().contains("hist");
                            cached_oscs.push(CachedOscLine {
                                slug: slug.clone(),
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
                        raw_overlay_plots: cached_raw_overlays,
                        osc_lines: cached_oscs,
                    },
                );
            }
            if let Some(entry) = cache.get(&cell_idx) {
                for (color_hex, vals) in &entry.overlay_lines {
                    let slice = vals.get(start_idx..end_idx).unwrap_or(vals).to_vec();
                    indicator_lines.push((*color_hex, slice));
                }
                indicator_clouds =
                    extract_indicator_clouds(&entry.raw_overlay_plots, start_idx, end_idx);
                // Group oscillator lines by indicator slug so RSI, MACD, ATR stack independently!
                let mut slug_order: Vec<String> = Vec::new();
                let mut grouped: BTreeMap<String, (bool, Vec<OscillatorLine>)> = BTreeMap::new();
                for osc in &entry.osc_lines {
                    if !slug_order.iter().any(|k| k == &osc.slug) {
                        slug_order.push(osc.slug.clone());
                    }
                    let slice = osc
                        .values
                        .get(start_idx..end_idx)
                        .unwrap_or(&osc.values)
                        .to_vec();
                    let slot = grouped
                        .entry(osc.slug.clone())
                        .or_insert_with(|| (osc.bounded_0_100, Vec::new()));
                    if !osc.bounded_0_100 {
                        slot.0 = false;
                    }
                    slot.1.push(OscillatorLine {
                        name: osc.name.clone(),
                        color_hex: osc.color_hex,
                        values: slice,
                        histogram: osc.histogram,
                    });
                }
                for slug in slug_order {
                    if let Some((bounded, lines)) = grouped.remove(&slug)
                        && !lines.is_empty()
                    {
                        subpanes.push(SubpaneSpec::from_oscillator(
                            slug.clone(),
                            slug.to_uppercase(),
                            lines,
                            bounded,
                            palette,
                        ));
                    }
                }
            }
            drop(cache);
            // Render custom Pine Script v6 `plot(...)` lines from the latest strategy run on matching symbol/TF.
            if let Some(bt) = &self.engine.last_backtest
                && bt.symbol == sym
                && bt.timeframe == tf
                && !bt.plots.is_empty()
            {
                let mut pine_osc_lines = Vec::new();
                let mut pine_bounded = true;
                for plot in &bt.plots {
                    let slice = plot
                        .values
                        .get(start_idx..end_idx)
                        .unwrap_or(&plot.values)
                        .to_vec();
                    if plot.overlay {
                        indicator_lines.push((plot.color_hex, slice));
                    } else {
                        if !plot.name.to_uppercase().contains("RSI") {
                            pine_bounded = false;
                        }
                        let is_hist = plot.name.to_lowercase().contains("hist");
                        pine_osc_lines.push(OscillatorLine {
                            name: plot.name.clone(),
                            color_hex: plot.color_hex,
                            values: slice,
                            histogram: is_hist,
                        });
                    }
                }
                if !pine_osc_lines.is_empty() {
                    subpanes.push(SubpaneSpec::from_oscillator(
                        "pine-plot",
                        bt.script_title.clone(),
                        pine_osc_lines,
                        pine_bounded,
                        palette,
                    ));
                }
            }
        }

        let drawing_objs = self.engine.visible_drawings_for_instrument(&sym);
        let drawing_prices: Vec<(u32, f64)> = drawing_objs
            .iter()
            .filter_map(|d| d.points.first().map(|pt| (d.color_hex, pt.price)))
            .collect();
        let mut drawing_styles: BTreeMap<String, DrawingStyle> = BTreeMap::new();
        let drawings: Vec<CanvasDrawing> = drawing_objs
            .iter()
            .map(|d| {
                drawing_styles.insert(d.id.clone(), d.style);
                CanvasDrawing {
                    id: d.id.clone(),
                    kind: d.kind,
                    points: d.points.clone(),
                    color_hex: d.color_hex,
                    label: d.label.clone(),
                    locked: d.locked,
                }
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
        let crosshair_norm = self
            .hover_state
            .and_then(|(h_cell, rx, ry)| (h_cell == cell_idx).then_some((rx, ry)));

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
            subpanes,
            drawing_styles,
            indicator_clouds,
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
            .pl(px(if cfg!(target_os = "macos") { 76.0 } else { 12.0 }))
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
            .child({
                let quant_bg = if quant_open {
                    pal.selected_bg
                } else {
                    pal.surface_elev
                };
                let quant_border = if quant_open {
                    pal.quant_text
                } else {
                    pal.border
                };
                motion::interactive_outlined(
                    div()
                        .id("hdr-quant-toggle")
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(quant_bg))
                        .border_1()
                        .border_color(to_gpui_rgba(quant_border))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .cursor_pointer()
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                            this.dispatch_command(
                                "quant:toggle",
                                json!({ "open": !quant_open }),
                                cx,
                            );
                        }))
                        .child(icon(
                            IconKind::Sparkle,
                            12.0,
                            to_gpui_rgba(if quant_open { pal.quant_text } else { pal.fg_soft }),
                        ))
                        .child("Quant"),
                    quant_bg,
                    quant_border,
                    pal,
                )
            })
            // Calm T3-style Workflows trigger with quiet breathing dot indicator (zero loud borders)
            .child({
                let wf_open = self.active_popover == Some(PopoverKind::WorkflowsModal);
                let wf_bg = if wf_open { pal.surface_elev } else { pal.bg };
                let counts = self.orchestrator.counts();
                let mut btn = motion::interactive_pill(
                    div()
                        .id("hdr-workflows-toggle")
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(wf_bg))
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
                        .child("Workflows"),
                    wf_bg,
                    pal,
                );
                if counts.needs_you > 0 {
                    btn = btn.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .ml(px(2.0))
                            .child(motion::pulsing_dot(
                                "hdr-wf-pulse",
                                6.0,
                                Rgba8::rgb(234, 179, 8),
                            ))
                            .child(
                                div()
                                    .font_family(MONO_FONT)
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

        // Workspace tabs cleanly integrated into header bar (right-click context menu + Zed group hover-reveal close)
        for (idx, tab) in tabs.into_iter().enumerate() {
            let is_active = tab.id == active_id;
            let open_id = tab.id.clone();
            let close_id = tab.id.clone();
            let ctx_id = tab.id.clone();
            let tab_group = SharedString::from(format!("ws-tab-{idx}"));
            let tab_bg = if is_active { pal.surface_elev } else { pal.bg };
            let tab_border = if is_active { pal.border } else { pal.bg };
            let close_btn = motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("tab-x-{idx}")))
                    .w(px(16.0))
                    .h(px(16.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!is_active, |el| {
                        el.invisible()
                            .group_hover(tab_group.clone(), |s| s.visible())
                    })
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_command(
                            "workspace:closeTab",
                            json!({ "workspaceId": close_id }),
                            cx,
                        );
                    }))
                    .child(icon(IconKind::Close, 10.0, to_gpui_rgba(pal.fg_muted))),
                Rgba8::rgba(0, 0, 0, 0),
                pal,
            );
            bar = bar.child(motion::interactive_outlined(
                div()
                    .id(SharedString::from(format!("tab-{idx}")))
                    .group(tab_group)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(24.0))
                    .pl(px(8.0))
                    .pr(px(5.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(tab_bg))
                    .border_1()
                    .border_color(to_gpui_rgba(tab_border))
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
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.context_menu = Some(ContextMenuState::WorkspaceTab {
                                x: f32::from(ev.position.x),
                                y: f32::from(ev.position.y) + 8.0,
                                tab_id: ctx_id.clone(),
                            });
                            cx.notify();
                        }),
                    )
                    .child(tab.title)
                    .child(close_btn),
                tab_bg,
                tab_border,
                pal,
            ));
        }

        let live = self.live_streaming;
        let tray_open = self.active_popover == Some(PopoverKind::TrayPopover);
        let tray_bg = if tray_open { pal.surface_elev } else { pal.bg };
        let palette_open = self.active_popover == Some(PopoverKind::CommandPalette);
        let palette_bg = if palette_open { pal.surface_elev } else { pal.bg };
        bar.child(motion::interactive_pill(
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
            pal.bg,
            pal,
        ))
        .child(
            div()
                .id("hdr-drag-spacer")
                .flex_1()
                .h_full()
                .window_control_area(gpui::WindowControlArea::Drag),
        )
        // Right header actions (BYOS ACP indicator replaces Sign in / Sign up!)
        .child({
            let active_sym_hdr = self.engine.active_symbol();
            let active_is_crypto = active_sym_hdr
                .as_ref()
                .is_none_or(is_crypto_instrument);
            let ws_stats = self.ws_stream.as_ref().map(LiveStreamHandle::stats);
            let active_session = self
                .ws_stream
                .as_ref()
                .filter(|h| {
                    let st = h.stats();
                    st.connected && st.total_messages > 0
                })
                .map(LiveStreamHandle::session)
                .or_else(|| {
                    active_sym_hdr
                        .as_ref()
                        .and_then(|s| self.engine.live_quote(s.as_str()))
                        .map(|q| q.session)
                });
            let (badge_tone, live_lbl) = compute_live_badge(
                live,
                self.offline_mode,
                self.engine.feed_status(),
                ws_stats,
                &self.engine.live_feed_source,
                active_is_crypto,
                active_session,
            );
            let badge_col = match badge_tone {
                LiveBadgeTone::Live => pal.up,
                LiveBadgeTone::Reconnecting | LiveBadgeTone::Simulated => pal.flare_warm,
                LiveBadgeTone::Paused => pal.fg_muted,
            };
            let status_dot = if matches!(badge_tone, LiveBadgeTone::Live | LiveBadgeTone::Reconnecting) {
                motion::pulsing_dot("hdr-live-pulse", 6.0, badge_col).into_any_element()
            } else {
                div()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(99.0))
                    .flex_shrink_0()
                    .bg(to_gpui_rgba(badge_col))
                    .into_any_element()
            };
            motion::interactive_pill(
                div()
                    .id("hdr-live")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .text_size(px(11.0))
                    .font_family(MONO_FONT)
                    .text_color(to_gpui_rgba(badge_col))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.set_live_streaming(!this.live_streaming, cx);
                    }))
                    .child(status_dot)
                    .child(live_lbl),
                pal.bg,
                pal,
            )
        })
        .child(motion::interactive_pill(
            div()
                .id("hdr-tray")
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(tray_bg))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(if tray_open {
                    pal.fg_bright
                } else {
                    pal.fg_muted
                }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::TrayPopover, None, cx);
                }))
                .child("Tray"),
            tray_bg,
            pal,
        ))
        .child(motion::interactive_pill(
            div()
                .id("hdr-palette")
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(palette_bg))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(if palette_open {
                    pal.fg_bright
                } else {
                    pal.fg_muted
                }))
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
            palette_bg,
            pal,
        ))
        .child(motion::interactive_icon_btn(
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
            false,
            pal,
        ))
        // Bright white pill matching Vela's Sign-in button geometry, repurposed for BYO-Subscription ACP!
        .child(motion::interactive_primary_btn(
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
            pal.fg_bright,
        ))
        // Compact T3-style GitHub Auto-Update pill (shown ONLY when Available/Downloading/ReadyToInstall)
        .children({
            let pill_spec: Option<(String, Rgba8, Rgba8)> = match &self.update_status {
                UpdateStatus::Available(rel)
                    if self.update_dismissed_version.as_deref()
                        != Some(rel.latest_version.as_str()) =>
                {
                    Some((
                        format!("↑ v{}", rel.latest_version),
                        Rgba8::rgba(59, 130, 246, 36),
                        Rgba8::rgb(125, 185, 255),
                    ))
                }
                UpdateStatus::Downloading {
                    downloaded_bytes,
                    total_bytes,
                    ..
                } => {
                    let lbl = match total_bytes {
                        Some(tot) if *tot > 0 => {
                            let pct = ((*downloaded_bytes as f64) / (*tot as f64) * 100.0)
                                .clamp(0.0, 100.0);
                            format!("↓ {pct:.0}%")
                        }
                        _ => format!("↓ {:.1}MB", (*downloaded_bytes as f64) / 1_048_576.0),
                    };
                    Some((
                        lbl,
                        Rgba8::rgba(59, 130, 246, 36),
                        Rgba8::rgb(147, 197, 253),
                    ))
                }
                UpdateStatus::ReadyToInstall { latest_version, .. } => Some((
                    format!("↻ Install v{latest_version}"),
                    Rgba8::rgba(16, 185, 129, 44),
                    Rgba8::rgb(52, 211, 153),
                )),
                _ => None,
            };
            pill_spec.map(|(lbl, bg_c, fg_c)| {
                let pill = motion::interactive_outlined(
                    div()
                        .id("hdr-update-pill")
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(bg_c))
                        .border_1()
                        .border_color(to_gpui_rgba(fg_c))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .font_family(MONO_FONT)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(fg_c))
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_popover(PopoverKind::UpdatePopover, None, cx);
                            }),
                        )
                        .child(lbl),
                    bg_c,
                    fg_c,
                    pal,
                );
                motion::animate_enter_y("hdr-update-enter", -4.0, Duration::from_millis(150), pill)
            })
        })
        .when(!cfg!(target_os = "macos"), |el| {
            let win_active = motion::active_tint(pal.bg, pal);
            let close_active = motion::accent_active(Rgba8::from_hex(0xE5484D));
            el.child(div().w(px(1.0)).h(px(14.0)).bg(to_gpui_rgba(pal.border_faint)))
                // Native top-right window controls (Minimize, Maximize, Close — Windows/Linux)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(motion::tactile_active(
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
                            win_active,
                        ))
                        .child(motion::tactile_active(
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
                            win_active,
                        ))
                        .child(motion::tactile_active(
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
                            close_active,
                        )),
                )
        })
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

        let sym_bg = if self.active_popover == Some(PopoverKind::SymbolSearch) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let cmp_bg = if self.active_popover == Some(PopoverKind::CompareSymbol) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let tf_menu_bg = if self.active_popover == Some(PopoverKind::TimeframeMenu) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let style_bg = if self.active_popover == Some(PopoverKind::ChartStyleMenu) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let layout_bg = if self.active_popover == Some(PopoverKind::LayoutMenu) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let ind_bg = if self.active_popover == Some(PopoverKind::IndicatorsModal) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let fav_ind_bg = if self.active_popover == Some(PopoverKind::FavoriteIndicatorsMenu) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let tpl_bg = if self.active_popover == Some(PopoverKind::IndicatorTemplatesMenu) {
            pal.surface_elev
        } else {
            pal.bg
        };
        let ws_bg = if self.active_popover == Some(PopoverKind::WorkspacesMenu) {
            pal.surface_elev
        } else {
            pal.bg
        };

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
            .child(motion::interactive_pill(
                div()
                    .id("tb-symbol-search")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(sym_bg))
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
                sym_bg,
                pal,
            ))
            // 2. Compare / add symbol (`PlusCircle`) -> CompareSymbol modal
            .child(motion::interactive_pill(
                div()
                    .id("tb-compare")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(cmp_bg))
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
                cmp_bg,
                pal,
            ))
            .child(sep());

        // 3. Pinned Timeframes inline + Custom Timeframe dropdown (`▾`)
        for tf in pinned_tfs {
            let lbl = tf.label();
            let lbl_c = lbl.clone();
            let selected = tf == active_tf;
            let tf_bg = if selected { pal.surface_elev } else { pal.bg };
            bar = bar.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("tb-tf-{lbl}")))
                    .flex()
                    .items_center()
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(tf_bg))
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
                tf_bg,
                pal,
            ));
        }

        bar.child(motion::interactive_pill(
            div()
                .id("tb-tf-menu")
                .flex()
                .items_center()
                .gap(px(3.0))
                .h(px(26.0))
                .px(px(5.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(tf_menu_bg))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(
                        PopoverKind::TimeframeMenu,
                        Some(InputTarget::CustomTimeframe),
                        cx,
                    );
                }))
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
            tf_menu_bg,
            pal,
        ))
        .child(sep())
        .child(motion::interactive_pill(
            // 4. Price style dropdown (all 12 Vela chart styles)
            div()
                .id("tb-style")
                .flex()
                .items_center()
                .gap(px(5.0))
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(style_bg))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::ChartStyleMenu, None, cx);
                }))
                .child(icon(IconKind::Candles, 15.0, to_gpui_rgba(pal.fg_bright)))
                .child(active_style.label())
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
            style_bg,
            pal,
        ))
        .child(sep())
        .child(motion::interactive_pill(
            // 5. Layout grid + 6 Sync switches popover
            div()
                .id("tb-layout")
                .flex()
                .items_center()
                .gap(px(5.0))
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(layout_bg))
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::LayoutMenu, None, cx);
                }))
                .child(icon(IconKind::LayoutGrid, 14.0, to_gpui_rgba(pal.fg_soft)))
                .child(active_layout.id())
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
            layout_bg,
            pal,
        ))
        .child(sep())
        .child(motion::interactive_pill(
            // 6. Indicators Library modal
            div()
                .id("tb-indicators")
                .flex()
                .items_center()
                .gap(px(4.0))
                .h(px(26.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(ind_bg))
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
            ind_bg,
            pal,
        ))
        .child(motion::interactive_pill(
            // Favorite indicators quick dropdown
            div()
                .id("tb-fav-indicators")
                .w(px(20.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(fav_ind_bg))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::FavoriteIndicatorsMenu, None, cx);
                }))
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
            fav_ind_bg,
            pal,
        ))
        .child(motion::interactive_pill(
            // Bookmark / saved indicator templates dropdown
            div()
                .id("tb-bookmark")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(tpl_bg))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::IndicatorTemplatesMenu, None, cx);
                }))
                .child(icon(IconKind::Bookmark, 14.0, to_gpui_rgba(pal.fg_muted))),
            tpl_bg,
            pal,
        ))
        .child(motion::interactive_icon_btn(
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
            replay_active,
            pal,
        ))
        .child(sep())
        .child(motion::interactive_icon_btn(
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
            false,
            pal,
        ))
        .child(motion::interactive_icon_btn(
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
            false,
            pal,
        ))
        .child(motion::interactive_pill(
            // Workspaces popover
            div()
                .id("tb-monitor")
                .flex()
                .items_center()
                .gap(px(3.0))
                .h(px(26.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(ws_bg))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_popover(PopoverKind::WorkspacesMenu, None, cx);
                }))
                .child(icon(IconKind::Monitor, 14.0, to_gpui_rgba(pal.fg_muted)))
                .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted))),
            ws_bg,
            pal,
        ))
        .child(motion::interactive_icon_btn(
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
            false,
            pal,
        ))
        .child(div().flex_1())
        // 9. Right-aligned `+ Trade` primary button matching `.lux-broker-button`
        .child(motion::interactive_primary_btn(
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
            pal.surface_elev,
        ))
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

        let target_w = if collapsed { 24.0 } else { 48.0 };
        let rail_shell = div()
            .id("left-drawing-rail")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .h_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .bg(to_gpui_rgba(pal.bg))
            .border_r_1()
            .border_color(to_gpui_rgba(pal.chrome_line));

        if collapsed {
            let expand_btn = motion::interactive_icon_btn(
                div()
                    .id("dtb-expand")
                    .w(px(20.0))
                    .h(px(26.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.dispatch_command("drawings:toggleRail", json!({}), cx);
                    }))
                    .child(icon(IconKind::ExpandRight, 14.0, to_gpui_rgba(pal.fg_muted))),
                false,
                pal,
            );
            let rail = rail_shell.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_end()
                    .w_full()
                    .flex_1()
                    .pb(px(10.0))
                    .child(expand_btn),
            );
            return motion::spring_width_container(
                "left-drawing-rail-spring",
                target_w,
                target_w,
                rail,
            );
        }

        let ptr_active = armed.is_none() && mode.is_none();
        let mut rail_inner = div()
            .id("left-drawing-rail-scroll")
            .flex()
            .flex_col()
            .items_center()
            .w(px(48.0))
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .py(px(7.0))
            .gap(px(4.0))
            .child(motion::interactive_icon_btn(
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
                ptr_active,
                pal,
            ));

        let catalog = drawing_catalog();
        let groups: [&str; 7] = [
            "Lines",
            "Fibonacci",
            "Patterns",
            "Measurements",
            "Shapes",
            "Text",
            "Icons",
        ];
        let more_active = motion::active_tint(pal.bg, pal);

        for group_name in groups {
            let group_armed_id = armed.as_deref().and_then(|aid| {
                catalog
                    .iter()
                    .find(|s| s.id == aid && s.group == group_name)
                    .map(|s| s.id.clone())
            });
            let is_armed = group_armed_id.is_some();
            let arm_tid =
                group_armed_id.unwrap_or_else(|| self.remembered_tool_for_group(group_name));
            let flyout_open = self.active_popover
                == Some(PopoverKind::DrawingGroupFlyout(group_name.to_owned()));
            let grp_owned = group_name.to_owned();
            let grp_owned_parent = group_name.to_owned();
            let display_ik = drawing_tool_icon(&arm_tid);
            let grp_bg = if is_armed {
                pal.fg_bright
            } else if flyout_open {
                pal.surface_elev
            } else {
                pal.bg
            };
            // Inactive parent arms its remembered child tool; clicking an already-active
            // parent toggles its child tools flyout anchored right beside this row.
            let parent_el = div()
                .id(SharedString::from(format!("tool-grp-{group_name}")))
                .w(px(29.0))
                .h(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(to_gpui_rgba(grp_bg))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let anchor_y = (f32::from(ev.position.y) - 14.0).clamp(78.0, 340.0);
                        if is_armed {
                            this.drawing_flyout_anchor_y = Some(anchor_y);
                            this.open_popover(
                                PopoverKind::DrawingGroupFlyout(grp_owned_parent.clone()),
                                Some(InputTarget::DrawingFlyoutSearch),
                                cx,
                            );
                        } else {
                            if matches!(
                                this.active_popover,
                                Some(PopoverKind::DrawingGroupFlyout(_))
                            ) {
                                this.active_popover = None;
                                this.drawing_flyout_anchor_y = None;
                                this.focused_input = None;
                                this.inputs.clear(InputTarget::DrawingFlyoutSearch);
                            }
                            this.pending_drawing = None;
                            this.pending_brush = None;
                            this.pending_multi_points = None;
                            this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                            this.dispatch_command("chart:setTool", json!({ "type": arm_tid }), cx);
                        }
                    }),
                )
                .child(icon(
                    display_ik,
                    15.0,
                    to_gpui_rgba(if is_armed { pal.bg } else { pal.fg_muted }),
                ));
            let parent_btn = if is_armed {
                motion::interactive_icon_btn(parent_el, true, pal)
            } else {
                motion::interactive_pill(parent_el, grp_bg, pal)
            };

            rail_inner = rail_inner.child(
                div()
                    .flex()
                    .items_center()
                    .w(px(44.0))
                    .h(px(28.0))
                    .pl(px(4.0))
                    .gap(px(1.0))
                    .child(parent_btn)
                    .child(motion::tactile_active(
                        // Right-side `›` flyout opener anchored directly beside this parent row
                        div()
                            .id(SharedString::from(format!("tool-more-{group_name}")))
                            .w(px(10.0))
                            .h(px(26.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgba(if flyout_open {
                                pal.fg_bright
                            } else if is_armed {
                                pal.fg_soft
                            } else {
                                pal.fg_muted
                            }))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(pal.surface_elev))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    let anchor_y =
                                        (f32::from(ev.position.y) - 14.0).clamp(78.0, 340.0);
                                    this.drawing_flyout_anchor_y = Some(anchor_y);
                                    this.open_popover(
                                        PopoverKind::DrawingGroupFlyout(grp_owned.clone()),
                                        Some(InputTarget::DrawingFlyoutSearch),
                                        cx,
                                    );
                                }),
                            )
                            .child("›"),
                        more_active,
                    )),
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
        let cap_active = mode == Some(DrawingMode::Capture);
        let meas_active = mode == Some(DrawingMode::Measure);
        let erase_active = mode == Some(DrawingMode::Eraser);
        let snap_active =
            snap != SnapMode::Off || self.active_popover == Some(PopoverKind::MagnetMenu);

        let rail_inner = rail_inner
            .child(
                div()
                    .w(px(22.0))
                    .h(px(1.0))
                    .my(px(2.0))
                    .bg(to_gpui_rgba(pal.border_faint)),
            )
            .child(motion::interactive_icon_btn(
                // Capture area for Quant (drag chart region -> analyze in ACP Quant)
                div()
                    .id("tool-quant-capture")
                    .w(px(34.0))
                    .h(px(27.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(if cap_active {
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
                        to_gpui_rgba(if cap_active {
                            pal.quant_text
                        } else {
                            pal.fg_muted
                        }),
                    )),
                cap_active,
                pal,
            ))
            .child(motion::interactive_icon_btn(
                div()
                    .id("tool-measure")
                    .w(px(34.0))
                    .h(px(27.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(if meas_active {
                        pal.fg_bright
                    } else {
                        pal.bg
                    }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.pending_drawing = None;
                        this.zoom_in_mode = false;
                        this.zoom_box_rect = None;
                        if mode == Some(DrawingMode::Measure) {
                            this.measure_overlay = None;
                        }
                        this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                        this.dispatch_command("chart:setMode", json!({ "mode": next_measure }), cx);
                    }))
                    .child(icon(
                        IconKind::Measure,
                        16.0,
                        to_gpui_rgba(if meas_active { pal.bg } else { pal.fg_muted }),
                    )),
                meas_active,
                pal,
            ))
            .child(motion::interactive_icon_btn(
                // TradingView Magnifier Zoom-In (drag selection box on chart to zoom into bar range)
                div()
                    .id("tool-zoom-in")
                    .w(px(34.0))
                    .h(px(27.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(if self.zoom_in_mode {
                        pal.fg_bright
                    } else {
                        pal.bg
                    }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        let next = !this.zoom_in_mode;
                        this.zoom_in_mode = next;
                        this.zoom_box_rect = None;
                        this.pending_drawing = None;
                        if next {
                            this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                            this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                            this.status_banner =
                                "Zoom In: drag a box on the chart to zoom into that range"
                                    .to_owned();
                        } else {
                            this.status_banner = "Exited Zoom In mode".to_owned();
                        }
                        cx.notify();
                    }))
                    .child(icon(
                        IconKind::Search,
                        14.5,
                        to_gpui_rgba(if self.zoom_in_mode {
                            pal.bg
                        } else {
                            pal.fg_muted
                        }),
                    )),
                self.zoom_in_mode,
                pal,
            ))
            .child(motion::interactive_icon_btn(
                div()
                    .id("tool-eraser")
                    .w(px(34.0))
                    .h(px(27.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(if erase_active {
                        pal.fg_bright
                    } else {
                        pal.bg
                    }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.pending_drawing = None;
                        this.zoom_in_mode = false;
                        this.zoom_box_rect = None;
                        this.dispatch_command("chart:setTool", json!({ "type": null }), cx);
                        this.dispatch_command("chart:setMode", json!({ "mode": next_erase }), cx);
                    }))
                    .child(icon(
                        IconKind::Eraser,
                        16.0,
                        to_gpui_rgba(if erase_active { pal.bg } else { pal.fg_muted }),
                    )),
                erase_active,
                pal,
            ))
            .child(motion::interactive_icon_btn(
                // TradingView Magnet Mode: Left-click cycles Off -> Weak -> Strong -> Off; Right-click opens submenu
                div()
                    .id("tool-snap")
                    .relative()
                    .w(px(34.0))
                    .h(px(27.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(
                        if snap == SnapMode::Strong {
                            Rgba8::rgba(255, 192, 96, 44)
                        } else if snap == SnapMode::Weak
                            || self.active_popover == Some(PopoverKind::MagnetMenu)
                        {
                            pal.surface_elev
                        } else {
                            pal.bg
                        },
                    ))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let next_mode = match snap {
                            SnapMode::Off => "weak",
                            SnapMode::Weak => "strong",
                            SnapMode::Strong => "off",
                        };
                        this.dispatch_command("chart:setSnap", json!({ "mode": next_mode }), cx);
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_popover(PopoverKind::MagnetMenu, None, cx);
                    }))
                    .child(icon(
                        IconKind::Magnet,
                        16.0,
                        to_gpui_rgba(match snap {
                            SnapMode::Strong => pal.flare_warm,
                            SnapMode::Weak => pal.accent_bright,
                            SnapMode::Off => pal.fg_muted,
                        }),
                    ))
                    .when(snap != SnapMode::Off, |el| {
                        el.child(
                            div()
                                .absolute()
                                .right(px(3.0))
                                .bottom(px(2.0))
                                .w(px(5.0))
                                .h(px(5.0))
                                .rounded(px(99.0))
                                .bg(to_gpui_rgba(if snap == SnapMode::Strong {
                                    pal.flare_warm
                                } else {
                                    pal.accent_bright
                                })),
                        )
                    }),
                snap_active,
                pal,
            ))
            .child(motion::interactive_icon_btn(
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
                stay,
                pal,
            ))
            .child({
                // Lock All Drawings toggle on active chart (`drawings:lockAll`)
                let locked_all = self.engine.are_all_drawings_locked();
                motion::interactive_icon_btn(
                    div()
                        .id("tool-lock-all")
                        .w(px(34.0))
                        .h(px(27.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.0))
                        .bg(to_gpui_rgba(if locked_all {
                            pal.surface_elev
                        } else {
                            pal.bg
                        }))
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "drawings:lockAll",
                                    json!({ "locked": !locked_all }),
                                    cx,
                                );
                            }),
                        )
                        .child(icon(
                            IconKind::Lock,
                            14.5,
                            to_gpui_rgba(if locked_all {
                                pal.flare_warm
                            } else {
                                pal.fg_muted
                            }),
                        )),
                    locked_all,
                    pal,
                )
            })
            .child({
                // Hide All Drawings toggle on active chart (`drawings:hideAll`)
                let hidden_all = self.engine.are_drawings_hidden();
                motion::interactive_icon_btn(
                    div()
                        .id("tool-hide-all")
                        .w(px(34.0))
                        .h(px(27.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.0))
                        .bg(to_gpui_rgba(if hidden_all {
                            pal.surface_elev
                        } else {
                            pal.bg
                        }))
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "drawings:hideAll",
                                    json!({ "hidden": !hidden_all }),
                                    cx,
                                );
                            }),
                        )
                        .child(icon(
                            if hidden_all {
                                IconKind::EyeOff
                            } else {
                                IconKind::Eye
                            },
                            14.5,
                            to_gpui_rgba(if hidden_all {
                                pal.accent_bright
                            } else {
                                pal.fg_muted
                            }),
                        )),
                    hidden_all,
                    pal,
                )
            })
            .child(motion::interactive_icon_btn(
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
                sync_all,
                pal,
            ))
            .child(div().flex_1())
            .child(motion::interactive_icon_btn(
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
                        this.dispatch_command(
                            "chart:setFavoritesBar",
                            json!({ "on": !fav_bar }),
                            cx,
                        );
                    }))
                    .child(icon(
                        IconKind::Star,
                        15.0,
                        to_gpui_rgba(if fav_bar { pal.flare_warm } else { pal.fg_muted }),
                    )),
                fav_bar,
                pal,
            ))
            .child(motion::interactive_icon_btn(
                div()
                    .id("dtb-collapse")
                    .w(px(34.0))
                    .h(px(27.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.dispatch_command("drawings:toggleRail", json!({}), cx);
                    }))
                    .child(icon(IconKind::CollapseLeft, 14.0, to_gpui_rgba(pal.fg_muted))),
                false,
                pal,
            ));

        motion::spring_width_container(
            "left-drawing-rail-spring",
            target_w,
            target_w,
            rail_shell.child(rail_inner),
        )
    }

    /// Chart Canvas Host with exact Vela floating OHLCV HUD, center watermark, numeric right price axis,
    /// live colored price + countdown pill, numeric bottom time axis, and optional RSI-14 subpane.
    fn render_chart_stage(
        &mut self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_layout = self
            .engine
            .workspace
            .active_tab()
            .map_or(GridLayout::Single, |t| t.layout);
        let (rows, cols) = active_layout.dimensions();
        let row_col_counts: Vec<usize> = match active_layout {
            GridLayout::TwoPlusOne => vec![2, 1],
            GridLayout::OnePlusTwo => vec![1, 2],
            GridLayout::ThreePlusOne => vec![3, 1],
            _ => vec![cols; rows],
        };
        let active_cell_idx = self
            .engine
            .workspace
            .active_tab()
            .map_or(0, |t| t.active_cell);

        let total_cells = active_layout.cell_count();
        self.cell_bounds
            .borrow_mut()
            .retain(|k, _| *k < total_cells);

        let (active_cell_data, active_subpanes, _, _) =
            self.collect_cell_paint_data(active_cell_idx);
        let active_right_margin_frac = active_cell_data.right_margin_frac();
        let synced_crosshair_time_ms = if total_cells > 1 {
            self.compute_synced_crosshair_time_ms()
        } else {
            None
        };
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

        for row_cols in row_col_counts {
            let mut row_div = div()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .overflow_hidden()
                .gap(px(2.0));
            for _c in 0..row_cols {
                let idx = cell_cursor;
                cell_cursor = cell_cursor.saturating_add(1);
                let (cell_data, _, drawing_styles, indicator_clouds) =
                    self.collect_cell_paint_data(idx);
                let last_bar = cell_data.bars.last().copied();
                let last_close_hint = last_bar.map_or(0.0, |b| b.close);
                let cell_meta = self
                    .engine
                    .workspace
                    .active_tab()
                    .and_then(|t| t.cells.get(idx).cloned())
                    .or_else(|| self.engine.workspace.active_cell().cloned());
                let cell_has_live = cell_meta.as_ref().is_some_and(|c| {
                    self.engine.has_live_series(&c.symbol, c.timeframe)
                        || self
                            .live_synced_series
                            .contains(&(c.symbol.as_str().to_owned(), c.timeframe.seconds))
                });
                let cell_sym = cell_meta.as_ref().map_or_else(
                    || {
                        galer_types::InstrumentId::new("BINANCE:BTCUSDT")
                            .unwrap_or_else(|_| std::process::abort())
                    },
                    |c| c.symbol.clone(),
                );
                let mut trade_overlays =
                    self.build_cell_trade_overlays(&cell_sym, last_close_hint);
                if let Some((d_cell, ref d_sym, is_tp, live_px)) = self.trade_overlay_drag
                    && d_cell == idx
                    && d_sym == cell_sym.as_str()
                {
                    let target_kind = if is_tp {
                        TradeOverlayKind::TakeProfit
                    } else {
                        TradeOverlayKind::StopLoss
                    };
                    for ov in &mut trade_overlays {
                        if ov.kind == target_kind {
                            ov.price = live_px;
                            ov.label = format!(
                                "{} {}",
                                if is_tp { "TP" } else { "SL" },
                                format_price(live_px)
                            );
                        }
                    }
                }
                let paint_opts = self.build_cell_paint_options(
                    idx,
                    &cell_data,
                    drawing_styles,
                    trade_overlays,
                    indicator_clouds,
                    synced_crosshair_time_ms,
                );
                let axis = cell_data.compute_axis_summary_with_options(&paint_opts);
                let measure_badge = if paint_opts.measure_box.is_none() {
                    cell_data
                        .measure_overlay
                        .as_ref()
                        .and_then(|m| compute_measure_badge(&cell_data, m))
                } else {
                    None
                };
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
                        paint_gpui_chart_with_options(bounds, &cell_data, &paint_opts, window);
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
                    .font_family(MONO_FONT)
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if this.is_any_overlay_blocking_chart() {
                                return;
                            }
                            cx.stop_propagation();
                            this.set_active_cell(idx, cx);
                            if ev.click_count >= 2 {
                                this.drag_y_scale = None;
                                this.auto_scale_by_cell.insert(idx, true);
                                this.manual_y_range_by_cell.remove(&idx);
                                this.dispatch_command(
                                    "chart:updateSettings",
                                    json!({ "key": "autoScale", "value": true }),
                                    cx,
                                );
                                this.dispatch_command(
                                    "chart:setYZoom",
                                    json!({ "zoom": 1.0 }),
                                    cx,
                                );
                            } else {
                                this.auto_scale_by_cell.insert(idx, false);
                                this.engine.workspace.chart_settings.appearance.auto_scale = false;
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
                                .child(axis.last_price_label.clone()),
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

                // Compare overlay `%` last-price pills on right Y-axis
                for cmp_tag in &axis.compare_tags {
                    let tag_bg = Rgba8::from_hex(cmp_tag.color_hex);
                    price_axis = price_axis.child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .right(px(3.0))
                            .top(relative(cmp_tag.y_frac.clamp(0.04, 0.94)))
                            .mt(px(-8.0))
                            .px(px(5.0))
                            .py(px(1.5))
                            .rounded(px(3.0))
                            .bg(to_gpui_rgba(tag_bg))
                            .whitespace_nowrap()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                            .child(format!("{} {}", cmp_tag.label, cmp_tag.formatted)),
                    );
                }

                // TradingView interactive crosshair price badge + hover `+` quick-action button
                // (click `+` to Add Alert, Buy Limit, or Sell Limit at the exact crosshair price!)
                if let Some(ch) = &axis.crosshair {
                    let ch_price = ch.price;
                    let ch_y_frac = ch.y_frac.clamp(0.02, 0.96);
                    price_axis = price_axis
                        .child(motion::interactive_primary_btn(
                            div()
                                .id(SharedString::from(format!("price-axis-plus-{idx}")))
                                .absolute()
                                .left(px(-17.0))
                                .top(relative(ch_y_frac))
                                .mt(px(-9.0))
                                .w(px(17.0))
                                .h(px(18.0))
                                .rounded_l(px(3.0))
                                .bg(to_gpui_rgba(pal.accent_bright))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                                .cursor_pointer()
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_active_cell(idx, cx);
                                        this.price_axis_action = Some((idx, ch_price, ch_y_frac));
                                        this.open_popover(
                                            PopoverKind::PriceAxisActionMenu,
                                            None,
                                            cx,
                                        );
                                    }),
                                )
                                .child("+"),
                            pal.accent_bright,
                        ))
                        .child(
                            div()
                                .absolute()
                                .left(px(0.0))
                                .right(px(3.0))
                                .top(relative(ch_y_frac))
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

                // Bottom numeric time axis (`22px` tall, TradingView priority-weighted marks,
                // horizontal drag-to-zoom + double-click full chart view reset)
                let mut time_axis = div()
                    .id(SharedString::from(format!("time-axis-{idx}")))
                    .relative()
                    .flex_shrink_0()
                    .h(px(22.0))
                    .mr(px(78.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .border_t_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .font_family(MONO_FONT)
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if this.is_any_overlay_blocking_chart() {
                                return;
                            }
                            cx.stop_propagation();
                            this.set_active_cell(idx, cx);
                            if ev.click_count >= 2 {
                                this.reset_chart_view(idx, cx);
                            } else {
                                this.drag_time_axis = Some((f32::from(ev.position.x), idx));
                            }
                        }),
                    );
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
                    let ws_stats_hdr = self.ws_stream.as_ref().map(LiveStreamHandle::stats);
                    let cell_is_crypto = is_crypto_instrument(&cell_sym);
                    let cell_session = if focused {
                        self.ws_stream
                            .as_ref()
                            .filter(|h| {
                                let st = h.stats();
                                st.connected && st.total_messages > 0
                            })
                            .map(LiveStreamHandle::session)
                    } else {
                        None
                    }
                    .or_else(|| {
                        self.engine
                            .live_quote(cell_sym.as_str())
                            .map(|q| q.session)
                    });
                    let cell_feed_status = if cell_has_live && !self.offline_mode {
                        FeedStatus::Live
                    } else {
                        self.engine.feed_status()
                    };
                    let (dot_tone, _) = compute_live_badge(
                        self.live_streaming,
                        self.offline_mode,
                        cell_feed_status,
                        if focused { ws_stats_hdr } else { None },
                        &self.engine.live_feed_source,
                        cell_is_crypto,
                        cell_session,
                    );
                    let dot_col = match dot_tone {
                        LiveBadgeTone::Live => pal.up,
                        LiveBadgeTone::Reconnecting | LiveBadgeTone::Simulated => pal.flare_warm,
                        LiveBadgeTone::Paused => pal.fg_muted,
                    };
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
                                    .bg(to_gpui_rgba(dot_col)),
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
                        .font_family(MONO_FONT)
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
                        .font_family(MONO_FONT)
                        .text_size(px(10.5))
                        .child(div().text_color(to_gpui_rgba(pal.fg_muted)).child(vol_str));

                    for (i_idx, slug) in inds.iter().enumerate() {
                        let is_hidden = hidden_inds.iter().any(|h| h == slug);
                        let slug_cfg = slug.clone();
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
                                .child(motion::interactive_pill(
                                    div()
                                        .id(SharedString::from(format!("hud-ind-cfg-{idx}-{i_idx}")))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded(px(3.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.open_indicator_params_editor(&slug_cfg, cx);
                                            }),
                                        )
                                        .child(icon(
                                            IconKind::Settings,
                                            10.0,
                                            to_gpui_rgba(pal.fg_muted),
                                        )),
                                    Rgba8::rgba(0, 0, 0, 0),
                                    pal,
                                ))
                                .child(motion::interactive_pill(
                                    div()
                                        .id(SharedString::from(format!("hud-ind-vis-{idx}-{i_idx}")))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded(px(3.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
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
                                    Rgba8::rgba(0, 0, 0, 0),
                                    pal,
                                ))
                                .child(motion::interactive_pill(
                                    div()
                                        .id(SharedString::from(format!("hud-ind-rm-{idx}-{i_idx}")))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded(px(3.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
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
                                        .child(icon(
                                            IconKind::Close,
                                            9.0,
                                            to_gpui_rgba(pal.fg_muted),
                                        )),
                                    Rgba8::rgba(0, 0, 0, 0),
                                    pal,
                                )),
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
                                .child(motion::interactive_pill(
                                    div()
                                        .id(SharedString::from(format!("hud-cmp-rm-{idx}-{c_idx}")))
                                        .w(px(15.0))
                                        .h(px(15.0))
                                        .rounded(px(3.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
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
                                        .child(icon(
                                            IconKind::Close,
                                            9.0,
                                            to_gpui_rgba(pal.fg_muted),
                                        )),
                                    Rgba8::rgba(0, 0, 0, 0),
                                    pal,
                                )),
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

                // Fallback measure badge only when canvas `paint_measure_box` is not active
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
                            .font_family(MONO_FONT)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                            .whitespace_nowrap()
                            .child(mb.text),
                    );
                }

                // TradingView Magnifier Zoom-In selection box overlay
                if let Some(zb) = self.zoom_box_rect.filter(|r| r.cell_idx == idx) {
                    let x_lo = zb.x0.min(zb.x1).clamp(0.0, 1.0);
                    let x_hi = zb.x0.max(zb.x1).clamp(0.0, 1.0);
                    let y_lo = zb.y0.min(zb.y1).clamp(0.0, 1.0);
                    let y_hi = zb.y0.max(zb.y1).clamp(0.0, 1.0);
                    plot_wrap = plot_wrap.child(
                        div()
                            .absolute()
                            .left(relative(x_lo))
                            .top(relative(y_lo))
                            .w(relative((x_hi - x_lo).max(0.005)))
                            .h(relative((y_hi - y_lo).max(0.005)))
                            .bg(to_gpui_rgba(Rgba8::rgba(56, 192, 253, 42)))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.accent_bright)),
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
                        if this.is_any_overlay_blocking_chart() {
                            return;
                        }
                        this.set_active_cell(idx, cx);
                        let dy = match ev.delta {
                            ScrollDelta::Pixels(p) => f32::from(p.y),
                            ScrollDelta::Lines(p) => p.y * 16.0,
                        };
                        if dy.abs() < 0.01 {
                            return;
                        }
                        let anchor_x_frac = this
                            .cell_bounds
                            .borrow()
                            .get(&idx)
                            .map(|b| {
                                let bx = f32::from(b.origin.x);
                                let bw = f32::from(b.size.width).max(1.0);
                                ((f32::from(ev.position.x) - bx) / bw).clamp(0.0, 1.0)
                            })
                            .unwrap_or(0.5);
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
                        // Proportional smooth cursor-anchored zoom (~11% per notch)
                        let notches = (f64::from(dy) / 24.0).clamp(-3.0, 3.0);
                        let factor = 0.89_f64.powf(notches);
                        let next_target = (base_target * factor).clamp(20.0, 400.0);
                        let first_delta = ((next_target - cur_vis) * 0.35).round() as i64;
                        let cur_after = (cur_vis + (first_delta as f64)).clamp(20.0, 400.0);
                        this.smooth_zoom = Some(SmoothZoomState {
                            cell_idx: idx,
                            current_bars: cur_after,
                            target_bars: next_target,
                            anchor_x_frac,
                            offset_residual: 0.0,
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
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if this.is_any_overlay_blocking_chart() {
                                return;
                            }
                            cx.stop_propagation();
                            let had_active_tool = this.pending_drawing.is_some()
                                || this.pending_brush.is_some()
                                || this.pending_multi_points.is_some()
                                || this.measure_overlay.is_some()
                                || this.capture_rect.is_some()
                                || this.zoom_in_mode
                                || this.zoom_box_rect.is_some()
                                || this.replay_pick_bar_mode
                                || this.engine.workspace.armed_tool.is_some()
                                || this.engine.workspace.drawing_mode.is_some();
                            if had_active_tool {
                                this.pending_drawing = None;
                                this.pending_brush = None;
                                this.pending_multi_points = None;
                                this.measure_overlay = None;
                                this.capture_rect = None;
                                this.capture_dragging = false;
                                this.zoom_in_mode = false;
                                this.zoom_box_rect = None;
                                this.replay_pick_bar_mode = false;
                                if this.engine.workspace.armed_tool.is_some() {
                                    this.dispatch_command(
                                        "chart:setTool",
                                        json!({ "type": null }),
                                        cx,
                                    );
                                }
                                if this.engine.workspace.drawing_mode.is_some() {
                                    this.dispatch_command(
                                        "chart:setMode",
                                        json!({ "mode": null }),
                                        cx,
                                    );
                                }
                                cx.notify();
                                return;
                            }
                            this.set_active_cell(idx, cx);
                            let mx = f32::from(ev.position.x);
                            let my = f32::from(ev.position.y);
                            if let Some((_, _, pt, _, _)) = this.canvas_point_at(idx, mx, my) {
                                this.context_menu = Some(ContextMenuState::ChartCanvas {
                                    x: mx,
                                    y: my,
                                    cell_idx: idx,
                                    price: pt.price,
                                    time_ms: pt.time_ms,
                                });
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        if this.is_any_overlay_blocking_chart() {
                            return;
                        }
                        this.focused_input = None;
                        this.context_menu = None;
                        this.set_active_cell(idx, cx);
                        let mx = f32::from(ev.position.x);
                        let my = f32::from(ev.position.y);
                        let mode = this.engine.workspace.drawing_mode;

                        // TradingView Bar Replay "Pick Bar" mode: click any bar to start replay (`replay:startAt`)
                        if this.replay_pick_bar_mode {
                            if let Some((_, _, pt, _, _)) = this.canvas_point_at(idx, mx, my) {
                                this.replay_pick_bar_mode = false;
                                this.dispatch_command(
                                    "replay:startAt",
                                    json!({ "timestampMs": pt.time_ms }),
                                    cx,
                                );
                                this.status_banner = "Bar Replay anchored at clicked bar".to_owned();
                                cx.notify();
                            }
                            return;
                        }

                        // TradingView Magnifier Zoom-In mode: drag box to zoom into dragged bar range
                        if this.zoom_in_mode {
                            if let Some((rx, ry, _, _, _)) = this.canvas_point_at(idx, mx, my) {
                                this.zoom_box_rect = Some(ZoomBoxRect {
                                    cell_idx: idx,
                                    x0: rx,
                                    y0: ry,
                                    x1: rx,
                                    y1: ry,
                                });
                                cx.notify();
                            }
                            return;
                        }

                        if mode == Some(DrawingMode::Capture) {
                            if let Some((rx, ry, _, _, _)) = this.canvas_point_at(idx, mx, my) {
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
                            if let Some((_, _, pt, paint_data, _)) =
                                this.canvas_point_at(idx, mx, my)
                            {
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
                            if let Some((rx, ry, _, paint_data, paint_opts)) =
                                this.canvas_point_at(idx, mx, my)
                                && let Some(hit_id) =
                                    hit_test_drawing_with_options(&paint_data, rx, ry, &paint_opts)
                            {
                                if this.selected_drawing_id.as_deref() == Some(hit_id.as_str()) {
                                    this.selected_drawing_id = None;
                                }
                                this.dispatch_command(
                                    "chart:removeDrawing",
                                    json!({ "id": hit_id }),
                                    cx,
                                );
                            }
                            return;
                        }

                        if let Some(armed) = this.engine.workspace.armed_tool.clone() {
                            if let Some((_, _, pt, _, _)) = this.canvas_point_at(idx, mx, my) {
                                if armed == "brush" {
                                    this.pending_brush = Some((idx, vec![pt], 0x0038_C0FD));
                                    this.status_banner =
                                        "Brush: drag to sketch, release to finish".to_owned();
                                    cx.notify();
                                    return;
                                }
                                let kind = DrawingKind::from_tool_id(&armed)
                                    .unwrap_or(DrawingKind::Trendline);
                                let req = kind.required_points();
                                if req <= 1 {
                                    this.dispatch_command(
                                        "chart:addDrawing",
                                        json!({
                                            "type": armed,
                                            "points": [{ "time_ms": pt.time_ms, "price": pt.price }]
                                        }),
                                        cx,
                                    );
                                } else if req == 2 {
                                    if let Some(pending) = this.pending_drawing.take()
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
                                } else {
                                    // Multi-point (3..5 anchor) drawing accumulation
                                    let mut pts = match this.pending_multi_points.take() {
                                        Some((c_idx, p_kind, prev_pts, _))
                                            if c_idx == idx && p_kind == kind =>
                                        {
                                            prev_pts
                                        }
                                        _ => Vec::new(),
                                    };
                                    pts.push(pt);
                                    if pts.len() >= req {
                                        let pts_json: Vec<Value> = pts
                                            .iter()
                                            .map(|p| {
                                                json!({
                                                    "time_ms": p.time_ms,
                                                    "price": p.price
                                                })
                                            })
                                            .collect();
                                        this.dispatch_command(
                                            "chart:addDrawing",
                                            json!({
                                                "type": armed,
                                                "points": pts_json
                                            }),
                                            cx,
                                        );
                                    } else {
                                        let placed = pts.len();
                                        this.pending_multi_points =
                                            Some((idx, kind, pts, 0x0038_C0FD));
                                        this.status_banner = format!(
                                            "{}: anchor {placed}/{req} placed — click next point (Esc to cancel)",
                                            kind.label()
                                        );
                                        cx.notify();
                                    }
                                }
                            }
                        } else if ev.modifiers.shift {
                            // TradingView Shift+Click quick Ruler Measure box
                            if let Some((_, _, pt, paint_data, _)) =
                                this.canvas_point_at(idx, mx, my)
                            {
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
                        } else {
                            // Pointer mode: 1) Draggable SL/TP trade overlay lines -> 2) Drawing anchor resize -> 3) Drawing select/move -> 4) Chart pan
                            if let Some((rx, ry, pt, paint_data, paint_opts)) =
                                this.canvas_point_at(idx, mx, my)
                            {
                                if let Some(bounds) = this.cell_bounds.borrow().get(&idx).copied()
                                    && let Some(sym_now) = this.engine.active_symbol()
                                {
                                    let last_px = paint_data
                                        .bars
                                        .last()
                                        .map_or(0.0, |b| b.close);
                                    let ovs = this.build_cell_trade_overlays(&sym_now, last_px);
                                    if let Some(hit_ov_id) =
                                        hit_test_trade_overlay_line_with_options(
                                            ev.position,
                                            bounds,
                                            &paint_data,
                                            &ovs,
                                            &paint_opts,
                                            8.0,
                                        )
                                    {
                                        let sym_k = sym_now.as_str().to_owned();
                                        if hit_ov_id.starts_with("sl-") {
                                            this.trade_overlay_drag =
                                                Some((idx, sym_k, false, pt.price));
                                            this.status_banner = format!(
                                                "Dragging Stop Loss ({})…",
                                                format_price(pt.price)
                                            );
                                            cx.notify();
                                            return;
                                        }
                                        if hit_ov_id.starts_with("tp-") {
                                            this.trade_overlay_drag =
                                                Some((idx, sym_k, true, pt.price));
                                            this.status_banner = format!(
                                                "Dragging Take Profit ({})…",
                                                format_price(pt.price)
                                            );
                                            cx.notify();
                                            return;
                                        }
                                    }
                                }

                                if let Some(anchor_hit) = hit_test_anchor_with_options(
                                    &paint_data,
                                    rx,
                                    ry,
                                    &paint_opts,
                                ) {
                                    this.engine.record_drawing_undo_snapshot();
                                    this.selected_drawing_id = Some(anchor_hit.drawing_id.clone());
                                    if let Some(d) = this.engine.drawings.get(&anchor_hit.drawing_id)
                                    {
                                        this.inputs.set(
                                            InputTarget::DrawingLabelEdit,
                                            d.label.clone().unwrap_or_default(),
                                        );
                                    }
                                    this.drawing_drag = Some(DrawingDragMode::ResizeAnchor {
                                        drawing_id: anchor_hit.drawing_id,
                                        cell_idx: idx,
                                        anchor_index: anchor_hit.anchor_index,
                                    });
                                    cx.notify();
                                    return;
                                }

                                if let Some(hit_id) =
                                    hit_test_drawing_with_options(&paint_data, rx, ry, &paint_opts)
                                {
                                    this.engine.record_drawing_undo_snapshot();
                                    this.selected_drawing_id = Some(hit_id.clone());
                                    if let Some(d) = this.engine.drawings.get(&hit_id) {
                                        this.inputs.set(
                                            InputTarget::DrawingLabelEdit,
                                            d.label.clone().unwrap_or_default(),
                                        );
                                    }
                                    this.drawing_drag = Some(DrawingDragMode::Move {
                                        drawing_id: hit_id,
                                        cell_idx: idx,
                                        last_time_ms: pt.time_ms,
                                        last_price: pt.price,
                                    });
                                    cx.notify();
                                    return;
                                }
                            }
                            this.selected_drawing_id = None;
                            this.hovered_anchor = None;
                            this.pan_inertia = None;
                            if ev.click_count >= 2 {
                                this.reset_chart_view(idx, cx);
                                return;
                            }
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

        if !active_subpanes.is_empty() {
            let pane_count = active_subpanes.len().min(3);
            let total_h = (pane_count as f32) * 78.0;
            let paint_specs: Vec<SubpaneSpec> =
                active_subpanes.into_iter().take(pane_count).collect();
            let stacked_canvas = canvas(
                move |bounds, _window, _cx| bounds,
                move |bounds: Bounds<Pixels>, _prepaint, window: &mut Window, _cx| {
                    paint_stacked_subpanes(
                        bounds,
                        &paint_specs,
                        active_right_margin_frac,
                        window,
                    );
                },
            )
            .size_full();
            let sub_wrap = div()
                .relative()
                .flex_shrink_0()
                .h(px(total_h))
                .border_t_1()
                .border_color(to_gpui_rgba(pal.chrome_line))
                .bg(to_gpui_rgba(pal.bg))
                .child(stacked_canvas);
            container = container.child(sub_wrap);
        }

        // Quiet T3-style dismissible toast pill when a live price triggers an alert rule
        if let Some(toast) = self.engine.fired_alert_toasts.last().cloned() {
            let toast_key = motion::fnv_hash_str(&toast.message);
            let is_dark = pal.scheme == ColorScheme::Dark;
            let toast_dismiss = motion::interactive_pill(
                div()
                    .id("toast-dismiss")
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_command(
                            "market:syncLive",
                            json!({ "clearToasts": true }),
                            cx,
                        );
                    }))
                    .child("×"),
                Rgba8::rgba(0, 0, 0, 0),
                pal,
            );
            let toast_card = div()
                .id(("alert-toast-card", toast_key))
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
                .child(motion::pulsing_dot("alert-toast-dot", 6.0, pal.up))
                .child(
                    div()
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(format!("Alert · {}", toast.message)),
                )
                .child(toast_dismiss);
            container = container.child(
                div()
                    .absolute()
                    .right(px(90.0))
                    .bottom(px(12.0))
                    .h(px(32.0))
                    .flex()
                    .items_start()
                    .child(motion::animate_enter_y_elevated(
                        ("alert-toast-in", toast_key),
                        8.0,
                        motion::DUR_ENTER,
                        motion::surface_shadow_lg(is_dark),
                        toast_card,
                    )),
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

        // Floating Drawing Style Toolbar when a vector drawing is selected on the canvas
        if let Some(drw_bar) = self.render_floating_drawing_toolbar(pal, cx) {
            container = container.child(
                div()
                    .absolute()
                    .top(px(10.0))
                    .left(relative(0.5))
                    .ml(px(-240.0))
                    .child(drw_bar),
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
        let context_menu_overlay = self.render_context_menu_overlay(pal, cx);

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
                if let Some((_, sym_k, is_tp, final_px)) = this.trade_overlay_drag.take() {
                    let payload = if is_tp {
                        json!({ "symbol": sym_k, "takeProfit": final_px })
                    } else {
                        json!({ "symbol": sym_k, "stopLoss": final_px })
                    };
                    this.dispatch_command("router:modifyPositionSlTp", payload, cx);
                }
                if this.drawing_drag.take().is_some() {
                    this.flush_storage_async(cx);
                    cx.notify();
                }
                if let Some((_, pts, col)) = this.pending_brush.take()
                    && pts.len() >= 2
                {
                    let pts_json: Vec<Value> = pts
                        .iter()
                        .map(|p| json!({ "time_ms": p.time_ms, "price": p.price }))
                        .collect();
                    this.dispatch_command(
                        "chart:addDrawing",
                        json!({
                            "type": "brush",
                            "points": pts_json,
                            "color": col
                        }),
                        cx,
                    );
                }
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
                this.drag_time_axis = None;
                if let Some(zb) = this.zoom_box_rect.take() {
                    this.zoom_in_mode = false;
                    let x_lo = zb.x0.min(zb.x1).clamp(0.0, 1.0);
                    let x_hi = zb.x0.max(zb.x1).clamp(0.0, 1.0);
                    if (x_hi - x_lo) >= 0.03
                        && let Some(tab) = this.engine.workspace.active_tab_mut()
                        && let Some(cell) = tab.cells.get_mut(zb.cell_idx)
                    {
                        let old_vis = cell.visible_bars.max(20) as f32;
                        let new_vis = ((x_hi - x_lo) * old_vis).round().clamp(20.0, 400.0) as usize;
                        let shift_from_right = ((1.0 - x_hi) * old_vis).round() as i32;
                        cell.right_offset = cell.right_offset.saturating_sub(shift_from_right);
                        cell.visible_bars = new_vis;
                        this.status_banner = format!("Zoomed into {new_vis}-bar window");
                    }
                    cx.notify();
                }
                if this.capture_dragging {
                    this.capture_dragging = false;
                    if let Some(rect) = this.capture_rect.take() {
                        let sym = this
                            .engine
                            .active_symbol()
                            .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
                        let tf = this.engine.active_timeframe().label();
                        let (paint_data, _, ds, clouds) =
                            this.collect_cell_paint_data(rect.cell_idx);
                        let opts = this.build_cell_paint_options(
                            rect.cell_idx,
                            &paint_data,
                            ds,
                            Vec::new(),
                            clouds,
                            None,
                        );
                        let p0 = paint_data.price_and_time_at_with_options(rect.x0, rect.y0, &opts);
                        let p1 = paint_data.price_and_time_at_with_options(rect.x1, rect.y1, &opts);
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
                if this.is_any_overlay_blocking_chart() {
                    return;
                }
                let mx = f32::from(ev.position.x);
                let my = f32::from(ev.position.y);

                // Horizontal time-axis drag zooming
                if let Some((last_x, t_cell)) = this.drag_time_axis {
                    let dx = mx - last_x;
                    if dx.abs() >= 4.0 {
                        this.drag_time_axis = Some((mx, t_cell));
                        let delta = (-dx * 0.45).round() as i64;
                        if delta != 0 {
                            this.set_active_cell(t_cell, cx);
                            this.dispatch_command("chart:zoom", json!({ "delta": delta }), cx);
                        }
                    }
                }

                // Vertical price-axis drag scaling (TradingView manual Y-axis zoom)
                if let Some((last_y, y_cell)) = this.drag_y_scale {
                    let dy = my - last_y;
                    if dy.abs() >= 2.5 {
                        this.drag_y_scale = Some((my, y_cell));
                        let (pd, _, ds, clouds) = this.collect_cell_paint_data(y_cell);
                        let opts = this.build_cell_paint_options(
                            y_cell,
                            &pd,
                            ds,
                            Vec::new(),
                            clouds,
                            None,
                        );
                        if let Some(cur_range) = resolve_price_range(&pd, &opts) {
                            let scale_factor = (1.0 + f64::from(dy) * 0.008).clamp(0.6, 1.6);
                            let is_log = this.cell_scale_mode(y_cell) == PriceScaleMode::Logarithmic;
                            let next_range =
                                zoom_price_range_around_center(cur_range, scale_factor, is_log);
                            this.manual_y_range_by_cell.insert(y_cell, next_range);
                            this.auto_scale_by_cell.insert(y_cell, false);
                            this.engine.workspace.chart_settings.appearance.auto_scale = false;
                            cx.notify();
                        }
                    }
                }

                // Active SL/TP trade overlay vertical drag
                if let Some((t_cell, ref sym_k, is_tp, _)) = this.trade_overlay_drag.clone()
                    && let Some((_, _, pt, _, _)) = this.canvas_point_at(t_cell, mx, my)
                    && pt.price.is_finite()
                    && pt.price > 0.0
                {
                    this.trade_overlay_drag = Some((t_cell, sym_k.clone(), is_tp, pt.price));
                    this.status_banner = format!(
                        "{}: {}",
                        if is_tp { "Take Profit" } else { "Stop Loss" },
                        format_price(pt.price)
                    );
                    cx.notify();
                    return;
                }

                // Active drawing move or anchor resize drag
                if let Some(drag) = this.drawing_drag.clone() {
                    match drag {
                        DrawingDragMode::Move {
                            drawing_id,
                            cell_idx,
                            last_time_ms,
                            last_price,
                        } => {
                            if let Some((_, _, pt, _, _)) = this.canvas_point_at(cell_idx, mx, my) {
                                let dt = pt.time_ms.saturating_sub(last_time_ms);
                                let dp = pt.price - last_price;
                                if dt != 0 || dp.abs() > 1e-9 {
                                    let _ = this.engine.drawings.move_by_delta(&drawing_id, dt, dp);
                                    this.drawing_drag = Some(DrawingDragMode::Move {
                                        drawing_id,
                                        cell_idx,
                                        last_time_ms: pt.time_ms,
                                        last_price: pt.price,
                                    });
                                    this.storage_dirty = true;
                                    this.storage_dirty_since = Some(Instant::now());
                                    cx.notify();
                                }
                            }
                            return;
                        }
                        DrawingDragMode::ResizeAnchor {
                            drawing_id,
                            cell_idx,
                            anchor_index,
                        } => {
                            if let Some((_, _, pt, _, _)) = this.canvas_point_at(cell_idx, mx, my) {
                                let _ = this.engine.drawings.resize_anchor(
                                    &drawing_id,
                                    anchor_index,
                                    pt,
                                );
                                this.storage_dirty = true;
                                this.storage_dirty_since = Some(Instant::now());
                                cx.notify();
                            }
                            return;
                        }
                    }
                }

                // Active freehand brush drag
                if let Some((b_cell, _, _)) = this.pending_brush
                    && let Some((_, _, pt, _, _)) = this.canvas_point_at(b_cell, mx, my)
                {
                    if let Some((_, ref mut pts, _)) = this.pending_brush {
                        let should_push = pts.last().is_none_or(|prev| {
                            let dp = (pt.price - prev.price).abs() / prev.price.abs().max(1.0);
                            pt.time_ms != prev.time_ms || dp > 0.0005
                        });
                        if should_push && pts.len() < 400 {
                            pts.push(pt);
                            cx.notify();
                        }
                    }
                    return;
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
                        this.set_active_cell(dp.cell_idx, cx);
                        this.dispatch_command(
                            "chart:pan",
                            json!({ "delta": -bar_delta }),
                            cx,
                        );
                        if bar_delta > 0 {
                            this.maybe_trigger_historical_pagination(dp.cell_idx, cx);
                        }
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
                    if let Some(ref mut zb) = this.zoom_box_rect
                        && zb.cell_idx == h_cell
                    {
                        zb.x1 = rx;
                        zb.y1 = ry;
                        need_notify = true;
                    }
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
                        let (pd, _, ds, clouds) = this.collect_cell_paint_data(h_cell);
                        let opts = this.build_cell_paint_options(
                            h_cell,
                            &pd,
                            ds,
                            Vec::new(),
                            clouds,
                            None,
                        );
                        if let Some((price, time_ms)) =
                            pd.price_and_time_at_with_options(rx, ry, &opts)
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
                        let (pd, _, ds, clouds) = this.collect_cell_paint_data(h_cell);
                        let opts = this.build_cell_paint_options(
                            h_cell,
                            &pd,
                            ds,
                            Vec::new(),
                            clouds,
                            None,
                        );
                        if let Some((price, time_ms)) =
                            pd.price_and_time_at_with_options(rx, ry, &opts)
                            && let Some(ref mut m) = this.measure_overlay
                        {
                            m.cursor = ChartPoint { time_ms, price };
                            need_notify = true;
                        }
                    }
                    if this.selected_drawing_id.is_some() {
                        let (pd, _, ds, clouds) = this.collect_cell_paint_data(h_cell);
                        let opts = this.build_cell_paint_options(
                            h_cell,
                            &pd,
                            ds,
                            Vec::new(),
                            clouds,
                            None,
                        );
                        let next_anchor = hit_test_anchor_with_options(&pd, rx, ry, &opts)
                            .map(|h| (h.drawing_id, h.anchor_index));
                        if this.hovered_anchor != next_anchor {
                            this.hovered_anchor = next_anchor;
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
        if let Some(ctx_ov) = context_menu_overlay {
            root = root.child(ctx_ov);
        }

        let _ = ViewMode::Chart;
        root
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::{
        LiveBadgeTone, advance_exponential_smooth, compute_live_badge, route_plan_matches_ticket,
    };
    use galer_engine::FeedStatus;
    use galer_router::RoutePlan;
    use galer_types::{ExecutionMode, InstrumentId, Side};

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

    #[test]
    fn route_plan_validation_rejects_stale_side_qty_or_symbol() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let eth = InstrumentId::new("BINANCE:ETHUSDT").unwrap();
        let plan = RoutePlan {
            plan_id: "plan-1".to_owned(),
            instrument: btc.clone(),
            side: Side::Buy,
            requested_qty: 0.5,
            filled_qty: 0.5,
            vwap_price: 95_000.0,
            net_vwap_price: 95_010.0,
            total_notional: 47_500.0,
            total_fees: 5.0,
            estimated_slippage_bps: 1.2,
            reference_mid: 95_000.0,
            legs: Vec::new(),
            mode: ExecutionMode::Paper,
        };
        assert!(route_plan_matches_ticket(&plan, &btc, Side::Buy, 0.5));
        assert!(!route_plan_matches_ticket(&plan, &btc, Side::Sell, 0.5));
        assert!(!route_plan_matches_ticket(&plan, &btc, Side::Buy, 1.0));
        assert!(!route_plan_matches_ticket(&plan, &eth, Side::Buy, 0.5));
    }

    #[test]
    fn live_badge_never_shows_green_live_for_simulated_or_offline() {
        let (tone_sim, lbl_sim) = compute_live_badge(
            true,
            false,
            FeedStatus::Simulated,
            None,
            "Simulated (Offline)",
            true,
            None,
        );
        assert_eq!(tone_sim, LiveBadgeTone::Simulated);
        assert_eq!(lbl_sim, "SIMULATED");

        let (tone_reconn, lbl_reconn) = compute_live_badge(
            true,
            false,
            FeedStatus::Reconnecting,
            None,
            "Reconnecting",
            true,
            None,
        );
        assert_eq!(tone_reconn, LiveBadgeTone::Reconnecting);
        assert_eq!(lbl_reconn, "RECONNECTING");

        let (tone_off, lbl_off) = compute_live_badge(
            true,
            true,
            FeedStatus::Live,
            None,
            "Live · Binance",
            true,
            Some(galer_data::MarketSession::Crypto24x7),
        );
        assert_eq!(tone_off, LiveBadgeTone::Simulated);
        assert_eq!(lbl_off, "SIM · OFFLINE");

        let (tone_paused, lbl_paused) = compute_live_badge(
            false,
            false,
            FeedStatus::Live,
            None,
            "Live · Binance",
            true,
            Some(galer_data::MarketSession::Crypto24x7),
        );
        assert_eq!(tone_paused, LiveBadgeTone::Paused);
        assert_eq!(lbl_paused, "PAUSED");

        let (tone_exch, lbl_exch) = compute_live_badge(
            true,
            false,
            FeedStatus::Live,
            None,
            "Live · Yahoo",
            false,
            Some(galer_data::MarketSession::Regular),
        );
        assert_eq!(tone_exch, LiveBadgeTone::Live);
        assert_eq!(lbl_exch, "LIVE · REG");

        let ws_conn = galer_data::LiveStreamStats {
            connected: true,
            wire_latency_ms: 42,
            msgs_per_sec: 180,
            total_messages: 1_000,
            last_msg_ms: 1_700_000_000_000,
        };
        let (tone_crypto_ws, lbl_crypto_ws) = compute_live_badge(
            true,
            false,
            FeedStatus::Live,
            Some(ws_conn),
            "WS · Binance",
            true,
            Some(galer_data::MarketSession::Crypto24x7),
        );
        assert_eq!(tone_crypto_ws, LiveBadgeTone::Live);
        assert_eq!(lbl_crypto_ws, "WS · 42ms · 180/s");

        let (tone_pre, lbl_pre) = compute_live_badge(
            true,
            false,
            FeedStatus::Live,
            Some(ws_conn),
            "WS · Yahoo",
            false,
            Some(galer_data::MarketSession::PreMarket),
        );
        assert_eq!(tone_pre, LiveBadgeTone::Live);
        assert_eq!(lbl_pre, "LIVE · PRE");

        let (tone_ah, lbl_ah) = compute_live_badge(
            true,
            false,
            FeedStatus::Live,
            Some(ws_conn),
            "WS · Yahoo",
            false,
            Some(galer_data::MarketSession::PostMarket),
        );
        assert_eq!(tone_ah, LiveBadgeTone::Live);
        assert_eq!(lbl_ah, "LIVE · AH");

        let (tone_closed, lbl_closed) = compute_live_badge(
            true,
            false,
            FeedStatus::Live,
            Some(ws_conn),
            "WS · Yahoo",
            false,
            Some(galer_data::MarketSession::Closed),
        );
        assert_eq!(tone_closed, LiveBadgeTone::Live);
        assert_eq!(lbl_closed, "LIVE · CLOSED");

        let (tone_unknown, lbl_unknown) = compute_live_badge(
            true,
            false,
            FeedStatus::Live,
            Some(ws_conn),
            "WS · Yahoo",
            false,
            None,
        );
        assert_eq!(tone_unknown, LiveBadgeTone::Live);
        assert_eq!(lbl_unknown, "LIVE · EXCH");
    }

    #[test]
    fn modal_and_overlay_guards_isolate_chart_from_scroll_and_pointer_events() {
        let engine = galer_engine::GalerEngine::new_seeded().unwrap();
        let mut view = super::GalerWorkstationView::new(engine);
        assert!(!view.is_modal_open());
        assert!(!view.is_any_overlay_blocking_chart());

        // Large modals block chart AND count as modal
        for modal in [
            crate::state::PopoverKind::SymbolSearch,
            crate::state::PopoverKind::CompareSymbol,
            crate::state::PopoverKind::IndicatorsModal,
            crate::state::PopoverKind::ChartSettingsModal,
            crate::state::PopoverKind::ConnectAgentModal,
            crate::state::PopoverKind::WorkflowsModal,
            crate::state::PopoverKind::CommandPalette,
            crate::state::PopoverKind::GoToDateModal,
        ] {
            assert!(modal.is_modal(), "{modal:?} must be classified as modal");
            view.active_popover = Some(modal);
            assert!(view.is_modal_open());
            assert!(view.is_any_overlay_blocking_chart());
        }

        // Dropdown popovers & flyouts ALSO isolate scroll/pointer from the chart
        for pop in [
            crate::state::PopoverKind::QuantModelMenu,
            crate::state::PopoverKind::DrawingGroupFlyout("Lines".to_owned()),
            crate::state::PopoverKind::UpdatePopover,
            crate::state::PopoverKind::TimezoneMenu,
            crate::state::PopoverKind::PriceAxisActionMenu,
        ] {
            assert!(!pop.is_modal(), "{pop:?} is a dropdown/popover, not a full modal");
            view.active_popover = Some(pop);
            assert!(!view.is_modal_open());
            assert!(view.is_any_overlay_blocking_chart());
        }

        // Context menu isolates chart too
        view.active_popover = None;
        assert!(!view.is_any_overlay_blocking_chart());
        view.context_menu = Some(crate::state::ContextMenuState::ChartCanvas {
            x: 100.0,
            y: 100.0,
            cell_idx: 0,
            price: 95_000.0,
            time_ms: 1_700_000_000_000,
        });
        assert!(view.is_any_overlay_blocking_chart());
    }

    #[test]
    fn symbol_search_keyboard_navigation_cycles_without_row_cap() {
        let engine = galer_engine::GalerEngine::new_seeded().unwrap();
        let mut view = super::GalerWorkstationView::new(engine);
        let all_ids = crate::popovers::filtered_symbol_search_ids(&view);
        assert!(
            all_ids.len() > 11,
            "Symbol Search must expose full scrollable list without 11-row cap (got {})",
            all_ids.len()
        );
        assert_eq!(view.symbol_search_cursor, 0);
        view.move_symbol_search_cursor(1);
        assert_eq!(view.symbol_search_cursor, 1);
        assert_eq!(
            Some(view.selected_symbol_preview.as_str()),
            all_ids.get(1).map(String::as_str)
        );
        view.move_symbol_search_cursor(-2);
        assert_eq!(view.symbol_search_cursor, all_ids.len() - 1);
        assert_eq!(
            Some(view.selected_symbol_preview.as_str()),
            all_ids.last().map(String::as_str)
        );
    }

    #[test]
    fn chart_paint_options_reflect_appearance_settings_manual_range_and_measure_box() {
        let mut engine = galer_engine::GalerEngine::new_seeded().unwrap();
        engine
            .dispatch(
                "chart:updateSettings",
                serde_json::json!({ "key": "showSessionBreaks", "value": true }),
            )
            .unwrap();
        engine
            .dispatch(
                "chart:updateSettings",
                serde_json::json!({ "key": "showHighLowMarkers", "value": true }),
            )
            .unwrap();
        engine
            .dispatch(
                "chart:updateSettings",
                serde_json::json!({ "key": "showBidAskLines", "value": true }),
            )
            .unwrap();
        engine
            .dispatch(
                "chart:updateSettings",
                serde_json::json!({ "key": "showVpvr", "value": true }),
            )
            .unwrap();
        engine
            .dispatch(
                "chart:updateSettings",
                serde_json::json!({ "key": "timezoneOffsetMins", "value": -300 }),
            )
            .unwrap();
        engine
            .dispatch("chart:setSnap", serde_json::json!({ "mode": "strong" }))
            .unwrap();

        let mut view = super::GalerWorkstationView::new(engine);
        view.manual_y_range_by_cell.insert(0, (88_000.0, 99_000.0));
        let (pd, _, ds, clouds) = view.collect_cell_paint_data(0);
        assert!(pd.bars.len() >= 10);
        let b0 = *pd.bars.get(2).expect("bar 2");
        let b1 = *pd.bars.get(8).expect("bar 8");
        view.measure_overlay = Some(crate::state::MeasureOverlay {
            cell_idx: 0,
            anchor: galer_drawings::ChartPoint {
                time_ms: b0.time_ms,
                price: b0.low,
            },
            cursor: galer_drawings::ChartPoint {
                time_ms: b1.time_ms,
                price: b1.high,
            },
            locked: true,
            timeframe_ms: 900_000,
        });

        let opts = view.build_cell_paint_options(0, &pd, ds, Vec::new(), clouds, Some(b1.time_ms));
        assert_eq!(opts.manual_price_range, Some((88_000.0, 99_000.0)));
        assert_eq!(opts.magnet_mode, Some(crate::chart::MagnetMode::Strong));
        assert!(opts.show_session_breaks);
        assert!(opts.show_high_low_markers);
        assert!(opts.show_bid_ask_lines);
        assert!(opts.show_vpvr);
        assert_eq!(opts.timezone_offset_mins, -300);
        assert_eq!(opts.synced_crosshair_time_ms, Some(b1.time_ms));
        let mb = opts.measure_box.expect("measure_box should resolve from measure_overlay");
        assert_eq!(mb.start_bar_idx, 2);
        assert_eq!(mb.end_bar_idx, 8);
    }

    #[test]
    fn macos_primary_modifier_redo_shortcut_and_mono_font_work() {
        assert!(!super::MONO_FONT.trim().is_empty());
        let empty = gpui::Modifiers::default();
        assert!(!super::is_primary_modifier(&empty));
        assert!(!super::is_redo_shortcut("z", &empty));

        let cmd_only = gpui::Modifiers {
            platform: true,
            ..gpui::Modifiers::default()
        };
        assert!(super::is_primary_modifier(&cmd_only));
        assert!(!super::is_redo_shortcut("z", &cmd_only));
        assert!(super::is_redo_shortcut("y", &cmd_only));

        let cmd_shift = gpui::Modifiers {
            platform: true,
            shift: true,
            ..gpui::Modifiers::default()
        };
        assert!(super::is_primary_modifier(&cmd_shift));
        assert!(super::is_redo_shortcut("z", &cmd_shift));
        assert!(super::is_redo_shortcut("Z", &cmd_shift));

        let ctrl_only = gpui::Modifiers {
            control: true,
            ..gpui::Modifiers::default()
        };
        assert!(super::is_primary_modifier(&ctrl_only));
        assert!(super::is_redo_shortcut("y", &ctrl_only));

        let ctrl_alt_y = gpui::Modifiers {
            control: true,
            alt: true,
            ..gpui::Modifiers::default()
        };
        assert!(!super::is_redo_shortcut("y", &ctrl_alt_y));

        // InputStore undo + redo round-trip for Cmd+Z / Cmd+Shift+Z inside composers
        let mut store = crate::state::InputStore::default();
        store.insert_at_caret(crate::state::InputTarget::QuantPrompt, "hello");
        store.insert_at_caret(crate::state::InputTarget::QuantPrompt, " macos");
        assert_eq!(
            store.get(crate::state::InputTarget::QuantPrompt),
            "hello macos"
        );
        assert!(store.undo(crate::state::InputTarget::QuantPrompt));
        assert_eq!(store.get(crate::state::InputTarget::QuantPrompt), "hello");
        assert!(store.redo(crate::state::InputTarget::QuantPrompt));
        assert_eq!(
            store.get(crate::state::InputTarget::QuantPrompt),
            "hello macos"
        );
    }

    #[test]
    fn pre_decision_snapshot_path_and_render_tag_symbol_timeframe_and_bar_ms() {
        let p = super::pre_decision_snapshot_path("BINANCE:BTCUSDT", "15m", 1_734_567_890_000);
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        assert_eq!(name, "snap-BINANCE_BTCUSDT-15m-1734567890000.png");

        let engine = galer_engine::GalerEngine::new_seeded().unwrap();
        let mut view = super::GalerWorkstationView::new(engine);
        let snap = view
            .render_pre_decision_snapshot()
            .expect("pre-decision CPU snapshot must render cleanly");
        assert!(snap.last_bar_ms > 0);
        assert!(snap.path.contains(&snap.last_bar_ms.to_string()));
        assert!(std::path::Path::new(&snap.path).is_file());
        let _ = std::fs::remove_file(&snap.path);
    }

    #[test]
    fn deep_history_prewarm_gate_respects_offline_live_bar_count_and_limits() {
        assert!(super::should_prewarm_deep_history(
            false,
            false,
            true,
            240,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            2,
            false,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            true,
            false,
            true,
            240,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            2,
            false,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            false,
            true,
            true,
            240,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            2,
            false,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            false,
            false,
            false,
            240,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            2,
            false,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            false,
            false,
            true,
            750,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            2,
            false,
            false
        ));
        assert!(super::should_prewarm_deep_history(
            false,
            false,
            true,
            750,
            super::DEEP_HISTORY_PREWARM_TARGET_BARS,
            1,
            false,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            false,
            false,
            true,
            1_000,
            super::DEEP_HISTORY_PREWARM_TARGET_BARS,
            1,
            false,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            false,
            false,
            true,
            240,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            0,
            false,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            false,
            false,
            true,
            240,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            2,
            true,
            false
        ));
        assert!(!super::should_prewarm_deep_history(
            false,
            false,
            true,
            240,
            super::DEEP_HISTORY_PREWARM_MIN_BARS,
            2,
            false,
            true
        ));
    }

    #[test]
    fn dedicated_redb_persistence_hydrates_decision_ledger_calibration_and_shadow_ledger() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "galer-ui-edge-persist-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let db_path = tmp_dir.join("galer.redb");

        let storage = galer_storage::GalerStorage::open(&db_path).expect("open redb");
        let ledger_json = serde_json::json!({
            "decisions": [{
                "id": "dec-1",
                "symbol": "BINANCE:BTCUSDT",
                "timeframe": "15m",
                "rating": "BUY",
                "horizon": "15m · 12 bars",
                "entry_price": 95_000.0,
                "stop_price": 94_000.0,
                "target_price": 97_000.0,
                "confidence_score": 64.0,
                "thesis_summary": "Pullback limit test",
                "evidence_ids": ["e8"],
                "recorded_at_ms": 1_700_000_000_000_i64,
                "settled_return_pct": null,
                "lesson": null,
                "asset_class": "Crypto",
                "regime": "TREND_UP",
                "setup_family": "pullback",
                "predicted_p_tp": 0.48,
                "expected_r": 0.25,
                "horizon_bars": 12,
                "cost_bps": 6.0,
                "is_synthetic": false
            }],
            "next_id": 2
        });
        storage
            .save_decision_ledger_json(&ledger_json)
            .expect("save decision_ledger:v2");

        let cal_json = serde_json::json!({
            "settled_count": 32,
            "brier_score": 0.21,
            "baseline_brier": 0.25,
            "brier_skill_score": 0.16,
            "ece": 0.04,
            "reliability_bins": [
                { "bin_center": 0.5, "predicted_mean": 0.49, "observed_rate": 0.51, "count": 16 }
            ],
            "platt_a": 1.05,
            "platt_b": -0.02,
            "platt_active": true
        });
        storage
            .save_calibration_model_json(&cal_json)
            .expect("save calibration_model:v1");

        let mut shadow = galer_router::shadow::ShadowLedger::new();
        let _ = shadow.record_signal(
            galer_router::shadow::ShadowSignalInput {
                symbol: "BINANCE:BTCUSDT".to_owned(),
                asset_class: "Crypto".to_owned(),
                timeframe: "15m".to_owned(),
                source: "swarm".to_owned(),
                regime: "TREND_UP".to_owned(),
                setup_family: "pullback".to_owned(),
                direction: 1,
                entry_limit_px: 95_000.0,
                entry_market_px: 95_200.0,
                sl_px: 94_000.0,
                tp1_px: 96_200.0,
                tp2_px: 97_400.0,
                trail_atr: 350.0,
                horizon_ms: 10_800_000,
                ttl_ms: 3_600_000,
                predicted_p_tp: 0.48,
                maker_fee_bps: 2.0,
                taker_fee_bps: 10.0,
                funding_bps_per_8h: 1.0,
                is_synthetic: false,
            },
            1_700_000_000_000,
        );
        let shadow_val = serde_json::to_value(&shadow).expect("serialize shadow");
        storage
            .save_shadow_ledger_json(&shadow_val)
            .expect("save shadow_ledger:v1");
        drop(storage);

        let engine = galer_engine::GalerEngine::new_seeded().expect("seeded engine");
        let view = super::GalerWorkstationView::with_storage_path(engine, Some(db_path.clone()));
        assert_eq!(view.engine.shadow_ledger.records.len(), 2);
        let cal = view.orchestrator.calibration_summary();
        assert_eq!(cal.settled_count, 32);
        assert!(cal.platt_active);
        let exported_ledger = view
            .orchestrator
            .export_decision_memory_json()
            .expect("export ledger");
        assert!(exported_ledger.contains("dec-1"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
