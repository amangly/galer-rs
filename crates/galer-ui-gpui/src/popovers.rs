//! All Vela-equivalent interactive dropdowns, left-rail tool flyouts, floating bars, and modals.

use crate::GalerWorkstationView;
use crate::chart::{format_price, hex_color, to_gpui_rgba};
use crate::icons::{IconKind, drawing_tool_icon, icon, provider_logo};
use crate::input::{
    execute_palette_command, render_borderless_input, render_compact_input, render_text_input,
    submit_input,
};
use crate::motion;
use crate::state::{
    AgentSetupTab, IndicatorCategoryTab, InputTarget, PopoverKind, QuantPanelView, SettingsTab,
    SymbolClassTab, TIMEZONE_PRESETS, WorkflowsScopeTab,
};
use galer_acp::{
    AgentModelOption, ProviderInstance, ProviderStatus, ReasoningEffort, RuntimePermissionMode,
    ThreadStatus, WorkflowQuestion, WorkflowRun, WorkflowRunStatus, WorkflowStepStatus,
    WorkflowTone,
};
use galer_data::{UpdateStatus, default_symbol_directory};
use galer_drawings::catalog as drawing_catalog;
use galer_indicators::{IndicatorParams, PriceSource, library_catalog};
use galer_theme::{Rgba8, ThemePalette};
use galer_types::{AssetClass, ColorScheme, PriceStyle, SnapMode, Timeframe};
use galer_workspace::{GridLayout, OrderBookSubTab};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, MouseButton, SharedString, div, prelude::*, px,
};
use serde_json::json;

#[derive(Clone)]
struct DirectoryRow {
    id: String,
    ticker: String,
    name: String,
    class_tab: SymbolClassTab,
    class_label: &'static str,
    venue: String,
    base_price: f64,
    is_live_match: bool,
}

fn extended_symbol_entries() -> Vec<DirectoryRow> {
    let mut rows: Vec<DirectoryRow> = default_symbol_directory()
        .unwrap_or_default()
        .into_iter()
        .map(|s| {
            let class_tab = match s.asset_class {
                AssetClass::Crypto => SymbolClassTab::Crypto,
                AssetClass::Stocks => SymbolClassTab::Stocks,
                AssetClass::Etfs => SymbolClassTab::Etfs,
                AssetClass::Forex => SymbolClassTab::Forex,
                AssetClass::Commodities => SymbolClassTab::Commodities,
            };
            DirectoryRow {
                id: s.id.as_str().to_owned(),
                ticker: s.ticker,
                name: s.name,
                class_tab,
                class_label: s.asset_class.label(),
                venue: s.venue.as_str().to_uppercase(),
                base_price: s.base_price,
                is_live_match: false,
            }
        })
        .collect();

    let extras = [
        ("BINANCE:BNBUSDT", "BNBUSDT", "BNB / Tether", SymbolClassTab::Crypto, "Crypto", "BINANCE", 620.0),
        ("BYBIT:BTCUSDT", "BTCUSDT", "Bitcoin / Tether (Bybit)", SymbolClassTab::Crypto, "Crypto", "BYBIT", 94_858.0),
        ("COINBASE:BTCUSDT", "BTCUSDT", "Bitcoin / Tether (Coinbase)", SymbolClassTab::Crypto, "Crypto", "COINBASE", 94_858.0),
        ("OKX:ETHUSDT", "ETHUSDT", "Ethereum / Tether (OKX)", SymbolClassTab::Crypto, "Crypto", "OKX", 3_421.5),
        ("KRAKEN:SOLUSDT", "SOLUSDT", "Solana / Tether (Kraken)", SymbolClassTab::Crypto, "Crypto", "KRAKEN", 218.7),
        ("BINANCE:DOGEUSDT", "DOGEUSDT", "Dogecoin / Tether", SymbolClassTab::Memecoins, "Memecoins", "BINANCE", 0.342),
        ("BINANCE:PEPEUSDT", "PEPEUSDT", "Pepe / Tether", SymbolClassTab::Memecoins, "Memecoins", "BINANCE", 0.000019),
        ("NASDAQ:AMD", "AMD", "Advanced Micro Devices", SymbolClassTab::Stocks, "Stocks", "NASDAQ", 135.0),
        ("NASDAQ:PLTR", "PLTR", "Palantir Technologies", SymbolClassTab::Stocks, "Stocks", "NASDAQ", 75.0),
        ("NASDAQ:QQQ", "QQQ", "Invesco QQQ Trust ETF", SymbolClassTab::Etfs, "ETFs", "NASDAQ", 518.0),
        ("INDEX:SPX", "SPX", "S&P 500 Composite Index", SymbolClassTab::Indices, "Indices", "INDEX", 6_048.0),
        ("INDEX:NDX", "NDX", "Nasdaq 100 Index", SymbolClassTab::Indices, "Indices", "INDEX", 21_480.0),
        ("INDEX:DJI", "DJI", "Dow Jones Industrial Average", SymbolClassTab::Indices, "Indices", "INDEX", 43_800.0),
        ("INDEX:VIX", "VIX", "CBOE Volatility Index", SymbolClassTab::Indices, "Indices", "INDEX", 15.8),
        ("INDEX:DXY", "DXY", "US Dollar Currency Index", SymbolClassTab::Indices, "Indices", "INDEX", 106.85),
        ("FX:GBPUSD", "GBPUSD", "British Pound / US Dollar", SymbolClassTab::Forex, "Forex", "FX", 1.268),
        ("FX:USDJPY", "USDJPY", "US Dollar / Japanese Yen", SymbolClassTab::Forex, "Forex", "FX", 153.5),
        ("FX:EURJPY", "EURJPY", "Euro / Japanese Yen", SymbolClassTab::Forex, "Forex", "FX", 162.4),
        ("COMMODITY:XAGUSD", "XAGUSD", "Silver Spot / US Dollar", SymbolClassTab::Commodities, "Commodities", "COMMODITY", 31.2),
        ("COMMODITY:WTI", "WTI", "WTI Crude Oil Futures", SymbolClassTab::Commodities, "Commodities", "COMMODITY", 69.5),
        ("BOND:US10Y", "US10Y", "US 10-Year Treasury Yield", SymbolClassTab::Bonds, "Bonds", "BOND", 4.38),
        ("BOND:US30Y", "US30Y", "US 30-Year Treasury Yield", SymbolClassTab::Bonds, "Bonds", "BOND", 4.58),
        ("BOND:US02Y", "US02Y", "US 2-Year Treasury Yield", SymbolClassTab::Bonds, "Bonds", "BOND", 4.21),
        ("CME:ES1", "ES1!", "E-Mini S&P 500 Futures", SymbolClassTab::Futures, "Futures", "CME", 6_062.5),
        ("CME:NQ1", "NQ1!", "E-Mini Nasdaq-100 Futures", SymbolClassTab::Futures, "Futures", "CME", 21_540.0),
    ];

    for (id, ticker, name, tab, cls, venue, px_val) in extras {
        if !rows.iter().any(|r| r.id == id) {
            rows.push(DirectoryRow {
                id: id.to_owned(),
                ticker: ticker.to_owned(),
                name: name.to_owned(),
                class_tab: tab,
                class_label: cls,
                venue: venue.to_owned(),
                base_price: px_val,
                is_live_match: false,
            });
        }
    }
    rows
}

fn merged_symbol_directory_rows(view: &GalerWorkstationView) -> Vec<DirectoryRow> {
    let mut rows = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for live_sym in &view.live_search_results {
        let sid = live_sym.instrument.as_str().to_owned();
        if seen.insert(sid.clone()) {
            let class_tab = SymbolClassTab::from_asset_class_str(&live_sym.asset_class);
            let venue = if live_sym.venue.is_empty() {
                live_sym.exchange.to_uppercase()
            } else {
                live_sym.venue.to_uppercase()
            };
            rows.push(DirectoryRow {
                id: sid,
                ticker: live_sym.ticker.clone(),
                name: live_sym.name.clone(),
                class_tab,
                class_label: class_tab.label(),
                venue,
                base_price: live_sym.price.unwrap_or(0.0),
                is_live_match: true,
            });
        }
    }

    for entry in extended_symbol_entries() {
        if seen.insert(entry.id.clone()) {
            rows.push(entry);
        }
    }

    rows
}

fn alt_venues_for(symbol_id: &str) -> Vec<(&'static str, String)> {
    let ticker = symbol_id
        .split_once(':')
        .map_or(symbol_id, |(_, t)| t);
    if ticker.ends_with("USDT") || ticker.ends_with("USDC") {
        vec![
            ("Binance · Spot", format!("BINANCE:{ticker}")),
            ("Bybit · Spot", format!("BYBIT:{ticker}")),
            ("OKX · Spot", format!("OKX:{ticker}")),
            ("Kraken · Spot", format!("KRAKEN:{ticker}")),
            ("Coinbase · Spot", format!("COINBASE:{ticker}")),
        ]
    } else if symbol_id.starts_with("FX:") || (ticker.len() == 6 && ticker.bytes().all(|b| b.is_ascii_alphabetic())) {
        vec![
            ("FX Global Spot", format!("FX:{ticker}")),
            ("CME FX Spot+", format!("CME:{ticker}")),
        ]
    } else if symbol_id.starts_with("INDEX:") || symbol_id.starts_with("BOND:") || symbol_id.starts_with("COMMODITY:") {
        vec![("Global Live Feed", symbol_id.to_owned())]
    } else {
        vec![
            ("NASDAQ Primary", format!("NASDAQ:{ticker}")),
            ("NYSE Arca", format!("NYSE:{ticker}")),
            ("CME Derivatives", format!("CME:{ticker}")),
        ]
    }
}

fn tool_hotkey(tool_id: &str) -> &'static str {
    match tool_id {
        "trendline" => "Alt+T",
        "hline" => "Alt+H",
        "vline" => "Alt+V",
        "ray" => "Alt+R",
        "fib-retracement" => "Alt+F",
        "rect" => "Alt+B",
        "long-position" => "Alt+L",
        "short-position" => "Alt+S",
        "text" => "Alt+X",
        "brush" => "Alt+P",
        _ => "",
    }
}

fn indicator_matches_tab(
    slug: &str,
    category: &str,
    tab: IndicatorCategoryTab,
    favorites: &[String],
) -> bool {
    match tab {
        IndicatorCategoryTab::All => true,
        IndicatorCategoryTab::Favorites => favorites.iter().any(|f| f == slug),
        IndicatorCategoryTab::MyScripts => false,
        IndicatorCategoryTab::Basic => {
            matches!(
                slug,
                "ema-9" | "ema-20" | "ema-50" | "ema-200" | "sma-20" | "sma-50" | "sma-200" | "vwap" | "rsi-14" | "macd"
            )
        }
        IndicatorCategoryTab::OrderFlow => {
            matches!(slug, "vwap" | "cvd" | "obv" | "mfi-14" | "smc-swings" | "smc-fvg" | "smc-ob")
        }
        IndicatorCategoryTab::Trend => category.eq_ignore_ascii_case("trend"),
        IndicatorCategoryTab::Momentum => category.eq_ignore_ascii_case("momentum"),
        IndicatorCategoryTab::Volatility => category.eq_ignore_ascii_case("volatility"),
        IndicatorCategoryTab::Volume => {
            category.eq_ignore_ascii_case("volume")
                || category.eq_ignore_ascii_case("liquidity")
                || matches!(slug, "vwap" | "obv" | "cvd" | "mfi-14")
        }
        IndicatorCategoryTab::Structure => category.eq_ignore_ascii_case("structure"),
    }
}

/// Applies full GPUI scroll + pointer occlusion to a modal card, dropdown popover, or floating bar
/// so mouse-wheel scrolling and pointer movement inside overlays NEVER bleed through to the chart.
fn isolate_overlay_surface(el: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    el.occlude()
        .on_scroll(|_, _, cx| {
            cx.stop_propagation();
        })
        .on_mouse_move(|_, _, cx| {
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Right, |_, _, cx| {
            cx.stop_propagation();
        })
}

/// Computes the exact filtered list of instrument IDs currently visible in Symbol Search
/// (shared between `render_symbol_search_modal` and keyboard `↑`/`↓`/`Enter` navigation).
pub(crate) fn filtered_symbol_search_ids(view: &GalerWorkstationView) -> Vec<String> {
    let query = view.inputs.get(InputTarget::SymbolSearch).trim().to_lowercase();
    let active_tab = view.symbol_tab;
    let venue_filter = view.symbol_venue_filter.as_str();
    merged_symbol_directory_rows(view)
        .into_iter()
        .filter(|r| active_tab == SymbolClassTab::All || r.class_tab == active_tab)
        .filter(|r| venue_filter == "All venues" || r.venue.eq_ignore_ascii_case(venue_filter))
        .filter(|r| {
            query.is_empty()
                || r.is_live_match
                || r.id.to_lowercase().contains(&query)
                || r.ticker.to_lowercase().contains(&query)
                || r.name.to_lowercase().contains(&query)
        })
        .map(|r| r.id)
        .collect()
}

fn close_all_popovers(this: &mut GalerWorkstationView) {
    this.active_popover = None;
    this.drawing_flyout_anchor_y = None;
    this.price_axis_action = None;
    this.symbol_search_cursor = 0;
    this.inputs.clear(InputTarget::DrawingFlyoutSearch);
    this.focused_input = None;
    this.model_picker_perms_open = false;
    this.signin_dropdown_open = false;
    this.show_settings_modal = false;
    this.show_palette_modal = false;
    this.show_tray_popover = false;
    this.show_symbol_modal = false;
    this.show_indicators_modal = false;
}

pub(crate) fn drawing_flyout_top_y(group: &str, captured_anchor_y: Option<f32>) -> f32 {
    captured_anchor_y
        .unwrap_or_else(|| GalerWorkstationView::drawing_group_default_y(group))
        .clamp(78.0, 340.0)
}

fn permission_mode_icon(mode: RuntimePermissionMode) -> IconKind {
    match mode {
        RuntimePermissionMode::PlanOnly => IconKind::Eye,
        RuntimePermissionMode::ApprovalRequired => IconKind::Lock,
        RuntimePermissionMode::AutoAcceptEdits => IconKind::PenLine,
        RuntimePermissionMode::FullAccess => IconKind::ShieldOff,
    }
}

fn format_tick_label(tick: f64) -> String {
    if tick >= 1.0 && (tick - tick.round()).abs() < 1e-6 {
        format!("{tick:.0}")
    } else if tick >= 0.1 && ((tick * 10.0) - (tick * 10.0).round()).abs() < 1e-6 {
        format!("{tick:.1}")
    } else {
        format!("{tick:.2}")
    }
}

fn setting_switch_row(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    pal: ThemePalette,
    on_toggle: impl Fn(&mut GalerWorkstationView, &mut Context<GalerWorkstationView>) + 'static,
    cx: &mut Context<GalerWorkstationView>,
) -> AnyElement {
    let row = motion::interactive_outlined(
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(7.0))
            .bg(to_gpui_rgba(pal.bg))
            .border_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .cursor_pointer(),
        pal.bg,
        pal.border_faint,
        pal,
    );
    row.on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            on_toggle(this, cx);
        }),
    )
    .child(
        div()
            .text_size(px(11.5))
            .text_color(to_gpui_rgba(pal.fg))
            .child(label),
    )
    .child(motion::spring_toggle_visual(
        ("sw-tog", motion::fnv_hash_str(id)),
        enabled,
        28.0,
        16.0,
        12.0,
        pal.accent,
        pal.border_strong,
        Rgba8::rgb(255, 255, 255),
    ))
    .into_any_element()
}

const fn with_alpha(c: Rgba8, alpha: u8) -> Rgba8 {
    Rgba8::rgba(c.r, c.g, c.b, alpha)
}

fn t3_emerald(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgb(52, 211, 153)
    } else {
        Rgba8::rgb(16, 138, 96)
    }
}

fn t3_amber(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgb(234, 179, 8)
    } else {
        Rgba8::rgb(180, 120, 6)
    }
}

const fn t3_blue() -> Rgba8 {
    Rgba8::rgb(59, 130, 246)
}

fn t3_rose_text(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgb(248, 113, 113)
    } else {
        Rgba8::rgb(200, 42, 42)
    }
}

const fn t3_rose_bg() -> Rgba8 {
    Rgba8::rgba(239, 68, 68, 32)
}

fn t3_card_bg(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::from_hex(0x17181C)
    } else {
        pal.surface
    }
}

fn t3_soft_fill(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::from_hex(0x1E1F25)
    } else {
        pal.selected_bg
    }
}

fn workflow_tone_color(tone: WorkflowTone, pal: ThemePalette) -> Rgba8 {
    match tone {
        WorkflowTone::Input => t3_amber(pal),
        WorkflowTone::Working => t3_blue(),
        WorkflowTone::Done => t3_emerald(pal),
        WorkflowTone::Failed => t3_rose_text(pal),
        WorkflowTone::Quiet => pal.fg_muted,
    }
}

fn thread_status_color(status: ThreadStatus, pal: ThemePalette) -> Rgba8 {
    match status {
        ThreadStatus::Idle => pal.fg_muted,
        ThreadStatus::Working => t3_blue(),
        ThreadStatus::NeedsApproval | ThreadStatus::Paused => t3_amber(pal),
        ThreadStatus::Completed => t3_emerald(pal),
    }
}

const fn thread_status_label(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "Idle",
        ThreadStatus::Working => "Working",
        ThreadStatus::NeedsApproval => "Needs approval",
        ThreadStatus::Completed => "Completed",
        ThreadStatus::Paused => "Paused",
    }
}

fn step_status_color(status: WorkflowStepStatus, pal: ThemePalette) -> Rgba8 {
    match status {
        WorkflowStepStatus::Completed => t3_emerald(pal),
        WorkflowStepStatus::Running => t3_amber(pal),
        WorkflowStepStatus::Failed => t3_rose_text(pal),
        WorkflowStepStatus::Pending => pal.fg_muted,
    }
}

const fn permission_mode_detail(mode: RuntimePermissionMode) -> &'static str {
    match mode {
        RuntimePermissionMode::PlanOnly => {
            "Read-only sandbox: zero paper fills, drawings, or workspace mutations can run."
        }
        RuntimePermissionMode::ApprovalRequired => {
            "Pauses with an inline approval bar before paper fills or workspace edits."
        }
        RuntimePermissionMode::AutoAcceptEdits => {
            "Auto-applies chart drawings, indicators, and Pine scripts; financial orders still pause for approval."
        }
        RuntimePermissionMode::FullAccess => {
            "Autonomously executes paper fills, chart drawings, and multi-agent workflows."
        }
    }
}

const fn effort_row_label(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Minimal => "Minimal",
        ReasoningEffort::Low => "Low",
        ReasoningEffort::Medium => "Medium",
        ReasoningEffort::High => "High",
        ReasoningEffort::XHigh => "Extra High",
        ReasoningEffort::Max => "Max",
        ReasoningEffort::Ultrathink => "Ultrathink",
    }
}

fn sync_provider_settings_inputs(this: &mut GalerWorkstationView, provider_id: &str) {
    if let Some(p) = this.orchestrator.providers.iter().find(|p| p.id == provider_id) {
        let label = p.label.clone();
        let bin_override = p.binary_path_override.clone().unwrap_or_default();
        let launch_args = p.launch_args.clone();
        this.inputs.set(InputTarget::ProviderDisplayName, label);
        this.inputs.set(InputTarget::ProviderBinaryPath, bin_override);
        this.inputs.set(InputTarget::ProviderLaunchArgs, launch_args);
    }
    this.inputs.clear(InputTarget::ProviderModelFilter);
    this.inputs.clear(InputTarget::ProviderCustomModelSlug);
    this.inputs.clear(InputTarget::ProviderEnvKey);
    this.inputs.clear(InputTarget::ProviderEnvValue);
    this.show_add_custom_model = false;
    this.show_add_env_var = false;
    this.signin_dropdown_open = false;
}

fn render_cap_pill(label: &'static str, accent: bool, pal: ThemePalette) -> AnyElement {
    let (bg, fg, border) = if accent {
        (with_alpha(t3_blue(), 34), t3_blue(), with_alpha(t3_blue(), 90))
    } else {
        (t3_soft_fill(pal), pal.fg_muted, pal.border_faint)
    };
    div()
        .px(px(4.5))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(to_gpui_rgba(bg))
        .border_1()
        .border_color(to_gpui_rgba(border))
        .text_size(px(9.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(to_gpui_rgba(fg))
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(label)
        .into_any_element()
}

struct ModelPickerRowSpec {
    row_id: String,
    fav_id: String,
    provider_id: String,
    provider_label: String,
    model_id: String,
    model_name: String,
    sub_provider: Option<String>,
    is_selected: bool,
    is_cursor: bool,
    is_new: bool,
    is_favorite: bool,
}

fn render_model_picker_row(
    spec: ModelPickerRowSpec,
    pal: ThemePalette,
    cx: &mut Context<GalerWorkstationView>,
) -> AnyElement {
    let row_hover = if pal.scheme == ColorScheme::Dark {
        Rgba8::rgba(255, 255, 255, 22)
    } else {
        Rgba8::rgba(0, 0, 0, 15)
    };
    let is_sel = spec.is_selected;
    let is_cursor = spec.is_cursor;
    let pid = spec.provider_id.clone();
    let mid = spec.model_id.clone();
    let mname = spec.model_name.clone();
    let plabel = spec.provider_label.clone();
    let pid_fav = spec.provider_id.clone();
    let mid_fav = spec.model_id.clone();
    let mname_fav = spec.model_name.clone();

    let mut left = div()
        .flex()
        .items_center()
        .gap(px(7.0))
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(provider_logo(&spec.provider_id, 15.0, pal))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::NORMAL)
                .text_color(to_gpui_rgba(if is_sel || is_cursor {
                    pal.fg_bright
                } else {
                    pal.fg
                }))
                .whitespace_nowrap()
                .child(spec.model_name),
        );

    if is_sel {
        left = left.child(icon(IconKind::Check, 12.0, to_gpui_rgba(pal.fg_bright)));
    }
    if let Some(sub) = spec.sub_provider {
        left = left.child(
            div()
                .text_size(px(10.5))
                .text_color(to_gpui_rgba(with_alpha(pal.fg_muted, 180)))
                .whitespace_nowrap()
                .child(sub),
        );
    }
    if spec.is_new {
        left = left.child(render_cap_pill("NEW", true, pal));
    }

    let star_icon = if spec.is_favorite {
        IconKind::StarFilled
    } else {
        IconKind::Star
    };
    let star_col = if spec.is_favorite {
        pal.flare_warm
    } else {
        with_alpha(pal.fg_muted, 85)
    };
    let star_hover_bg = row_hover;
    let press_bg = motion::active_tint(Rgba8::rgba(0, 0, 0, 0), pal);

    // Exact T3 `ModelListRow`: transparent idle, subtle fill on keyboard focus or hover
    motion::tactile_active(
        div()
            .id(SharedString::from(spec.row_id))
            .h(px(30.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .when(is_cursor, |el| el.bg(to_gpui_rgba(row_hover)))
            .hover(move |s| s.bg(to_gpui_rgba(row_hover)))
            .cursor_pointer(),
        press_bg,
    )
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.orchestrator.select_provider_model(&pid, &mid);
            this.selected_provider_id = pid.clone();
            this.model_picker_perms_open = false;
            this.persist_orchestrator();
            this.status_banner = format!("Switched model to {mname} ({plabel})");
            cx.notify();
        }),
    )
    .child(left)
    .child(
        motion::tactile_active(
            div()
                .id(SharedString::from(spec.fav_id))
                .w(px(20.0))
                .h(px(20.0))
                .rounded(px(4.0))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(to_gpui_rgba(star_hover_bg)))
                .cursor_pointer(),
            press_bg,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let fav = this
                    .orchestrator
                    .toggle_model_favorite(&pid_fav, &mid_fav);
                this.persist_orchestrator();
                this.status_banner = if fav {
                    format!("Pinned {mname_fav} to Favorites")
                } else {
                    format!("Removed {mname_fav} from Favorites")
                };
                cx.notify();
            }),
        )
        .child(icon(star_icon, 11.5, to_gpui_rgba(star_col))),
    )
    .into_any_element()
}

struct ActiveModelCaps {
    model_name: String,
    model_opt: Option<AgentModelOption>,
    effort: ReasoningEffort,
    fast_mode: bool,
    service_tier: String,
    ultracode: bool,
    context_window_override: Option<String>,
    permission_mode: RuntimePermissionMode,
}

fn clip_str(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn t3_rose(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::from_hex(0xF87171)
    } else {
        Rgba8::from_hex(0xDC2626)
    }
}

fn render_t3_toggle_pill(
    id: SharedString,
    checked: bool,
    pal: ThemePalette,
    on_click: impl Fn(
        &mut GalerWorkstationView,
        &gpui::MouseDownEvent,
        &mut gpui::Window,
        &mut Context<GalerWorkstationView>,
    ) + 'static,
    cx: &mut Context<GalerWorkstationView>,
) -> AnyElement {
    let spring_key = ("t3-tog", motion::fnv_hash_str(id.as_ref()));
    let hover_ring = pal.border_strong;
    let active_ring = pal.fg_bright;
    div()
        .id(id)
        .rounded(px(99.0))
        .border_1()
        .border_color(to_gpui_rgba(Rgba8::rgba(0, 0, 0, 0)))
        .hover(move |s| s.border_color(to_gpui_rgba(hover_ring)))
        .active(move |s| s.border_color(to_gpui_rgba(active_ring)))
        .flex()
        .items_center()
        .flex_shrink_0()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, cx.listener(on_click))
        .child(motion::spring_toggle_visual(
            spring_key,
            checked,
            32.0,
            18.0,
            14.0,
            Rgba8::from_hex(0xC96BD8),
            pal.border_strong,
            Rgba8::from_hex(0xFFFFFF),
        ))
        .into_any_element()
}

fn workflow_chip_meta(workflow: &str, title: &str, pal: ThemePalette) -> (String, Rgba8, Rgba8) {
    let letters = match workflow {
        "liquidity-sweep-router" => "LS".to_owned(),
        "multi-venue-arb-monitor" => "MA".to_owned(),
        "regime-backtest-swarm" => "RB".to_owned(),
        _ => {
            let mut chars = String::new();
            for part in workflow.split(['-', '_', ' ']).filter(|s| !s.is_empty()).take(2) {
                if let Some(ch) = part.chars().next() {
                    chars.push(ch.to_ascii_uppercase());
                }
            }
            if chars.len() < 2 {
                for ch in title.chars().filter(|c| c.is_ascii_alphanumeric()) {
                    chars.push(ch.to_ascii_uppercase());
                    if chars.len() == 2 {
                        break;
                    }
                }
            }
            if chars.is_empty() {
                "WF".to_owned()
            } else {
                chars
            }
        }
    };

    let hash: usize = workflow
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(usize::from(b)));

    let (dark_bg, dark_fg, light_bg, light_fg) = match hash % 3 {
        0 => (
            Rgba8::rgba(99, 102, 241, 34),
            Rgba8::rgb(165, 180, 252),
            Rgba8::rgba(79, 70, 229, 24),
            Rgba8::rgb(67, 56, 202),
        ),
        1 => (
            Rgba8::rgba(56, 189, 248, 28),
            Rgba8::rgb(125, 211, 252),
            Rgba8::rgba(2, 132, 199, 22),
            Rgba8::rgb(3, 105, 161),
        ),
        _ => (
            Rgba8::rgba(52, 211, 153, 28),
            Rgba8::rgb(110, 231, 183),
            Rgba8::rgba(16, 185, 129, 22),
            Rgba8::rgb(4, 120, 87),
        ),
    };

    if pal.scheme == ColorScheme::Dark {
        (letters, dark_bg, dark_fg)
    } else {
        (letters, light_bg, light_fg)
    }
}

fn compact_age(raw: &str) -> String {
    raw.strip_suffix(" ago").unwrap_or(raw).to_owned()
}

fn render_permissions_segmented(
    id_prefix: &'static str,
    active_mode: RuntimePermissionMode,
    compact: bool,
    pal: ThemePalette,
    cx: &mut Context<GalerWorkstationView>,
) -> AnyElement {
    let track_bg = if pal.scheme == ColorScheme::Dark {
        Rgba8::from_hex(0x111215)
    } else {
        pal.surface
    };
    let active_fill = if pal.scheme == ColorScheme::Dark {
        Rgba8::from_hex(0x23252C)
    } else {
        pal.bg
    };

    let mut seg = div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(to_gpui_rgba(track_bg))
        .border_1()
        .border_color(to_gpui_rgba(pal.border_faint));

    for (idx, mode) in RuntimePermissionMode::ALL.into_iter().enumerate() {
        let sel = mode == active_mode;
        let base_bg = if sel { active_fill } else { track_bg };
        let mut btn = motion::interactive_pill(
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(base_bg))
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .text_size(px(if compact { 10.5 } else { 11.0 }))
                .font_weight(if sel {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(to_gpui_rgba(if sel {
                    pal.fg_bright
                } else {
                    pal.fg_muted
                }))
                .cursor_pointer(),
            base_bg,
            pal,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(t) = this.orchestrator.active_thread_mut() {
                    t.permission_mode = mode;
                }
                this.persist_orchestrator();
                this.status_banner = format!("Permissions switched to {} mode", mode.label());
                cx.notify();
            }),
        )
        .child(mode.short_label());

        btn = if compact {
            btn.py(px(3.5)).px(px(7.0))
        } else {
            btn.flex_1().py(px(5.0)).px(px(6.0))
        };

        seg = seg.child(btn);
    }
    seg.into_any_element()
}

/// Minimalist T3 Code horizontal progress dot track (`WorkflowRunTrack`).
fn render_workflow_dot_track(
    done: usize,
    is_active: bool,
    tone: WorkflowTone,
    slots: usize,
    pal: ThemePalette,
) -> AnyElement {
    let slot_count = slots.max(2);
    let filled = done.min(slot_count);
    let active_slot = if is_active {
        Some(filled.min(slot_count.saturating_sub(1)))
    } else {
        None
    };
    let tone_col = workflow_tone_color(tone, pal);

    let mut track = div()
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .h(px(10.0));

    for slot in 0..slot_count {
        let dot: AnyElement = if active_slot == Some(slot) {
            div()
                .w(px(7.0))
                .h(px(7.0))
                .rounded(px(99.0))
                .bg(to_gpui_rgba(with_alpha(tone_col, 64)))
                .border_1()
                .border_color(to_gpui_rgba(tone_col))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(
                    div()
                        .w(px(3.0))
                        .h(px(3.0))
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(tone_col)),
                )
                .into_any_element()
        } else if slot < filled {
            div()
                .w(px(5.0))
                .h(px(5.0))
                .rounded(px(99.0))
                .bg(to_gpui_rgba(pal.fg_soft))
                .flex_shrink_0()
                .into_any_element()
        } else {
            div()
                .w(px(5.0))
                .h(px(5.0))
                .rounded(px(99.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex_shrink_0()
                .into_any_element()
        };

        track = track.child(dot);

        if slot + 1 < slot_count {
            track = track.child(
                div()
                    .flex_1()
                    .h(px(1.0))
                    .bg(to_gpui_rgba(pal.border)),
            );
        }
    }

    track.into_any_element()
}

fn short_symbol(symbol: &str) -> String {
    symbol.split(':').nth(1).unwrap_or(symbol).to_owned()
}

const QUANT_COLUMN_WIDTH_PX: f32 = 312.0;

/// Computes the horizontal anchor position for a chart-area popover inside `galer-root`.
/// When the `312px` left Quant Chat column is open (`quant_open && !quant_on_right`),
/// chart toolbar and left-drawing-rail dropdowns shift right by `312.0` px so they anchor
/// directly beneath their toolbar triggers instead of floating over Quant Chat.
pub(crate) fn chart_popover_left_x(quant_open: bool, quant_on_right: bool, base_x: f32) -> f32 {
    let quant_offset = if quant_open && !quant_on_right {
        QUANT_COLUMN_WIDTH_PX
    } else {
        0.0
    };
    quant_offset + base_x
}

/// Computes a chart-toolbar dropdown X coordinate accounting for both the left Quant column
/// and any added/removed pinned timeframe chips relative to the default 6-chip strip.
pub(crate) fn toolbar_popover_left_x(
    quant_open: bool,
    quant_on_right: bool,
    pinned_tf_count: usize,
    base_x: f32,
) -> f32 {
    let tf_delta = (pinned_tf_count as f32 - 6.0) * 32.0;
    let adjusted = (base_x + tf_delta).max(12.0);
    chart_popover_left_x(quant_open, quant_on_right, adjusted)
}

impl GalerWorkstationView {
    fn chart_toolbar_popover_x(&self, base_x: f32, adjust_for_pinned_tfs: bool) -> f32 {
        let quant_open = self.engine.workspace.quant_chat_open;
        let quant_on_right = self.engine.workspace.quant_on_right;
        if adjust_for_pinned_tfs {
            let pinned_count = if self.engine.workspace.timeframe_favorites.is_empty() {
                6
            } else {
                self.engine.workspace.timeframe_favorites.len()
            };
            toolbar_popover_left_x(quant_open, quant_on_right, pinned_count, base_x)
        } else {
            chart_popover_left_x(quant_open, quant_on_right, base_x)
        }
    }

    fn chart_left_rail_popover_x(&self) -> f32 {
        let rail_base = if self.engine.workspace.drawing_rail_collapsed {
            30.0
        } else {
            54.0
        };
        chart_popover_left_x(
            self.engine.workspace.quant_chat_open,
            self.engine.workspace.quant_on_right,
            rail_base,
        )
    }

    fn quant_right_popover_offset(&self) -> f32 {
        let dock_w = if self.engine.workspace.right_dock_open {
            296.0
        } else {
            0.0
        };
        dock_w + 58.0
    }

    /// Renders the currently active floating dropdown, flyout, or modal popover (if any).
    pub fn render_active_popover(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let kind = self.active_popover.as_ref()?;
        Some(self.render_popover_kind(kind, pal, cx))
    }

    /// Renders a specific `PopoverKind` wrapped in a click-outside-to-close backdrop.
    pub(crate) fn render_popover_kind(
        &self,
        kind: &PopoverKind,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_modal = kind.is_modal();
        let is_dark = pal.scheme == ColorScheme::Dark;
        let anim_key = motion::popover_anim_key(kind);

        let surface: Option<gpui::Stateful<gpui::Div>> = match kind {
            PopoverKind::SymbolSearch => Some(self.render_symbol_search_modal(pal, cx)),
            PopoverKind::CompareSymbol => Some(self.render_compare_modal(pal, cx)),
            PopoverKind::TimeframeMenu => Some(self.render_timeframe_menu(pal, cx)),
            PopoverKind::ChartStyleMenu => Some(self.render_chart_style_menu(pal, cx)),
            PopoverKind::LayoutMenu => Some(self.render_layout_menu(pal, cx)),
            PopoverKind::IndicatorsModal => Some(self.render_indicators_modal(pal, cx)),
            PopoverKind::FavoriteIndicatorsMenu => Some(self.render_fav_indicators_menu(pal, cx)),
            PopoverKind::IndicatorTemplatesMenu => Some(self.render_templates_menu(pal, cx)),
            PopoverKind::WorkspacesMenu => Some(self.render_workspaces_menu(pal, cx)),
            PopoverKind::DrawingGroupFlyout(group) => {
                Some(self.render_drawing_group_flyout(group, pal, cx))
            }
            PopoverKind::MagnetMenu => Some(self.render_magnet_menu(pal, cx)),
            PopoverKind::OrderBookVenueMenu => Some(self.render_ob_venue_menu(pal, cx)),
            PopoverKind::OrderBookTickMenu => Some(self.render_ob_tick_menu(pal, cx)),
            PopoverKind::OrderBookSettingsMenu => Some(self.render_ob_settings_menu(pal, cx)),
            PopoverKind::WatchlistViewMenu => Some(self.render_watchlist_view_menu(pal, cx)),
            PopoverKind::QuantChatOptionsMenu => Some(self.render_quant_options_menu(pal, cx)),
            PopoverKind::QuantModelMenu => Some(self.render_quant_model_menu(pal, cx)),
            PopoverKind::QuantPermissionsMenu => Some(self.render_quant_permissions_menu(pal, cx)),
            PopoverKind::QuantAttachmentsMenu => Some(self.render_quant_attachments_menu(pal, cx)),
            PopoverKind::QuantQuickActionsMenu => {
                Some(self.render_quant_quick_actions_menu(pal, cx))
            }
            PopoverKind::ChartSettingsModal => Some(self.render_chart_settings_modal(pal, cx)),
            PopoverKind::ConnectAgentModal => Some(self.render_connect_agent_modal(pal, cx)),
            PopoverKind::WorkflowsModal => Some(self.render_workflows_modal(pal, cx)),
            PopoverKind::CommandPalette => Some(self.render_command_palette_modal(pal, cx)),
            PopoverKind::TrayPopover => Some(self.render_tray_popover(pal, cx)),
            PopoverKind::IndicatorParamsPopover(slug) => {
                Some(self.render_indicator_params_popover(slug, pal, cx))
            }
            PopoverKind::ProviderSignInMenu(pid) => {
                Some(self.render_provider_signin_menu(pid, pal, cx))
            }
            PopoverKind::UpdatePopover => Some(self.render_update_popover(pal, cx)),
            PopoverKind::GoToDateModal => Some(self.render_go_to_date_modal(pal, cx)),
            PopoverKind::TimezoneMenu => Some(self.render_timezone_menu(pal, cx)),
            PopoverKind::PriceAxisActionMenu => self.render_price_axis_action_menu(pal, cx),
        };

        let content: AnyElement = match surface {
            Some(panel) if is_modal => motion::animate_enter_y_elevated(
                ("pop-in", anim_key),
                8.0,
                motion::DUR_ENTER,
                motion::surface_shadow_xl(is_dark),
                panel,
            )
            .into_any_element(),
            Some(panel) if matches!(kind, PopoverKind::DrawingGroupFlyout(_)) => {
                motion::animate_enter_x_elevated(
                    ("pop-in", anim_key),
                    -8.0,
                    motion::DUR_NORMAL,
                    motion::surface_shadow_lg(is_dark),
                    panel,
                )
                .into_any_element()
            }
            Some(panel) => motion::animate_enter_y_elevated(
                ("pop-in", anim_key),
                5.0,
                motion::DUR_NORMAL,
                motion::surface_shadow_lg(is_dark),
                panel,
            )
            .into_any_element(),
            None => div().into_any_element(),
        };

        let mut backdrop = div()
            .id("popover-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_move(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    close_all_popovers(this);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    close_all_popovers(this);
                    cx.notify();
                }),
            );

        if is_modal {
            backdrop = backdrop
                .flex()
                .items_center()
                .justify_center()
                .child(motion::animate_fade(
                    ("pop-bg", anim_key),
                    motion::DUR_BACKDROP,
                    div()
                        .absolute()
                        .inset_0()
                        .bg(to_gpui_rgba(Rgba8::rgba(0, 0, 0, 145))),
                ));
        }

        backdrop.child(content).into_any_element()
    }

    // 1. Symbol Search Modal
    fn render_symbol_search_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let query = self.inputs.get(InputTarget::SymbolSearch).trim().to_lowercase();
        let active_tab = self.symbol_tab;
        let venue_filter = self.symbol_venue_filter.as_str();
        let watchlist_syms: Vec<String> = self
            .engine
            .workspace
            .watchlists
            .first()
            .map(|w| w.symbols.iter().map(|s| s.as_str().to_owned()).collect())
            .unwrap_or_default();

        let all_rows = merged_symbol_directory_rows(self);
        let filtered: Vec<DirectoryRow> = all_rows
            .iter()
            .filter(|r| active_tab == SymbolClassTab::All || r.class_tab == active_tab)
            .filter(|r| {
                venue_filter == "All venues" || r.venue.eq_ignore_ascii_case(venue_filter)
            })
            .filter(|r| {
                query.is_empty()
                    || r.is_live_match
                    || r.id.to_lowercase().contains(&query)
                    || r.ticker.to_lowercase().contains(&query)
                    || r.name.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let cursor_idx = if filtered.is_empty() {
            0
        } else {
            self.symbol_search_cursor.min(filtered.len().saturating_sub(1))
        };
        let preview_id = if filtered.iter().any(|r| r.id == self.selected_symbol_preview) {
            self.selected_symbol_preview.clone()
        } else {
            filtered
                .get(cursor_idx)
                .or_else(|| filtered.first())
                .map(|r| r.id.clone())
                .unwrap_or_else(|| "BINANCE:BTCUSDT".to_owned())
        };
        let preview_row = filtered
            .iter()
            .find(|r| r.id == preview_id)
            .or_else(|| all_rows.iter().find(|r| r.id == preview_id));

        // Class filter pills
        let mut tab_strip = div().flex().flex_wrap().gap(px(4.0));
        for (idx, tab) in SymbolClassTab::ALL.into_iter().enumerate() {
            let sel = tab == active_tab;
            let pill_base = div()
                .id(SharedString::from(format!("sym-tab-{idx}")))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(99.0))
                .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                .border_1()
                .border_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.border }))
                .text_size(px(11.0))
                .font_weight(if sel { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                .cursor_pointer();
            let pill = if sel {
                motion::interactive_primary_btn(pill_base, pal.fg_bright)
            } else {
                motion::interactive_outlined(pill_base, pal.bg, pal.border, pal)
            };
            tab_strip = tab_strip.child(
                pill.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.symbol_tab = tab;
                        cx.notify();
                    }),
                )
                .child(tab.label()),
            );
        }

        // Venue filter chips (includes all 5 live crypto venues + global TradFi exchanges)
        let venues = [
            "All venues",
            "BINANCE",
            "BYBIT",
            "OKX",
            "KRAKEN",
            "COINBASE",
            "NASDAQ",
            "NYSE",
            "FX",
            "INDEX",
            "CME",
        ];
        let mut venue_strip = div().flex().flex_wrap().gap(px(4.0));
        for (idx, v) in venues.into_iter().enumerate() {
            let sel = venue_filter.eq_ignore_ascii_case(v);
            let base_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            venue_strip = venue_strip.child(
                motion::interactive_pill(
                    div()
                        .id(SharedString::from(format!("sym-ven-{idx}")))
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(base_bg))
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_muted }))
                        .cursor_pointer(),
                    base_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.symbol_venue_filter = v.to_owned();
                        cx.notify();
                    }),
                )
                .child(v),
            );
        }

        // Left symbol list — full scrollable GPUI container (no artificial 11-row truncation!)
        let mut list = div()
            .id("sym-search-list")
            .flex()
            .flex_col()
            .flex_1()
            .h(px(300.0))
            .min_h(px(0.0))
            .gap(px(3.0))
            .pr(px(6.0))
            .overflow_y_scroll();

        for (idx, row) in filtered.iter().enumerate() {
            let sid = row.id.clone();
            let sid_star = row.id.clone();
            let sid_prev = row.id.clone();
            let in_wl = watchlist_syms.iter().any(|s| s == &row.id);
            let is_prev = idx == cursor_idx || row.id == preview_id;
            let live_q = self.engine.live_quote(&row.id);
            let quote = self.engine.quotes.get(&row.id);
            let last_px = live_q
                .map(|q| q.price)
                .or_else(|| quote.map(|q| q.last))
                .unwrap_or(row.base_price);
            let pct = live_q
                .map(|q| q.change_pct)
                .or_else(|| quote.map(|q| q.change_pct))
                .unwrap_or(0.0);
            let px_text = if last_px > 0.0 && last_px.is_finite() {
                format_price(last_px)
            } else {
                "—".to_owned()
            };

            let row_bg = if is_prev { pal.selected_bg } else { pal.bg };
            let row_border = if is_prev {
                pal.border_strong
            } else {
                pal.border_faint
            };
            list = list.child(
                motion::interactive_outlined(
                    div()
                        .id(SharedString::from(format!("sym-row-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .border_1()
                        .border_color(to_gpui_rgba(row_border))
                        .cursor_pointer(),
                    row_bg,
                    row_border,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.selected_symbol_preview = sid.clone();
                        close_all_popovers(this);
                        this.dispatch_command("chart:setSymbol", json!({ "symbol": sid }), cx);
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            motion::interactive_pill(
                                div()
                                    .id(SharedString::from(format!("sym-star-{idx}")))
                                    .p(px(2.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer(),
                                Rgba8::rgba(0, 0, 0, 0),
                                pal,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let key = if in_wl { "removeSymbol" } else { "addSymbol" };
                                    this.dispatch_command(
                                        "watchlist:config",
                                        json!({ key: sid_star }),
                                        cx,
                                    );
                                }),
                            )
                            .child(icon(
                                IconKind::Star,
                                12.0,
                                to_gpui_rgba(if in_wl {
                                    pal.flare_warm
                                } else {
                                    pal.fg_muted
                                }),
                            )),
                        )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                                    .child(row.ticker.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.0))
                                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                                    .child(row.name.clone()),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                    .child(px_text),
                            )
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(if pct >= 0.0 {
                                        pal.up
                                    } else {
                                        pal.down
                                    }))
                                    .child(format!("{pct:+.2}%")),
                            )
                            .child(
                                motion::interactive_pill(
                                    div()
                                        .id(SharedString::from(format!("sym-inspect-{idx}")))
                                        .px(px(5.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .cursor_pointer(),
                                    pal.surface_elev,
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.selected_symbol_preview = sid_prev.clone();
                                        cx.notify();
                                    }),
                                )
                                .child(row.venue.clone()),
                            ),
                    ),
            );
        }

        // Right Symbol Details card ("Also trades as" quick-switch venues)
        let mut details = div()
            .w(px(224.0))
            .p(px(10.0))
            .rounded(px(9.0))
            .bg(to_gpui_rgba(pal.bg))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Symbol details"),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child(
                        preview_row
                            .map(|r| r.ticker.clone())
                            .unwrap_or_else(|| preview_id.clone()),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .child(
                        preview_row
                            .map(|r| format!("{} · {}", r.name, r.class_label))
                            .unwrap_or_else(|| "Multi-venue instrument".to_owned()),
                    ),
            )
            .child(div().h(px(1.0)).bg(to_gpui_rgba(pal.border_faint)))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Also trades as"),
            );

        for (v_idx, (v_label, alt_id)) in alt_venues_for(&preview_id).into_iter().enumerate() {
            let switch_id = alt_id.clone();
            details = details.child(
                motion::interactive_outlined(
                    div()
                        .id(SharedString::from(format!("sym-alt-{v_idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .text_size(px(10.5))
                        .cursor_pointer(),
                    pal.surface_elev,
                    pal.border_faint,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command(
                            "chart:setSymbol",
                            json!({ "symbol": switch_id }),
                            cx,
                        );
                    }),
                )
                .child(div().text_color(to_gpui_rgba(pal.fg_bright)).child(v_label))
                .child(div().text_color(to_gpui_rgba(pal.quant_text)).child("Open →")),
            );
        }

        isolate_overlay_surface(
            div()
                .id("modal-symbol-search")
                .w(px(740.0))
                .max_h(px(560.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(9.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(icon(IconKind::Search, 14.0, to_gpui_rgba(pal.fg_bright)))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Symbol Search"),
                            )
                            .when(self.live_search_loading, |el| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(99.0))
                                        .bg(to_gpui_rgba(pal.selected_bg))
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.accent_bright))
                                        .child("Searching global markets…"),
                                )
                            })
                            .when(
                                !self.live_search_loading && !self.live_search_results.is_empty(),
                                |el| {
                                    el.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(99.0))
                                            .bg(to_gpui_rgba(pal.selected_bg))
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(pal.up_text))
                                            .child(format!(
                                                "LIVE · {} matches",
                                                self.live_search_results.len()
                                            )),
                                    )
                                },
                            ),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("sym-search-x")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            )
            .child(render_text_input(
                self,
                "in-symbol-search",
                InputTarget::SymbolSearch,
                "Search ANY global ticker (e.g. AMD, PLTR, SOLUSDT, XAUUSD, EURJPY, BBRI.JK)...",
                pal,
                false,
                cx,
            ))
            .child(tab_strip)
            .child(venue_strip)
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .min_h(px(280.0))
                    .child(list)
                    .child(details),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(format!("{} instruments matched", filtered.len()))
                    .child("↑↓ Navigate · ↵ Select · Esc Close"),
            )
    }

    // 2. Compare Symbol Modal
    fn render_compare_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let query = self.inputs.get(InputTarget::CompareSearch).trim().to_lowercase();
        let active_compares = self
            .engine
            .workspace
            .active_cell()
            .map(|c| c.compares.clone())
            .unwrap_or_default();

        let mut active_strip = div().flex().flex_wrap().gap(px(5.0));
        if active_compares.is_empty() {
            active_strip = active_strip.child(
                div()
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("No active comparison overlays on this chart."),
            );
        } else {
            for (idx, cmp) in active_compares.iter().enumerate() {
                let rem_id = cmp.symbol.as_str().to_owned();
                active_strip = active_strip.child(
                    div()
                        .id(SharedString::from(format!("cmp-act-{idx}")))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border))
                        .text_size(px(11.0))
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded(px(99.0))
                                .bg(hex_color(cmp.color_hex)),
                        )
                        .child(
                            div()
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(cmp.symbol.symbol_part().to_owned()),
                        )
                        .child(
                            motion::interactive_pill(
                                div()
                                    .id(SharedString::from(format!("cmp-rem-{idx}")))
                                    .px(px(3.0))
                                    .rounded(px(4.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .cursor_pointer(),
                                Rgba8::rgba(0, 0, 0, 0),
                                pal,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_command(
                                        "chart:removeCompare",
                                        json!({ "symbol": rem_id }),
                                        cx,
                                    );
                                }),
                            )
                            .child("×"),
                        ),
                );
            }
        }

        let cmp_pool = merged_symbol_directory_rows(self);
        let cmp_tab = self.symbol_tab;
        let mut cmp_tab_strip = div().flex().flex_wrap().gap(px(4.0));
        for (idx, tab) in [
            SymbolClassTab::All,
            SymbolClassTab::Crypto,
            SymbolClassTab::Stocks,
            SymbolClassTab::Forex,
            SymbolClassTab::Indices,
            SymbolClassTab::Commodities,
            SymbolClassTab::Bonds,
        ]
        .into_iter()
        .enumerate()
        {
            let sel = tab == cmp_tab;
            let pill_base = div()
                .id(SharedString::from(format!("cmp-tab-{idx}")))
                .px(px(7.0))
                .py(px(2.5))
                .rounded(px(99.0))
                .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                .border_1()
                .border_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.border }))
                .text_size(px(10.0))
                .font_weight(if sel { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                .cursor_pointer();
            let pill = if sel {
                motion::interactive_primary_btn(pill_base, pal.fg_bright)
            } else {
                motion::interactive_outlined(pill_base, pal.bg, pal.border, pal)
            };
            cmp_tab_strip = cmp_tab_strip.child(
                pill.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.symbol_tab = tab;
                        cx.notify();
                    }),
                )
                .child(tab.label()),
            );
        }
        let rows: Vec<DirectoryRow> = cmp_pool
            .into_iter()
            .filter(|r| cmp_tab == SymbolClassTab::All || r.class_tab == cmp_tab)
            .filter(|r| {
                query.is_empty()
                    || r.is_live_match
                    || r.id.to_lowercase().contains(&query)
                    || r.ticker.to_lowercase().contains(&query)
                    || r.name.to_lowercase().contains(&query)
            })
            .collect();

        let mut list = div()
            .id("cmp-search-list")
            .flex()
            .flex_col()
            .h(px(300.0))
            .min_h(px(0.0))
            .pr(px(4.0))
            .overflow_y_scroll()
            .gap(px(4.0));
        for (idx, r) in rows.into_iter().enumerate() {
            let sid_same = r.id.clone();
            let sid_scale = r.id.clone();
            let sid_pane = r.id.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(r.ticker),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(r.name),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                motion::interactive_outlined(
                                    div()
                                        .id(SharedString::from(format!("cmp-same-{idx}")))
                                        .px(px(6.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border))
                                        .text_size(px(10.0))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .cursor_pointer(),
                                    pal.surface_elev,
                                    pal.border,
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_command(
                                            "chart:addCompare",
                                            json!({ "symbol": sid_same, "mode": "same-percent" }),
                                            cx,
                                        );
                                    }),
                                )
                                .child("Same %"),
                            )
                            .child(
                                motion::interactive_outlined(
                                    div()
                                        .id(SharedString::from(format!("cmp-scale-{idx}")))
                                        .px(px(6.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border))
                                        .text_size(px(10.0))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .cursor_pointer(),
                                    pal.surface_elev,
                                    pal.border,
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_command(
                                            "chart:addCompare",
                                            json!({ "symbol": sid_scale, "mode": "new-price-scale" }),
                                            cx,
                                        );
                                    }),
                                )
                                .child("New scale"),
                            )
                            .child(
                                motion::interactive_outlined(
                                    div()
                                        .id(SharedString::from(format!("cmp-pane-{idx}")))
                                        .px(px(6.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border))
                                        .text_size(px(10.0))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .cursor_pointer(),
                                    pal.surface_elev,
                                    pal.border,
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_command(
                                            "chart:addCompare",
                                            json!({ "symbol": sid_pane, "mode": "new-pane" }),
                                            cx,
                                        );
                                    }),
                                )
                                .child("New pane"),
                            ),
                    ),
            );
        }

        isolate_overlay_surface(
            div()
                .id("modal-compare")
                .w(px(580.0))
                .max_h(px(520.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(9.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Compare or Add Symbol"),
                            )
                            .when(self.live_search_loading, |el| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(99.0))
                                        .bg(to_gpui_rgba(pal.selected_bg))
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.accent_bright))
                                        .child("Searching…"),
                                )
                            }),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("cmp-close")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            )
            .child(render_text_input(
                self,
                "in-compare-search",
                InputTarget::CompareSearch,
                "Search ANY global ticker to overlay (AMD, PLTR, SOLUSDT, XAUUSD, EURJPY)...",
                pal,
                false,
                cx,
            ))
            .child(cmp_tab_strip)
            .child(active_strip)
            .child(list)
    }

    // 3. Timeframe Menu
    fn render_timeframe_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active_tf = self.engine.active_timeframe();
        let favs = &self.engine.workspace.timeframe_favorites;

        let groups: [(&str, &[Timeframe]); 3] = [
            (
                "Minutes",
                &[Timeframe::M1, Timeframe::M5, Timeframe::M15, Timeframe::M30],
            ),
            ("Hours", &[Timeframe::H1, Timeframe::H2, Timeframe::H4]),
            ("Days and up", &[Timeframe::D1, Timeframe::W1, Timeframe::MO1]),
        ];

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-tf-menu")
                .absolute()
                .top(px(76.0))
                .left(px(self.chart_toolbar_popover_x(160.0, false)))
                .w(px(268.0))
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(6.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(render_compact_input(
                        self,
                        "in-custom-tf",
                        InputTarget::CustomTimeframe,
                        "Type any timeframe: 22m, 3h, 2D",
                        pal,
                        cx,
                    ))
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("tf-custom-go")
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .flex()
                                .items_center()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                submit_input(this, InputTarget::CustomTimeframe, cx);
                            }),
                        )
                        .child("Go"),
                    ),
            );

        for (g_idx, (title, tfs)) in groups.into_iter().enumerate() {
            panel = panel.child(
                div()
                    .pt(px(3.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(title),
            );
            for (t_idx, tf) in tfs.iter().enumerate() {
                let lbl = tf.label();
                let lbl_sel = lbl.clone();
                let lbl_star = lbl.clone();
                let is_active = *tf == active_tf;
                let is_fav = favs.contains(tf);

                let row_bg = if is_active {
                    pal.selected_bg
                } else {
                    pal.surface_elev
                };
                panel = panel.child(
                    motion::interactive_row(
                        div()
                            .id(SharedString::from(format!("tf-row-{g_idx}-{t_idx}")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(to_gpui_rgba(row_bg))
                            .cursor_pointer(),
                        row_bg,
                        pal,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            close_all_popovers(this);
                            this.dispatch_command(
                                "chart:setTimeframe",
                                json!({ "timeframe": lbl_sel }),
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(to_gpui_rgba(if is_active {
                                        pal.fg_bright
                                    } else {
                                        pal.fg
                                    }))
                                    .child(lbl),
                            )
                            .when(is_active, |el| {
                                el.child(icon(
                                    IconKind::Check,
                                    11.0,
                                    to_gpui_rgba(pal.accent_bright),
                                ))
                            }),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id(SharedString::from(format!("tf-fav-{g_idx}-{t_idx}")))
                                .p(px(2.0))
                                .rounded(px(4.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "chart:toggleFavoriteTf",
                                    json!({ "timeframe": lbl_star }),
                                    cx,
                                );
                            }),
                        )
                        .child(icon(
                            IconKind::Star,
                            12.0,
                            to_gpui_rgba(if is_fav {
                                pal.flare_warm
                            } else {
                                pal.fg_muted
                            }),
                        )),
                    ),
                );
            }
        }

        panel
    }

    // 4. Chart Style Menu (all 12 PriceStyles)
    fn render_chart_style_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active_style = self
            .engine
            .workspace
            .active_cell()
            .map_or(PriceStyle::Candles, |c| c.price_style);

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-style-menu")
                .absolute()
                .top(px(76.0))
                .left(px(self.chart_toolbar_popover_x(340.0, true)))
                .w(px(228.0))
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(2.0)),
        )
            .child(
                div()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Chart Style (12 Modes)"),
            );

        for (idx, style) in PriceStyle::ALL.into_iter().enumerate() {
            let sid = style.id();
            let sel = style == active_style;
            let row_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("style-opt-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command(
                            "chart:setPriceStyle",
                            json!({ "style": sid }),
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(icon(
                            IconKind::Candles,
                            13.0,
                            to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_muted }),
                        ))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(to_gpui_rgba(if sel {
                                    pal.fg_bright
                                } else {
                                    pal.fg
                                }))
                                .child(style.label()),
                        ),
                )
                .when(sel, |el| {
                    el.child(icon(IconKind::Check, 12.0, to_gpui_rgba(pal.accent_bright)))
                }),
            );
        }

        panel
    }

    // 5. Layout Menu (Grid presets + 6 Sync switches)
    fn render_layout_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active_id = self
            .engine
            .workspace
            .active_tab()
            .map_or("1x1", |t| t.layout.id());
        let sync = &self.engine.workspace.layout_sync;

        let mut grid_wrap = div().flex().flex_wrap().gap(px(5.0));
        for (idx, grid) in GridLayout::ALL.into_iter().enumerate() {
            let label = grid.id();
            let layout_spec = grid.id();
            let sel = label == active_id;
            let btn_base = div()
                .id(SharedString::from(format!("lay-pre-{idx}")))
                .w(px(58.0))
                .h(px(30.0))
                .rounded(px(6.0))
                .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                .border_1()
                .border_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.border }))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .text_size(px(11.0))
                .font_weight(if sel { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                .cursor_pointer();
            let btn = if sel {
                motion::interactive_primary_btn(btn_base, pal.fg_bright)
            } else {
                motion::interactive_outlined(btn_base, pal.bg, pal.border, pal)
            };
            grid_wrap = grid_wrap.child(
                btn.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_command(
                            "chart:setLayout",
                            json!({ "layout": layout_spec }),
                            cx,
                        );
                    }),
                )
                .child(icon(
                    IconKind::LayoutGrid,
                    11.0,
                    to_gpui_rgba(if sel { pal.bg } else { pal.fg_muted }),
                ))
                .child(label),
            );
        }

        let sync_items = [
            ("sync-sym", "Symbol", "symbol", sync.symbol),
            ("sync-int", "Interval", "interval", sync.interval),
            ("sync-xh", "Crosshair", "crosshair", sync.crosshair),
            ("sync-tm", "Time", "time", sync.time),
            ("sync-dr", "Date range", "dateRange", sync.date_range),
            ("sync-st", "Style", "style", sync.style),
        ];

        let mut sync_col = div().flex().flex_col().gap(px(4.0));
        for (id, lbl, key, val) in sync_items {
            sync_col = sync_col.child(setting_switch_row(
                id,
                lbl,
                val,
                pal,
                move |this, cx| {
                    this.dispatch_command(
                        "layout:setSync",
                        json!({ "key": key, "value": !val }),
                        cx,
                    );
                },
                cx,
            ));
        }

        isolate_overlay_surface(
            div()
                .id("pop-layout-menu")
                .absolute()
                .top(px(76.0))
                .left(px(self.chart_toolbar_popover_x(430.0, true)))
                .w(px(286.0))
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(8.0)),
        )
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Select Layout"),
            )
            .child(grid_wrap)
            .child(div().h(px(1.0)).bg(to_gpui_rgba(pal.border)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon(IconKind::SyncArrows, 12.0, to_gpui_rgba(pal.quant_text)))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("Sync in layout"),
                    ),
            )
            .child(sync_col)
    }

    // 6. Indicators Modal
    fn render_indicators_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let query = self
            .inputs
            .get(InputTarget::IndicatorSearch)
            .trim()
            .to_lowercase();
        let active_cat = self.indicator_tab;
        let attached = self
            .engine
            .workspace
            .active_cell()
            .map(|c| c.indicators.clone())
            .unwrap_or_default();
        let favs = &self.engine.workspace.favorite_indicators;

        let mut sidebar = div()
            .w(px(146.0))
            .pr(px(8.0))
            .border_r_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col()
            .gap(px(2.0));

        for (idx, cat) in IndicatorCategoryTab::ALL.into_iter().enumerate() {
            let sel = cat == active_cat;
            let cat_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            sidebar = sidebar.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("ind-cat-{idx}")))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(cat_bg))
                        .text_size(px(11.5))
                        .font_weight(if sel { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_soft }))
                        .cursor_pointer(),
                    cat_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.indicator_tab = cat;
                        cx.notify();
                    }),
                )
                .child(cat.label()),
            );
        }

        let mut list = div()
            .id("ind-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .h(px(370.0))
            .overflow_y_scroll()
            .gap(px(5.0))
            .pl(px(8.0))
            .pr(px(4.0));
        if active_cat == IndicatorCategoryTab::MyScripts {
            list = list.child(
                motion::interactive_outlined(
                    div()
                        .id("ind-my-pine")
                        .flex()
                        .items_center()
                        .justify_between()
                        .p(px(9.0))
                        .rounded(px(7.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border))
                        .cursor_pointer(),
                    pal.bg,
                    pal.border,
                    pal,
                )
                .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            close_all_popovers(this);
                            this.dispatch_command("quant:backtest", json!({}), cx);
                            this.dispatch_command(
                                "inspector:set",
                                json!({ "tab": "pine", "open": true }),
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("GALER EMA Cross (Pine v6)"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Local workspace strategy script"),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(to_gpui_rgba(pal.fg_bright))
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.bg))
                            .child("Run Script"),
                    ),
            );
        } else {
            let items: Vec<_> = library_catalog()
                .into_iter()
                .filter(|m| indicator_matches_tab(&m.slug, &m.category, active_cat, favs))
                .filter(|m| {
                    query.is_empty()
                        || m.slug.to_lowercase().contains(&query)
                        || m.name.to_lowercase().contains(&query)
                        || m.description.to_lowercase().contains(&query)
                        || m.category.to_lowercase().contains(&query)
                })
                .collect();

            if items.is_empty() {
                list = list.child(
                    div()
                        .py(px(18.0))
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child("No indicators match this filter."),
                );
            }

            for (idx, meta) in items.into_iter().enumerate() {
                let on = attached.iter().any(|s| s == &meta.slug);
                let is_fav = favs.iter().any(|f| f == &meta.slug);
                let slug_tog = meta.slug.clone();
                let slug_star = meta.slug.clone();
                let cmd = if on {
                    "chart:removeIndicator"
                } else {
                    "chart:addLibraryIndicator"
                };

                let row_bg = if on { pal.selected_bg } else { pal.bg };
                let row_border = if on { pal.accent } else { pal.border_faint };
                list = list.child(
                    motion::interactive_outlined(
                        div()
                            .id(SharedString::from(format!("ind-row-{idx}")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .bg(to_gpui_rgba(row_bg))
                            .border_1()
                            .border_color(to_gpui_rgba(row_border))
                            .cursor_pointer(),
                        row_bg,
                        row_border,
                        pal,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.dispatch_command(cmd, json!({ "slug": slug_tog }), cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                motion::interactive_pill(
                                    div()
                                        .id(SharedString::from(format!("ind-star-{idx}")))
                                        .p(px(2.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer(),
                                    Rgba8::rgba(0, 0, 0, 0),
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_command(
                                            "chart:toggleFavoriteIndicator",
                                            json!({ "slug": slug_star }),
                                            cx,
                                        );
                                    }),
                                )
                                .child(icon(
                                    IconKind::Star,
                                    12.0,
                                    to_gpui_rgba(if is_fav {
                                        pal.flare_warm
                                    } else {
                                        pal.fg_muted
                                    }),
                                )),
                            )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                                        .child(meta.name),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(to_gpui_rgba(pal.surface_elev))
                                                        .text_size(px(9.5))
                                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                                        .child(meta.category),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .child(meta.description),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .bg(to_gpui_rgba(if on { pal.accent } else { pal.surface_elev }))
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(if on {
                                    pal.accent_fg
                                } else {
                                    pal.fg_soft
                                }))
                                .child(if on { "Active" } else { "+ Add" }),
                        ),
                );
            }
        }

        let total_indicators = library_catalog().len();
        isolate_overlay_surface(
            div()
                .id("modal-indicators")
                .w(px(680.0))
                .h(px(500.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(10.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(icon(IconKind::Indicators, 15.0, to_gpui_rgba(pal.fg_bright)))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(format!("Indicators, Metrics & Strategies ({total_indicators})")),
                            ),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("ind-x")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            )
            .child(render_text_input(
                self,
                "in-ind-search",
                InputTarget::IndicatorSearch,
                "Search indicators (EMA, SMA, Bollinger, VWAP, RSI, SMC)...",
                pal,
                false,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(sidebar)
                    .child(list),
            )
    }

    // 7. Favorite Indicators Quick Dropdown
    fn render_fav_indicators_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let attached = self
            .engine
            .workspace
            .active_cell()
            .map(|c| c.indicators.clone())
            .unwrap_or_default();
        let catalog = library_catalog();
        let favs = &self.engine.workspace.favorite_indicators;

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-fav-ind")
                .absolute()
                .top(px(76.0))
                .left(px(self.chart_toolbar_popover_x(500.0, true)))
                .w(px(238.0))
                .p(px(9.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(4.0)),
        )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Favorite Indicators"),
            );

        for (idx, slug) in favs.iter().enumerate() {
            let name = catalog
                .iter()
                .find(|m| &m.slug == slug)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| slug.clone());
            let on = attached.iter().any(|s| s == slug);
            let s_cmd = slug.clone();
            let cmd = if on {
                "chart:removeIndicator"
            } else {
                "chart:addLibraryIndicator"
            };
            let row_bg = if on { pal.selected_bg } else { pal.bg };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("fav-ind-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_command(cmd, json!({ "slug": s_cmd }), cx);
                    }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(to_gpui_rgba(if on {
                            pal.up_text
                        } else {
                            pal.fg_muted
                        }))
                        .child(if on { "ON" } else { "+ Add" }),
                ),
            );
        }

        panel
            .child(div().h(px(1.0)).my(px(2.0)).bg(to_gpui_rgba(pal.border_faint)))
            .child(
                motion::interactive_row(
                    div()
                        .id("fav-ind-all")
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(pal.quant_text))
                        .cursor_pointer(),
                    pal.surface_elev,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.active_popover = Some(PopoverKind::IndicatorsModal);
                        cx.notify();
                    }),
                )
                .child("Open full Indicators library →"),
            )
    }

    // 8. Indicator Templates Menu
    fn render_templates_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let templates = self.engine.workspace.indicator_templates.clone();

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-tpl-menu")
                .absolute()
                .top(px(76.0))
                .left(px(self.chart_toolbar_popover_x(545.0, true)))
                .w(px(284.0))
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(6.0)),
        )
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Indicator Templates"),
            );

        for (idx, tpl) in templates.into_iter().enumerate() {
            let tid = tpl.id.clone();
            let count = tpl.indicators.len();
            panel = panel.child(
                motion::interactive_outlined(
                    div()
                        .id(SharedString::from(format!("tpl-row-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .cursor_pointer(),
                    pal.bg,
                    pal.border_faint,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command("chart:applyTemplate", json!({ "id": tid }), cx);
                    }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(tpl.name),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(format!("{count} ind")),
                ),
            );
        }

        panel
            .child(div().h(px(1.0)).bg(to_gpui_rgba(pal.border)))
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Save current indicator stack"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(render_compact_input(
                        self,
                        "in-tpl-name",
                        InputTarget::TemplateName,
                        "Template name...",
                        pal,
                        cx,
                    ))
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("tpl-save-btn")
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded(px(5.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .flex()
                                .items_center()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                submit_input(this, InputTarget::TemplateName, cx);
                            }),
                        )
                        .child("Save"),
                    ),
            )
    }

    // 9. Workspaces Menu
    fn render_workspaces_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let tabs = self.engine.workspace.tabs.clone();
        let active_id = self.engine.workspace.active_tab_id.clone();

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-ws-menu")
                .absolute()
                .top(px(76.0))
                .left(px(self.chart_toolbar_popover_x(600.0, true)))
                .w(px(284.0))
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(6.0)),
        )
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Workspaces"),
            );

        for (idx, tab) in tabs.into_iter().enumerate() {
            let is_act = tab.id == active_id;
            let open_id = tab.id.clone();
            let close_id = tab.id.clone();
            let row_bg = if is_act { pal.selected_bg } else { pal.bg };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("ws-tab-row-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command(
                            "workspace:open",
                            json!({ "workspaceId": open_id }),
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(tab.title),
                        )
                        .when(is_act, |el| {
                            el.child(icon(
                                IconKind::Check,
                                11.0,
                                to_gpui_rgba(pal.accent_bright),
                            ))
                        }),
                )
                .child(
                    motion::interactive_pill(
                        div()
                            .id(SharedString::from(format!("ws-tab-del-{idx}")))
                            .p(px(2.0))
                            .rounded(px(4.0))
                            .cursor_pointer(),
                        Rgba8::rgba(0, 0, 0, 0),
                        pal,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.dispatch_command(
                                "workspace:closeTab",
                                json!({ "workspaceId": close_id }),
                                cx,
                            );
                        }),
                    )
                    .child(icon(IconKind::Close, 10.0, to_gpui_rgba(pal.fg_muted))),
                ),
            );
        }

        panel
            .child(div().h(px(1.0)).bg(to_gpui_rgba(pal.border)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(render_compact_input(
                        self,
                        "in-ws-name",
                        InputTarget::WorkspaceName,
                        "New workspace name...",
                        pal,
                        cx,
                    ))
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("ws-new-btn")
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .flex()
                                .items_center()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                submit_input(this, InputTarget::WorkspaceName, cx);
                            }),
                        )
                        .child("+ New"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        motion::interactive_outlined(
                            div()
                                .id("ws-save-btn")
                                .flex_1()
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .flex()
                                .justify_center()
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            pal.bg,
                            pal.border,
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                this.dispatch_command("diagnostics:collect", json!({}), cx);
                                this.status_banner =
                                    "Workspace snapshot persisted cleanly".to_owned();
                                cx.notify();
                            }),
                        )
                        .child("Save Workspace"),
                    )
                    .child(
                        motion::interactive_outlined(
                            div()
                                .id("ws-reset-view")
                                .flex_1()
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .flex()
                                .justify_center()
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .cursor_pointer(),
                            pal.bg,
                            pal.border,
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                this.dispatch_command("chart:setYZoom", json!({ "zoom": 1.0 }), cx);
                                this.dispatch_command("chart:setRange", json!({ "range": "7D" }), cx);
                            }),
                        )
                        .child("Reset View"),
                    ),
            )
    }

    // 10. Left-Rail Drawing Group Flyout (ARMS tool via `chart:setTool`, NEVER auto-places!)
    fn render_drawing_group_flyout(
        &self,
        group: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let q = self
            .inputs
            .get(InputTarget::DrawingFlyoutSearch)
            .trim()
            .to_lowercase();
        let armed = self.engine.workspace.armed_tool.as_deref();
        let favs = &self.engine.workspace.favorite_tools;

        let group_icon = drawing_tool_icon(&self.remembered_tool_for_group(group));
        let top_y = drawing_flyout_top_y(group, self.drawing_flyout_anchor_y);

        let tools: Vec<_> = drawing_catalog()
            .into_iter()
            .filter(|t| {
                let matches_group = !q.is_empty() || t.group.eq_ignore_ascii_case(group);
                matches_group
                    && (q.is_empty()
                        || t.label.to_lowercase().contains(&q)
                        || t.id.to_lowercase().contains(&q))
            })
            .collect();

        let panel = isolate_overlay_surface(
            div()
                .id("pop-draw-flyout")
                .absolute()
                .top(px(top_y))
                .left(px(self.chart_left_rail_popover_x()))
                .w(px(270.0))
                .max_h(px(420.0))
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(5.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(group_icon, 14.0, to_gpui_rgba(pal.fg_bright)))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(format!("{group} Tools")),
                            ),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("draw-fly-x")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            )
            .child(render_compact_input(
                self,
                "in-draw-fly",
                InputTarget::DrawingFlyoutSearch,
                "Search drawing tools...",
                pal,
                cx,
            ));

        let mut tools_list = div()
            .id("fly-tools-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .max_h(px(330.0))
            .overflow_y_scroll()
            .gap(px(4.0))
            .pr(px(2.0));

        for (idx, spec) in tools.into_iter().enumerate() {
            let is_armed = armed == Some(spec.id.as_str());
            let is_fav = favs.iter().any(|f| f == &spec.id);
            let tid = spec.id.clone();
            let spec_group = spec.group.clone();
            let tid_fav = spec.id.clone();
            let hk = tool_hotkey(&spec.id);
            let tool_ik = drawing_tool_icon(&spec.id);

            let row_bg = if is_armed { pal.selected_bg } else { pal.bg };
            let row_border = if is_armed {
                pal.accent
            } else {
                pal.border_faint
            };
            tools_list = tools_list.child(
                motion::interactive_outlined(
                    div()
                        .id(SharedString::from(format!("fly-tool-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .border_1()
                        .border_color(to_gpui_rgba(row_border))
                        .cursor_pointer(),
                    row_bg,
                    row_border,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remembered_group_tools
                            .insert(spec_group.clone(), tid.clone());
                        close_all_popovers(this);
                        this.pending_drawing = None;
                        this.pending_brush = None;
                        this.pending_multi_points = None;
                        // Arms the tool on canvas (click-to-place; NEVER auto-places!)
                        this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                        this.dispatch_command("chart:setTool", json!({ "type": tid }), cx);
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .w(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(
                                    tool_ik,
                                    14.0,
                                    to_gpui_rgba(if is_armed {
                                        pal.fg_bright
                                    } else {
                                        pal.fg_soft
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(if is_armed {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(to_gpui_rgba(if is_armed {
                                    pal.fg_bright
                                } else {
                                    pal.fg
                                }))
                                .child(spec.label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(!hk.is_empty(), |el| {
                            el.child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(hk),
                            )
                        })
                        .child(
                            motion::interactive_pill(
                                div()
                                    .id(SharedString::from(format!("fly-fav-{idx}")))
                                    .p(px(2.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer(),
                                Rgba8::rgba(0, 0, 0, 0),
                                pal,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_command(
                                        "chart:setFavorite",
                                        json!({ "type": tid_fav, "on": !is_fav }),
                                        cx,
                                    );
                                }),
                            )
                            .child(icon(
                                if is_fav {
                                    IconKind::StarFilled
                                } else {
                                    IconKind::Star
                                },
                                11.5,
                                to_gpui_rgba(if is_fav {
                                    pal.flare_warm
                                } else {
                                    pal.fg_muted
                                }),
                            )),
                        ),
                ),
            );
        }

        panel.child(tools_list)
    }

    // 11. Magnet Menu
    fn render_magnet_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let snap = self.engine.workspace.snap;
        let opts = [
            ("off", "Off", SnapMode::Off),
            ("weak", "Weak Magnet", SnapMode::Weak),
            ("strong", "Strong Magnet", SnapMode::Strong),
        ];

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-magnet-menu")
                .absolute()
                .bottom(px(120.0))
                .left(px(self.chart_left_rail_popover_x()))
                .w(px(196.0))
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(3.0)),
        )
            .child(
                div()
                    .px(px(6.0))
                    .pb(px(3.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("OHLC Magnet Snap"),
            );

        for (idx, (key, lbl, mode)) in opts.into_iter().enumerate() {
            let sel = snap == mode;
            let row_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("mag-opt-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command("chart:setSnap", json!({ "mode": key }), cx);
                    }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg }))
                        .child(lbl),
                )
                .when(sel, |el| {
                    el.child(icon(IconKind::Check, 11.0, to_gpui_rgba(pal.accent_bright)))
                }),
            );
        }

        panel
    }

    // 12. Order Book Venue Menu
    fn render_ob_venue_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let cur = self
            .engine
            .workspace
            .orderbook_config
            .venue_filter
            .as_deref()
            .unwrap_or("combined");

        let venues = [
            ("combined", "Combined (Global NBBO · 5 Venues)"),
            ("binance", "Binance · Live WS"),
            ("bybit", "Bybit · Live WS"),
            ("okx", "OKX · Live WS"),
            ("kraken", "Kraken · Live WS"),
            ("coinbase", "Coinbase · Live WS"),
        ];

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-ob-venue")
                .absolute()
                .top(px(76.0))
                .right(px(120.0))
                .w(px(230.0))
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(3.0)),
        )
            .child(
                div()
                    .px(px(6.0))
                    .pb(px(3.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Liquidity Venue Feed"),
            );

        for (idx, (key, lbl)) in venues.into_iter().enumerate() {
            let sel = cur.eq_ignore_ascii_case(key);
            let row_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("ob-ven-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command(
                            "orderbook:config",
                            json!({ "venueFilter": key }),
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg }))
                        .child(lbl),
                )
                .when(sel, |el| {
                    el.child(icon(IconKind::Check, 11.0, to_gpui_rgba(pal.accent_bright)))
                }),
            );
        }

        panel
    }

    // 13. Order Book Tick Grouping Menu
    fn render_ob_tick_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let cur = self.engine.workspace.orderbook_config.tick_group;
        let ticks = [0.01, 0.05, 0.1, 0.5, 1.0, 2.0, 5.0, 10.0, 25.0, 50.0, 100.0];

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-ob-tick")
                .absolute()
                .top(px(76.0))
                .right(px(90.0))
                .w(px(148.0))
                .p(px(7.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(2.0)),
        )
            .child(
                div()
                    .px(px(6.0))
                    .pb(px(3.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Tick Grouping"),
            );

        for (idx, t) in ticks.into_iter().enumerate() {
            let sel = (cur - t).abs() < 1e-6;
            let row_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("ob-tick-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(row_bg))
                        .font_family(crate::MONO_FONT)
                        .text_size(px(11.0))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command("orderbook:config", json!({ "tickGroup": t }), cx);
                    }),
                )
                .child(
                    div()
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg }))
                        .child(format_tick_label(t)),
                )
                .when(sel, |el| {
                    el.child(icon(IconKind::Check, 11.0, to_gpui_rgba(pal.accent_bright)))
                }),
            );
        }

        panel
    }

    // 14. Order Book Settings Menu (context-sensitive for Book | DOM | Trades)
    fn render_ob_settings_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let cfg = self.engine.workspace.orderbook_config.clone();
        let sub = self.engine.workspace.orderbook_subtab;
        let depth_on = self.engine.workspace.settings.show_depth_overlay;

        let title = match sub {
            OrderBookSubTab::Book => "Order Book Settings",
            OrderBookSubTab::Dom => "DOM Ladder Settings",
            OrderBookSubTab::Trades => "Trades Tape Settings",
        };

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-ob-settings")
                .absolute()
                .top(px(76.0))
                .right(px(62.0))
                .w(px(252.0))
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(7.0)),
        )
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child(title),
            );

        // Size unit toggle (Base vs Quote)
        let base_btn_el = div()
            .id("ob-unit-base")
            .flex_1()
            .py(px(4.0))
            .rounded(px(5.0))
            .bg(to_gpui_rgba(if !cfg.size_in_quote {
                pal.fg_bright
            } else {
                pal.bg
            }))
            .flex()
            .justify_center()
            .text_size(px(10.5))
            .text_color(to_gpui_rgba(if !cfg.size_in_quote {
                pal.bg
            } else {
                pal.fg_soft
            }))
            .cursor_pointer();
        let base_btn = if !cfg.size_in_quote {
            motion::interactive_primary_btn(base_btn_el, pal.fg_bright)
        } else {
            motion::interactive_pill(base_btn_el, pal.bg, pal)
        };
        let quote_btn_el = div()
            .id("ob-unit-quote")
            .flex_1()
            .py(px(4.0))
            .rounded(px(5.0))
            .bg(to_gpui_rgba(if cfg.size_in_quote {
                pal.fg_bright
            } else {
                pal.bg
            }))
            .flex()
            .justify_center()
            .text_size(px(10.5))
            .text_color(to_gpui_rgba(if cfg.size_in_quote {
                pal.bg
            } else {
                pal.fg_soft
            }))
            .cursor_pointer();
        let quote_btn = if cfg.size_in_quote {
            motion::interactive_primary_btn(quote_btn_el, pal.fg_bright)
        } else {
            motion::interactive_pill(quote_btn_el, pal.bg, pal)
        };

        panel = panel.child(
            div()
                .flex()
                .gap(px(4.0))
                .child(
                    base_btn
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "orderbook:config",
                                    json!({ "sizeInQuote": false }),
                                    cx,
                                );
                            }),
                        )
                        .child("Size: Base"),
                )
                .child(
                    quote_btn
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "orderbook:config",
                                    json!({ "sizeInQuote": true }),
                                    cx,
                                );
                            }),
                        )
                        .child("Size: Quote"),
                ),
        );

        match sub {
            OrderBookSubTab::Book => {
                let cum = cfg.cumulative_bars;
                panel = panel
                    .child(setting_switch_row(
                        "ob-set-cum",
                        "Cumulative Depth Bars",
                        cum,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "orderbook:config",
                                json!({ "cumulativeBars": !cum }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "ob-set-chart-depth",
                        "Chart L2 Depth Overlay",
                        depth_on,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "settings:set",
                                json!({ "key": "depthOverlay", "value": !depth_on }),
                                cx,
                            );
                        },
                        cx,
                    ));
            }
            OrderBookSubTab::Dom => {
                let cum = cfg.cumulative_bars;
                panel = panel.child(setting_switch_row(
                    "ob-dom-follow",
                    "Auto-Follow Mid Ladder",
                    cum,
                    pal,
                    move |this, cx| {
                        this.dispatch_command(
                            "orderbook:config",
                            json!({ "cumulativeBars": !cum }),
                            cx,
                        );
                    },
                    cx,
                ));
            }
            OrderBookSubTab::Trades => {
                let paused = cfg.tape_paused || self.trades_paused;
                let mut mult_row = div().flex().gap(px(4.0));
                for (idx, m) in [2.0_f64, 5.0, 10.0].into_iter().enumerate() {
                    let sel = (cfg.highlight_mult - m).abs() < 1e-6;
                    let pill_el = div()
                        .id(SharedString::from(format!("ob-mult-{idx}")))
                        .flex_1()
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                        .cursor_pointer();
                    let pill = if sel {
                        motion::interactive_primary_btn(pill_el, pal.fg_bright)
                    } else {
                        motion::interactive_pill(pill_el, pal.bg, pal)
                    };
                    mult_row = mult_row.child(
                        pill.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "orderbook:config",
                                    json!({ "highlightMult": m }),
                                    cx,
                                );
                            }),
                        )
                        .child(format!("{m:.0}x")),
                    );
                }
                panel = panel
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Large Trade Highlight Threshold"),
                    )
                    .child(mult_row)
                    .child(setting_switch_row(
                        "ob-tape-pause",
                        "Pause Live Tape",
                        paused,
                        pal,
                        move |this, cx| {
                            this.trades_paused = !paused;
                            this.dispatch_command(
                                "orderbook:config",
                                json!({ "tapePaused": !paused }),
                                cx,
                            );
                        },
                        cx,
                    ));
            }
        }

        panel
    }

    // 15. Watchlist View Menu
    fn render_watchlist_view_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let cfg = self.engine.workspace.watchlist_config.clone();

        let sort_opts = [
            ("manual", "Manual"),
            ("symbol", "Symbol"),
            ("price", "Price"),
            ("change", "Change %"),
            ("volume", "Volume"),
        ];

        let mut sort_col = div().flex().flex_col().gap(px(2.0));
        for (idx, (key, lbl)) in sort_opts.into_iter().enumerate() {
            let sel = cfg.sort_by.eq_ignore_ascii_case(key);
            let row_bg = if sel { pal.selected_bg } else { pal.bg };
            sort_col = sort_col.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("wl-sort-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_command(
                            "watchlist:config",
                            json!({ "sortBy": key }),
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg }))
                        .child(lbl),
                )
                .when(sel, |el| {
                    el.child(icon(IconKind::Check, 11.0, to_gpui_rgba(pal.accent_bright)))
                }),
            );
        }

        let fin = cfg.display_financials;
        let grp = cfg.group_by_asset;
        let det = cfg.show_details;

        isolate_overlay_surface(
            div()
                .id("pop-wl-view")
                .absolute()
                .top(px(76.0))
                .right(px(62.0))
                .w(px(246.0))
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(7.0)),
        )
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Watchlist View Options"),
            )
            .child({
                let px_btn_el = div()
                    .id("wl-disp-px")
                    .flex_1()
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(if !fin { pal.fg_bright } else { pal.bg }))
                    .flex()
                    .justify_center()
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(if !fin { pal.bg } else { pal.fg_soft }))
                    .cursor_pointer();
                let px_btn = if !fin {
                    motion::interactive_primary_btn(px_btn_el, pal.fg_bright)
                } else {
                    motion::interactive_pill(px_btn_el, pal.bg, pal)
                };
                let fin_btn_el = div()
                    .id("wl-disp-fin")
                    .flex_1()
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(if fin { pal.fg_bright } else { pal.bg }))
                    .flex()
                    .justify_center()
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(if fin { pal.bg } else { pal.fg_soft }))
                    .cursor_pointer();
                let fin_btn = if fin {
                    motion::interactive_primary_btn(fin_btn_el, pal.fg_bright)
                } else {
                    motion::interactive_pill(fin_btn_el, pal.bg, pal)
                };
                div()
                    .flex()
                    .gap(px(4.0))
                    .child(
                        px_btn
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_command(
                                        "watchlist:config",
                                        json!({ "displayFinancials": false }),
                                        cx,
                                    );
                                }),
                            )
                            .child("Prices"),
                    )
                    .child(
                        fin_btn
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_command(
                                        "watchlist:config",
                                        json!({ "displayFinancials": true }),
                                        cx,
                                    );
                                }),
                            )
                            .child("Financials"),
                    )
            })
            .child(setting_switch_row(
                "wl-grp-asset",
                "Group by Asset Class",
                grp,
                pal,
                move |this, cx| {
                    this.dispatch_command(
                        "watchlist:config",
                        json!({ "groupByAsset": !grp }),
                        cx,
                    );
                },
                cx,
            ))
            .child(setting_switch_row(
                "wl-show-details",
                "Show Research Split",
                det,
                pal,
                move |this, cx| {
                    this.dispatch_command(
                        "watchlist:config",
                        json!({ "showDetails": !det }),
                        cx,
                    );
                },
                cx,
            ))
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Sort By"),
            )
            .child(sort_col)
    }

    // 16. Quant Chat Options Menu
    fn render_quant_options_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on_right = self.engine.workspace.quant_on_right;
        let move_lbl = if on_right {
            "Move Quant to left"
        } else {
            "Move Quant to right"
        };

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-quant-opts")
                .absolute()
                .top(px(74.0))
                .w(px(212.0))
                .p(px(7.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(3.0)),
        );

        panel = if on_right {
            panel.right(px(self.quant_right_popover_offset()))
        } else {
            panel.left(px(58.0))
        };

        panel
            .child(
                motion::interactive_row(
                    div()
                        .id("qopt-move")
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .cursor_pointer(),
                    pal.bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command(
                            "chart:updateSettings",
                            json!({ "key": "quantOnRight", "value": !on_right }),
                            cx,
                        );
                    }),
                )
                .child(move_lbl),
            )
            .child(
                motion::interactive_row(
                    div()
                        .id("qopt-clear")
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg))
                        .cursor_pointer(),
                    pal.bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.cancel_active_turn_if_working();
                        let active_tid = this.orchestrator.active_thread_id.clone();
                        if let Some(t) = this.orchestrator.active_thread_mut() {
                            t.entries.clear();
                            t.pending_approval = None;
                            t.queued_prompts.clear();
                            t.status = ThreadStatus::Idle;
                        }
                        this.record_thread_activity(&active_tid);
                        this.expanded_tool_calls.clear();
                        this.chat_history.truncate(1);
                        this.quant_attachment = None;
                        this.persist_orchestrator();
                        this.status_banner = "Quant chat cleared".to_owned();
                        cx.notify();
                    }),
                )
                .child("Clear chat history"),
            )
            .child(
                motion::interactive_row(
                    div()
                        .id("qopt-agent")
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.quant_text))
                        .cursor_pointer(),
                    pal.bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        let pid = this.selected_agent_settings_id.clone();
                        sync_provider_settings_inputs(this, &pid);
                        this.agent_setup_tab = AgentSetupTab::YourAgents;
                        this.active_popover = Some(PopoverKind::ConnectAgentModal);
                        this.refresh_mcp_clients_async(false, cx);
                        cx.notify();
                    }),
                )
                .child("Connect an Agent (BYOS)..."),
            )
    }

    // 17. Quant Model & Dynamic Capabilities Picker (Exact 1:1 T3 Code 3-Column Docked Popover)
    fn render_quant_model_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on_right = self.engine.workspace.quant_on_right;
        let (
            active_prov,
            active_model,
            active_effort,
            active_fast,
            active_tier,
            active_ultracode,
            active_cw,
            active_perm,
        ) = match self.orchestrator.active_thread() {
            Some(t) => (
                t.provider_id.clone(),
                t.model_id.clone(),
                t.effort,
                t.fast_mode,
                t.service_tier.clone(),
                t.ultracode,
                t.context_window_override.clone(),
                t.permission_mode,
            ),
            None => (
                self.selected_provider_id.clone(),
                "gemini-4-neon".to_owned(),
                ReasoningEffort::High,
                false,
                "Standard".to_owned(),
                false,
                None,
                RuntimePermissionMode::ApprovalRequired,
            ),
        };

        let active_model_opt = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == active_prov)
            .and_then(|p| p.models.iter().find(|m| m.id == active_model))
            .cloned();

        let model_display_name = active_model_opt
            .as_ref()
            .map_or_else(|| active_model.clone(), |m| m.name.clone());

        let caps = ActiveModelCaps {
            model_name: model_display_name,
            model_opt: active_model_opt,
            effort: active_effort,
            fast_mode: active_fast,
            service_tier: active_tier,
            ultracode: active_ultracode,
            context_window_override: active_cw,
            permission_mode: active_perm,
        };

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
            active_prov.clone()
        } else {
            enabled_ids
                .first()
                .map(|id| (*id).to_owned())
                .unwrap_or_else(|| "favorites".to_owned())
        };

        let is_searching = !self.inputs.get(InputTarget::ModelPickerSearch).trim().is_empty();

        let mut body_row = div().flex().h(px(346.0));
        if !is_searching {
            body_row = body_row.child(self.render_model_picker_left_rail(&effective_tab, pal, cx));
        }
        body_row = body_row
            .child(self.render_model_picker_center(
                &effective_tab,
                &active_prov,
                &active_model,
                pal,
                cx,
            ))
            .child(self.render_model_picker_right(&caps, pal, cx));

        let mut panel = div()
            .id("pop-quant-model")
            .absolute()
            .bottom(px(96.0))
            .w(px(552.0))
            .rounded(px(10.0))
            .bg(to_gpui_rgba(pal.bg))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col()
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if this.model_picker_perms_open {
                        this.model_picker_perms_open = false;
                        cx.notify();
                    }
                }),
            );

        panel = if on_right {
            panel.right(px(self.quant_right_popover_offset()))
        } else {
            panel.left(px(18.0))
        };

        let mut shell = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .overflow_hidden()
            .child(body_row)
            .child(self.render_model_picker_footer(&caps, pal, cx));

        if self.model_picker_perms_open {
            shell = shell.child(self.render_model_picker_permissions_popup(
                caps.permission_mode,
                pal,
                cx,
            ));
        }

        panel.child(shell)
    }

    fn render_model_picker_left_rail(
        &self,
        effective_tab: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = if pal.scheme == ColorScheme::Dark {
            Rgba8::rgba(255, 255, 255, 22)
        } else {
            Rgba8::rgba(0, 0, 0, 15)
        };
        let press_bg = motion::active_tint(Rgba8::rgba(0, 0, 0, 0), pal);
        let is_fav_tab = effective_tab == "favorites";

        let fav_btn = motion::tactile_active(
            div()
                .id("qmod-rail-favorites")
                .relative()
                .w_full()
                .h(px(36.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                .cursor_pointer(),
            press_bg,
        )
        .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.model_picker_tab = "favorites".to_owned();
                    this.model_picker_cursor = 0;
                    this.model_picker_show_legacy = false;
                    this.model_picker_perms_open = false;
                    cx.notify();
                }),
            )
            .when(is_fav_tab, |el| {
                el.child(
                    div()
                        .absolute()
                        .right(px(0.0))
                        .top(px(8.0))
                        .w(px(3.0))
                        .h(px(20.0))
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(pal.fg_bright)),
                )
            })
            .child(icon(
                IconKind::StarFilled,
                16.5,
                to_gpui_rgba(if is_fav_tab {
                    pal.fg_bright
                } else {
                    pal.fg_soft
                }),
            ));

        let mut prov_list = div()
            .id("qmod-rail-providers")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0));

        for (idx, prov) in self
            .orchestrator
            .providers
            .iter()
            .filter(|p| p.enabled)
            .enumerate()
        {
            let is_tab = effective_tab == prov.id;
            let is_unavailable = prov.status != ProviderStatus::Ready;
            let pid = prov.id.clone();

            let mut item = motion::tactile_active(
                div()
                    .id(SharedString::from(format!("qmod-rail-prov-{idx}")))
                    .relative()
                    .w_full()
                    .h(px(36.0))
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer(),
                press_bg,
            )
            .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.model_picker_tab = pid.clone();
                        this.model_picker_cursor = 0;
                        this.model_picker_show_legacy = false;
                        this.model_picker_perms_open = false;
                        cx.notify();
                    }),
                )
                .when(is_tab, |el| {
                    el.child(
                        div()
                            .absolute()
                            .right(px(0.0))
                            .top(px(8.0))
                            .w(px(3.0))
                            .h(px(20.0))
                            .rounded(px(99.0))
                            .bg(to_gpui_rgba(pal.fg_bright)),
                    )
                })
                .child(provider_logo(&prov.id, 19.0, pal));

            if is_unavailable && !is_tab {
                item = item.opacity(0.48);
            } else if is_unavailable {
                item = item.opacity(0.75);
            }

            prov_list = prov_list.child(item);
        }

        let add_btn = motion::tactile_active(
            div()
                .id("qmod-rail-add")
                .w_full()
                .h(px(34.0))
                .rounded(px(6.0))
                .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(16.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .cursor_pointer(),
            press_bg,
        )
        .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    let pid = this.selected_agent_settings_id.clone();
                    sync_provider_settings_inputs(this, &pid);
                    this.agent_setup_tab = AgentSetupTab::YourAgents;
                    this.show_add_provider_menu = true;
                    this.model_picker_perms_open = false;
                    this.active_popover = Some(PopoverKind::ConnectAgentModal);
                    this.refresh_mcp_clients_async(false, cx);
                    cx.notify();
                }),
            )
            .child("+");

        // Exact T3 `ModelPickerSidebar`: w-11 (44px), p-1 (4px), right-edge selection bar,
        // single divider under Favorites, no divider above `+`.
        div()
            .w(px(44.0))
            .flex_shrink_0()
            .h(px(346.0))
            .p(px(4.0))
            .gap(px(4.0))
            .bg(to_gpui_rgba(t3_card_bg(pal)))
            .flex()
            .flex_col()
            .items_center()
            .child(fav_btn)
            .child(
                div()
                    .w_full()
                    .h(px(1.0))
                    .bg(to_gpui_rgba(pal.border_faint)),
            )
            .child(prov_list)
            .child(add_btn)
            .into_any_element()
    }

    fn render_model_picker_center(
        &self,
        effective_tab: &str,
        active_prov: &str,
        active_model: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_query = self
            .inputs
            .get(InputTarget::ModelPickerSearch)
            .trim()
            .to_lowercase();
        let is_searching = !search_query.is_empty();
        let row_hover = if pal.scheme == ColorScheme::Dark {
            Rgba8::rgba(255, 255, 255, 22)
        } else {
            Rgba8::rgba(0, 0, 0, 15)
        };
        let press_bg = motion::active_tint(Rgba8::rgba(0, 0, 0, 0), pal);

        // Exact T3 `ComboboxSearchInput`: borderless input inside `px-3 pt-2.5` with a single
        // bottom hairline (`h-8.25 pb-1.5 border-b`), lining up 1:1 with the right Effort header.
        let mut search_inner = div()
            .h(px(33.0))
            .pb(px(6.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(icon(
                IconKind::Search,
                14.0,
                to_gpui_rgba(with_alpha(pal.fg_muted, 170)),
            ))
            .child(render_borderless_input(
                self,
                "in-qmod-search",
                InputTarget::ModelPickerSearch,
                "Search models...",
                pal,
                cx,
            ));

        if is_searching {
            search_inner = search_inner.child(
                motion::tactile_active(
                    div()
                        .id("qmod-search-clear")
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(4.0))
                        .hover(move |s| s.bg(to_gpui_rgba(row_hover)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer(),
                    press_bg,
                )
                .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.inputs.clear(InputTarget::ModelPickerSearch);
                            cx.notify();
                        }),
                    )
                    .child(icon(IconKind::Close, 10.5, to_gpui_rgba(pal.fg_muted))),
            );
        }

        let search_bar = div()
            .flex_shrink_0()
            .px(px(12.0))
            .pt(px(10.0))
            .child(search_inner);

        let mut list = div()
            .id("qmod-center-scroll")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .px(px(8.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0));

        if is_searching {
            let mut matched_count = 0usize;
            for (p_idx, prov) in self.orchestrator.providers.iter().enumerate() {
                if !prov.enabled {
                    continue;
                }
                for (m_idx, m) in prov.models.iter().enumerate() {
                    if !m.enabled {
                        continue;
                    }
                    let hits = m.name.to_lowercase().contains(&search_query)
                        || m.id.to_lowercase().contains(&search_query)
                        || prov.label.to_lowercase().contains(&search_query)
                        || m.sub_provider
                            .as_deref()
                            .is_some_and(|s| s.to_lowercase().contains(&search_query));
                    if !hits {
                        continue;
                    }
                    let row_idx = matched_count;
                    matched_count += 1;
                    list = list.child(render_model_picker_row(
                        ModelPickerRowSpec {
                            row_id: format!("qmod-srch-p{p_idx}-m{m_idx}"),
                            fav_id: format!("qmod-srch-fav-p{p_idx}-m{m_idx}"),
                            provider_id: prov.id.clone(),
                            provider_label: prov.label.clone(),
                            model_id: m.id.clone(),
                            model_name: m.name.clone(),
                            sub_provider: m.sub_provider.clone(),
                            is_selected: prov.id == active_prov && m.id == active_model,
                            is_cursor: row_idx == self.model_picker_cursor,
                            is_new: m.is_new,
                            is_favorite: m.favorite,
                        },
                        pal,
                        cx,
                    ));
                }
            }
            if matched_count == 0 {
                list = list.child(
                    div()
                        .flex_1()
                        .py(px(40.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child("No models found"),
                );
            }
        } else if effective_tab == "favorites" {
            let mut fav_count = 0usize;
            for (p_idx, prov) in self.orchestrator.providers.iter().enumerate() {
                if !prov.enabled {
                    continue;
                }
                for (m_idx, m) in prov.models.iter().enumerate() {
                    if !m.enabled || !m.favorite {
                        continue;
                    }
                    let row_idx = fav_count;
                    fav_count += 1;
                    list = list.child(render_model_picker_row(
                        ModelPickerRowSpec {
                            row_id: format!("qmod-favrow-p{p_idx}-m{m_idx}"),
                            fav_id: format!("qmod-favtog-p{p_idx}-m{m_idx}"),
                            provider_id: prov.id.clone(),
                            provider_label: prov.label.clone(),
                            model_id: m.id.clone(),
                            model_name: m.name.clone(),
                            sub_provider: m.sub_provider.clone(),
                            is_selected: prov.id == active_prov && m.id == active_model,
                            is_cursor: row_idx == self.model_picker_cursor,
                            is_new: m.is_new,
                            is_favorite: m.favorite,
                        },
                        pal,
                        cx,
                    ));
                }
            }
            if fav_count == 0 {
                list = list.child(
                    div()
                        .flex_1()
                        .py(px(48.0))
                        .px(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child("No favorites yet"),
                );
            }
        } else if let Some(prov) = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == effective_tab)
        {
            // Exact T3 `ModelPickerContent`: NO provider heading above model rows;
            // models start immediately beneath the search hairline.
            let enabled_models: Vec<(usize, &AgentModelOption)> = prov
                .models
                .iter()
                .enumerate()
                .filter(|(_, m)| m.enabled)
                .collect();
            let primary: Vec<(usize, &AgentModelOption)> = enabled_models
                .iter()
                .copied()
                .filter(|(_, m)| !m.is_legacy || m.favorite)
                .collect();
            let legacy: Vec<(usize, &AgentModelOption)> = enabled_models
                .iter()
                .copied()
                .filter(|(_, m)| m.is_legacy && !m.favorite)
                .collect();

            let mut row_cursor_idx = 0usize;
            for (m_idx, m) in &primary {
                let is_cur = row_cursor_idx == self.model_picker_cursor;
                row_cursor_idx = row_cursor_idx.saturating_add(1);
                list = list.child(render_model_picker_row(
                    ModelPickerRowSpec {
                        row_id: format!("qmod-cur-m{m_idx}"),
                        fav_id: format!("qmod-cur-fav-m{m_idx}"),
                        provider_id: prov.id.clone(),
                        provider_label: prov.label.clone(),
                        model_id: m.id.clone(),
                        model_name: m.name.clone(),
                        sub_provider: m.sub_provider.clone(),
                        is_selected: prov.id == active_prov && m.id == active_model,
                        is_cursor: is_cur,
                        is_new: m.is_new,
                        is_favorite: m.favorite,
                    },
                    pal,
                    cx,
                ));
            }

            if !legacy.is_empty() {
                let expanded = self.model_picker_show_legacy;
                if expanded {
                    for (m_idx, m) in &legacy {
                        let is_cur = row_cursor_idx == self.model_picker_cursor;
                        row_cursor_idx = row_cursor_idx.saturating_add(1);
                        list = list.child(render_model_picker_row(
                            ModelPickerRowSpec {
                                row_id: format!("qmod-leg-m{m_idx}"),
                                fav_id: format!("qmod-leg-fav-m{m_idx}"),
                                provider_id: prov.id.clone(),
                                provider_label: prov.label.clone(),
                                model_id: m.id.clone(),
                                model_name: m.name.clone(),
                                sub_provider: m.sub_provider.clone(),
                                is_selected: prov.id == active_prov && m.id == active_model,
                                is_cursor: is_cur,
                                is_new: m.is_new,
                                is_favorite: m.favorite,
                            },
                            pal,
                            cx,
                        ));
                    }
                }
                // Exact T3 legacy toggle trails the list: plain "Show more" / "Show less"
                list = list.child(
                    motion::tactile_active(
                        div()
                            .id("qmod-toggle-legacy")
                            .h(px(30.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(to_gpui_rgba(row_hover)))
                            .flex()
                            .items_center()
                            .text_size(px(12.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .cursor_pointer(),
                        press_bg,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.model_picker_show_legacy = !this.model_picker_show_legacy;
                            cx.notify();
                        }),
                    )
                    .child(if expanded { "Show less" } else { "Show more" }),
                );
            }

            if prov.status != ProviderStatus::Ready {
                let pid_setup = prov.id.clone();
                let status_msg = prov.auth_detail.clone();
                list = list.child(
                    div()
                        .mt(px(4.0))
                        .pt(px(8.0))
                        .px(px(6.0))
                        .border_t_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(status_msg),
                        )
                        .child(
                            motion::interactive_pill(
                                div()
                                    .id("qmod-open-setup")
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(t3_blue()))
                                    .cursor_pointer(),
                                Rgba8::rgba(0, 0, 0, 0),
                                pal,
                            )
                            .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.selected_agent_settings_id = pid_setup.clone();
                                        sync_provider_settings_inputs(this, &pid_setup);
                                        this.show_add_provider_menu = false;
                                        this.agent_setup_tab = AgentSetupTab::YourAgents;
                                        this.model_picker_perms_open = false;
                                        this.active_popover =
                                            Some(PopoverKind::ConnectAgentModal);
                                        this.refresh_mcp_clients_async(false, cx);
                                        cx.notify();
                                    }),
                                )
                                .child("Open provider setup"),
                        ),
                );
            } else if primary.is_empty() && legacy.is_empty() {
                list = list.child(
                    div()
                        .py(px(36.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child("No models found"),
                );
            }
        }

        let mut col = div()
            .flex_1()
            .min_w(px(280.0))
            .h(px(346.0))
            .bg(to_gpui_rgba(pal.bg))
            .flex()
            .flex_col();

        if !is_searching {
            col = col
                .border_l_1()
                .border_color(to_gpui_rgba(pal.border_faint));
        }

        col.child(search_bar).child(list).into_any_element()
    }

    fn render_model_picker_right(
        &self,
        caps: &ActiveModelCaps,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row_hover = if pal.scheme == ColorScheme::Dark {
            Rgba8::rgba(255, 255, 255, 22)
        } else {
            Rgba8::rgba(0, 0, 0, 15)
        };
        let press_bg = motion::active_tint(Rgba8::rgba(0, 0, 0, 0), pal);
        let is_thinking_toggle = caps
            .model_opt
            .as_ref()
            .is_some_and(|m| m.effort_levels.is_empty() && m.supports_thinking_toggle);
        let header_title = if is_thinking_toggle {
            "Thinking"
        } else {
            "Effort"
        };

        // Exact T3 `ComposerEffortColumn` header: `px-3 pt-2.5` + `h-8.25 pb-1.5 border-b`
        // so one continuous horizontal line runs across center search + right effort column.
        let header = div()
            .flex_shrink_0()
            .px(px(12.0))
            .pt(px(10.0))
            .child(
                div()
                    .h(px(33.0))
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .whitespace_nowrap()
                            .child(header_title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(clip_str(&caps.model_name, 16)),
                    ),
            );

        // `pt-2.5` puts the first effort level on the exact same line as the first model row.
        let mut body = div()
            .id("qmod-right-scroll")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .px(px(8.0))
            .pt(px(10.0))
            .pb(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0));

        if let Some(ref model) = caps.model_opt {
            if !model.effort_levels.is_empty() {
                let clamped = model.clamp_effort(caps.effort);
                for (idx, &eff) in model.effort_levels.iter().enumerate() {
                    let is_sel = eff == clamped;
                    let is_def = model.default_effort == Some(eff);
                    let lbl = effort_row_label(eff);

                    // Exact T3 `ColumnRow`: h-8 (32px), transparent idle, hover fill only
                    let mut row = motion::tactile_active(
                        div()
                            .id(SharedString::from(format!("qmod-eff-{idx}")))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(to_gpui_rgba(row_hover)))
                            .cursor_pointer(),
                        press_bg,
                    )
                    .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(t) = this.orchestrator.active_thread_mut() {
                                    t.effort = eff;
                                }
                                this.persist_orchestrator();
                                this.status_banner = format!("Reasoning effort set to {lbl}");
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(lbl),
                        );

                    if is_sel {
                        row = row.child(icon(IconKind::Check, 12.0, to_gpui_rgba(pal.fg_bright)));
                    } else if is_def {
                        row = row.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(with_alpha(pal.fg_muted, 180)))
                                .child("Default"),
                        );
                    }
                    body = body.child(row);
                }
            } else if model.supports_thinking_toggle {
                let thinking_on = caps.effort != ReasoningEffort::Minimal;
                let opts = [
                    ("qmod-think-on", "On", true, ReasoningEffort::High),
                    ("qmod-think-off", "Off", false, ReasoningEffort::Minimal),
                ];
                for (id, label, is_on_opt, target_eff) in opts {
                    let is_sel = thinking_on == is_on_opt;
                    body = body.child(
                        motion::tactile_active(
                            div()
                                .id(id)
                                .h(px(32.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .hover(move |s| s.bg(to_gpui_rgba(row_hover)))
                                .cursor_pointer(),
                            press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(t) = this.orchestrator.active_thread_mut() {
                                        t.effort = target_eff;
                                    }
                                    this.persist_orchestrator();
                                    this.status_banner =
                                        format!("Extended thinking turned {label}");
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(label),
                            )
                            .when(is_sel, |el| {
                                el.child(icon(IconKind::Check, 12.0, to_gpui_rgba(pal.fg_bright)))
                            }),
                    );
                }
            } else {
                body = body.child(
                    div()
                        .h(px(32.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .text_size(px(12.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child("No effort levels"),
                );
            }

            if !model.context_windows.is_empty() {
                let active_cw = caps
                    .context_window_override
                    .as_deref()
                    .filter(|cw| model.context_windows.iter().any(|opt| opt == cw))
                    .unwrap_or(model.context_window.as_str());

                body = body
                    .child(
                        div()
                            .h(px(1.0))
                            .my(px(4.0))
                            .bg(to_gpui_rgba(pal.border_faint)),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(2.0))
                            .pb(px(2.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Context window"),
                    );

                for (cw_idx, cw) in model.context_windows.iter().enumerate() {
                    let is_sel = cw == active_cw;
                    let is_def = cw == &model.context_window;
                    let cw_owned = cw.clone();

                    let mut row = motion::tactile_active(
                        div()
                            .id(SharedString::from(format!("qmod-cw-{cw_idx}")))
                            .h(px(30.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(to_gpui_rgba(row_hover)))
                            .cursor_pointer(),
                        press_bg,
                    )
                    .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.orchestrator
                                    .set_thread_context_window(Some(cw_owned.as_str()));
                                this.persist_orchestrator();
                                this.status_banner = format!("Context window set to {cw_owned}");
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(cw.clone()),
                        );

                    if is_sel {
                        row = row.child(icon(IconKind::Check, 12.0, to_gpui_rgba(pal.fg_bright)));
                    } else if is_def {
                        row = row.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(with_alpha(pal.fg_muted, 180)))
                                .child("Default"),
                        );
                    }
                    body = body.child(row);
                }
            }
        } else {
            body = body.child(
                div()
                    .h(px(32.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .text_size(px(12.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("No effort levels"),
            );
        }

        // Exact T3 `ComposerEffortColumn`: w-48 (192px), border-l, bg-muted/40, NO Manage providers footer
        div()
            .w(px(192.0))
            .flex_shrink_0()
            .h(px(346.0))
            .border_l_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .bg(to_gpui_rgba(t3_card_bg(pal)))
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_model_picker_footer(
        &self,
        caps: &ActiveModelCaps,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let track_bg = if pal.scheme == ColorScheme::Dark {
            Rgba8::from_hex(0x111215)
        } else {
            pal.surface
        };
        let active_fill = if pal.scheme == ColorScheme::Dark {
            Rgba8::from_hex(0x23252C)
        } else {
            pal.bg
        };
        let perm_hover = if pal.scheme == ColorScheme::Dark {
            Rgba8::rgba(255, 255, 255, 22)
        } else {
            Rgba8::rgba(0, 0, 0, 15)
        };
        let press_bg = motion::active_tint(Rgba8::rgba(0, 0, 0, 0), pal);

        let mut left = div().flex().items_center().gap(px(6.0)).flex_shrink_0();

        // Exact T3 `ComposerPickerFooter`: SpeedControl & Ultracode render ONLY when the active
        // model genuinely supports them (completely clean/empty on left for Antigravity / Gemini Neon).
        if let Some(ref model) = caps.model_opt {
            if !model.service_tiers.is_empty() {
                let active_tier = if model
                    .service_tiers
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(&caps.service_tier))
                {
                    caps.service_tier.clone()
                } else {
                    model
                        .service_tiers
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "Standard".to_owned())
                };

                let mut seg = div()
                    .flex()
                    .items_center()
                    .gap(px(1.0))
                    .p(px(2.0))
                    .rounded(px(8.0))
                    .bg(to_gpui_rgba(track_bg));

                for (t_idx, tier) in model.service_tiers.iter().enumerate() {
                    let is_sel = tier.eq_ignore_ascii_case(&active_tier);
                    let tier_val = tier.clone();
                    let is_ultra = tier.eq_ignore_ascii_case("ultrafast");
                    let is_fast = tier.eq_ignore_ascii_case("fast");
                    let bolt_col = if is_sel { t3_amber(pal) } else { pal.fg_muted };

                    let btn_bg = if is_sel {
                        active_fill
                    } else {
                        Rgba8::rgba(0, 0, 0, 0)
                    };
                    let mut btn = motion::interactive_pill(
                        div()
                            .id(SharedString::from(format!("qmod-tier-{t_idx}")))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(btn_bg))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .whitespace_nowrap()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(if is_sel {
                                pal.fg_bright
                            } else {
                                pal.fg_muted
                            }))
                            .cursor_pointer(),
                        btn_bg,
                        pal,
                    )
                    .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.orchestrator.set_thread_service_tier(&tier_val);
                                this.persist_orchestrator();
                                this.status_banner = format!("Speed tier set to {tier_val}");
                                cx.notify();
                            }),
                        );

                    if is_ultra {
                        btn = btn
                            .child(icon(IconKind::Bolt, 9.5, to_gpui_rgba(bolt_col)))
                            .child(icon(IconKind::Bolt, 9.5, to_gpui_rgba(bolt_col)));
                    } else if is_fast {
                        btn = btn.child(icon(IconKind::Bolt, 10.5, to_gpui_rgba(bolt_col)));
                    }
                    btn = btn.child(tier.clone());
                    seg = seg.child(btn);
                }

                left = left.child(seg);
            } else if model.supports_fast {
                let fast_on = caps.fast_mode;
                let fast_opts = [
                    ("qmod-speed-std", "Standard", false),
                    ("qmod-speed-fast", "Fast", true),
                ];
                let mut seg = div()
                    .flex()
                    .items_center()
                    .gap(px(1.0))
                    .p(px(2.0))
                    .rounded(px(8.0))
                    .bg(to_gpui_rgba(track_bg));

                for (id, label, is_fast_btn) in fast_opts {
                    let is_sel = fast_on == is_fast_btn;
                    let bolt_col = if is_sel { t3_amber(pal) } else { pal.fg_muted };
                    let btn_bg = if is_sel {
                        active_fill
                    } else {
                        Rgba8::rgba(0, 0, 0, 0)
                    };
                    let mut btn = motion::interactive_pill(
                        div()
                            .id(id)
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(btn_bg))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .whitespace_nowrap()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(if is_sel {
                                pal.fg_bright
                            } else {
                                pal.fg_muted
                            }))
                            .cursor_pointer(),
                        btn_bg,
                        pal,
                    )
                    .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let tier = if is_fast_btn { "Fast" } else { "Standard" };
                                this.orchestrator.set_thread_service_tier(tier);
                                this.persist_orchestrator();
                                this.status_banner = if is_fast_btn {
                                    "Fast mode enabled".to_owned()
                                } else {
                                    "Standard speed selected".to_owned()
                                };
                                cx.notify();
                            }),
                        );
                    if is_fast_btn {
                        btn = btn.child(icon(IconKind::Bolt, 10.5, to_gpui_rgba(bolt_col)));
                    }
                    btn = btn.child(label);
                    seg = seg.child(btn);
                }

                left = left.child(seg);
            }

            if model.supports_ultracode {
                let active_ultra = caps.ultracode;
                let ultra_bg = if active_ultra {
                    active_fill
                } else {
                    Rgba8::rgba(0, 0, 0, 0)
                };
                left = left.child(
                    div()
                        .p(px(2.0))
                        .rounded(px(8.0))
                        .bg(to_gpui_rgba(track_bg))
                        .child(
                            motion::interactive_pill(
                                div()
                                    .id("qmod-ultracode-toggle")
                                    .h(px(24.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(to_gpui_rgba(ultra_bg))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .text_color(to_gpui_rgba(if active_ultra {
                                        pal.fg_bright
                                    } else {
                                        pal.fg_muted
                                    }))
                                    .cursor_pointer(),
                                ultra_bg,
                                pal,
                            )
                            .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let next = !active_ultra;
                                        this.orchestrator.set_thread_ultracode(next);
                                        this.persist_orchestrator();
                                        this.status_banner = if next {
                                            "Ultracode enabled".to_owned()
                                        } else {
                                            "Ultracode disabled".to_owned()
                                        };
                                        cx.notify();
                                    }),
                                )
                                .child(icon(
                                    IconKind::Workflow,
                                    11.5,
                                    to_gpui_rgba(if active_ultra {
                                        pal.fg_bright
                                    } else {
                                        pal.fg_muted
                                    }),
                                ))
                                .child("Ultracode"),
                        ),
                );
            }
        }

        // Exact T3 `PermissionsMenu` trigger button: `[ModeIcon] [Label] [ChevronUp]`
        let perm_open = self.model_picker_perms_open;
        let perm_trigger = motion::tactile_active(
            div()
                .id("qmod-perm-trigger")
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(to_gpui_rgba(if perm_open {
                    perm_hover
                } else {
                    Rgba8::rgba(0, 0, 0, 0)
                }))
                .hover(move |s| s.bg(to_gpui_rgba(perm_hover)))
                .flex()
                .items_center()
                .gap(px(6.0))
                .whitespace_nowrap()
                .text_size(px(11.5))
                .text_color(to_gpui_rgba(if perm_open {
                    pal.fg_bright
                } else {
                    pal.fg_muted
                }))
                .cursor_pointer(),
            press_bg,
        )
        .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.model_picker_perms_open = !this.model_picker_perms_open;
                    cx.notify();
                }),
            )
            .child(icon(
                permission_mode_icon(caps.permission_mode),
                13.0,
                to_gpui_rgba(if perm_open {
                    pal.fg_bright
                } else {
                    pal.fg_muted
                }),
            ))
            .child(caps.permission_mode.label())
            .child(icon(
                IconKind::ChevronUp,
                11.0,
                to_gpui_rgba(pal.fg_muted),
            ));

        div()
            .px(px(12.0))
            .py(px(8.0))
            .border_t_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .bg(to_gpui_rgba(t3_card_bg(pal)))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left)
            .child(perm_trigger)
            .into_any_element()
    }

    /// Exact T3 nested `ComposerPermissionsSection` popup opened from the Model Picker footer:
    /// 4-segment icon-only horizontal toggle + active mode name & 2-line description.
    fn render_model_picker_permissions_popup(
        &self,
        active_mode: RuntimePermissionMode,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let track_bg = if pal.scheme == ColorScheme::Dark {
            Rgba8::from_hex(0x111215)
        } else {
            pal.surface
        };
        let active_fill = if pal.scheme == ColorScheme::Dark {
            Rgba8::from_hex(0x282B34)
        } else {
            pal.bg
        };
        let hover_fill = if pal.scheme == ColorScheme::Dark {
            Rgba8::rgba(255, 255, 255, 18)
        } else {
            Rgba8::rgba(0, 0, 0, 12)
        };
        let press_fill = motion::active_tint(Rgba8::rgba(0, 0, 0, 0), pal);
        let is_dark = pal.scheme == ColorScheme::Dark;

        let mut seg = div()
            .flex()
            .items_center()
            .w_full()
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(to_gpui_rgba(track_bg));

        for (idx, mode) in RuntimePermissionMode::ALL.into_iter().enumerate() {
            let sel = mode == active_mode;
            seg = seg.child(
                motion::tactile_active(
                    div()
                        .id(SharedString::from(format!("qmod-perm-ico-{idx}")))
                        .flex_1()
                        .h(px(26.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(if sel {
                            active_fill
                        } else {
                            Rgba8::rgba(0, 0, 0, 0)
                        }))
                        .hover(move |s| {
                            s.bg(to_gpui_rgba(if sel { active_fill } else { hover_fill }))
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer(),
                    if sel {
                        motion::active_tint(active_fill, pal)
                    } else {
                        press_fill
                    },
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(t) = this.orchestrator.active_thread_mut() {
                            t.permission_mode = mode;
                        }
                        this.model_picker_perms_open = false;
                        this.persist_orchestrator();
                        this.status_banner =
                            format!("Permissions switched to {} mode", mode.label());
                        cx.notify();
                    }),
                )
                .child(icon(
                    permission_mode_icon(mode),
                    13.5,
                    to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_muted }),
                )),
            );
        }

        motion::animate_enter_y_elevated(
            "qmod-perm-popup-in",
            4.0,
            motion::DUR_FAST,
            motion::surface_shadow_lg(is_dark),
            div()
                .id("qmod-perm-nested-popup")
                .absolute()
                .bottom(px(46.0))
                .right(px(12.0))
                .w(px(288.0))
                .p(px(10.0))
                .rounded(px(9.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(7.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child("Permissions"),
                )
                .child(seg)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(active_mode.label()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(active_mode.description()),
                        ),
                ),
        )
        .into_any_element()
    }

    // 17b. Quant Permissions Popover (`ComposerPermissionsSection`)
    fn render_quant_permissions_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on_right = self.engine.workspace.quant_on_right;
        let active_perm = self
            .orchestrator
            .active_thread()
            .map_or(RuntimePermissionMode::ApprovalRequired, |t| t.permission_mode);

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-quant-perms")
                .absolute()
                .bottom(px(96.0))
                .w(px(344.0))
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border))
                .flex()
                .flex_col()
                .gap(px(10.0)),
        );

        panel = if on_right {
            panel.right(px(self.quant_right_popover_offset()))
        } else {
            panel.left(px(18.0))
        };

        panel
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(IconKind::Shield, 12.5, to_gpui_rgba(pal.fg_soft)))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Permissions"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(active_perm.label()),
                    ),
            )
            .child(render_permissions_segmented("qperm-seg", active_perm, false, pal, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg))
                            .child(active_perm.description()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(permission_mode_detail(active_perm)),
                    ),
            )
    }

    // 18. Quant Attachments Menu
    fn render_quant_attachments_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let sym = self
            .engine
            .active_symbol()
            .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
        let tf = self.engine.active_timeframe().label();
        let spread = self
            .engine
            .active_symbol()
            .and_then(|s| self.engine.liquidity.nbbo(&s).ok())
            .map_or(1.5, |n| n.spread_bps);

        let opts = [
            (
                "qatt-shot",
                IconKind::CaptureFrame,
                "Attach chart screenshot",
                format!("Chart Snapshot ({sym} · {tf})"),
            ),
            (
                "qatt-ohlcv",
                IconKind::Candles,
                "Attach OHLCV bars",
                format!("{sym} {tf} OHLCV (last 50 bars)"),
            ),
            (
                "qatt-nbbo",
                IconKind::OrderBook,
                "Attach Order Book NBBO",
                format!("{sym} 4-Venue NBBO ({spread:.2} bps)"),
            ),
        ];

        let on_right = self.engine.workspace.quant_on_right;
        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-quant-attach")
                .absolute()
                .bottom(px(96.0))
                .w(px(244.0))
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(4.0)),
        );

        panel = if on_right {
            panel.right(px(self.quant_right_popover_offset()))
        } else {
            panel.left(px(18.0))
        };

        panel = panel
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Attach Workstation Context"),
            );

        for (id, ik, lbl, ctx_str) in opts {
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .cursor_pointer(),
                    pal.bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.quant_attachment = Some(ctx_str.clone());
                        this.focused_input = Some(InputTarget::QuantPrompt);
                        close_all_popovers(this);
                        cx.notify();
                    }),
                )
                .child(icon(ik, 13.0, to_gpui_rgba(pal.quant_text)))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(lbl),
                ),
            );
        }

        panel = panel.child(
            div()
                .pt(px(5.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child("TradingAgents Chart Tools"),
        );

        let tool_prompts = [
            (
                "qtool-sr",
                "Mark S/R & Trendline",
                "Analyze market and mark support resistance lines and trendline on chart",
            ),
            (
                "qtool-fib",
                "Draw Fib & 2.5R Setup",
                "Draw fib retracement, order block zone, and risk reward setup on chart",
            ),
            (
                "qtool-ind",
                "Desk Thesis + Supertrend & MACD",
                "Full analysis with risk assessment and add supertrend and macd indicators",
            ),
            (
                "qtool-clr",
                "Clear Chart Drawings",
                "clear all chart drawings",
            ),
        ];

        let tool_press = motion::active_tint(pal.selected_bg, pal);
        for (id, lbl, prompt) in tool_prompts {
            panel = panel.child(
                motion::tactile_active(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(5.5))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .hover(move |s| s.bg(to_gpui_rgba(pal.selected_bg)))
                        .cursor_pointer(),
                    tool_press,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.send_acp_prompt(prompt, cx);
                    }),
                )
                .child(icon(IconKind::Sparkle, 12.0, to_gpui_rgba(pal.quant_text)))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(lbl),
                ),
            );
        }

        panel
    }

    // 19. Quant Quick Actions Menu
    fn render_quant_quick_actions_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let actions = [
            (
                "qqa-1",
                "Mark S/R, Trendline & Fib Setup",
                "Analyze market and mark support resistance lines, trendline, fib retracement, order block zone, and setup",
            ),
            (
                "qqa-2",
                "TradingAgents Full Committee (/swarm)",
                "/swarm Full technical structure, 95% VaR risk, NBBO liquidity, and Devil's Advocate thesis review",
            ),
            (
                "qqa-3",
                "Attach Supertrend & MACD + Backtest",
                "Add supertrend and macd indicators and run pine v6 backtest",
            ),
            ("qqa-4", "Smart Route BUY 0.50 (Paper)", "route buy 0.5 paper"),
            ("qqa-5", "Clear Chart Drawings", "clear all chart drawings"),
        ];

        let on_right = self.engine.workspace.quant_on_right;
        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-quant-quick")
                .absolute()
                .bottom(px(96.0))
                .w(px(254.0))
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(4.0)),
        );

        panel = if on_right {
            panel.right(px(self.quant_right_popover_offset()))
        } else {
            panel.left(px(18.0))
        };

        panel = panel
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Quant Quick Actions"),
            );

        for (id, lbl, prompt) in actions {
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .cursor_pointer(),
                    pal.bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.send_acp_prompt(prompt, cx);
                    }),
                )
                .child(icon(IconKind::Sparkle, 12.0, to_gpui_rgba(pal.quant_text)))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(lbl),
                ),
            );
        }

        panel
    }

    // 20. 5-Tab Vela Chart Settings Modal
    fn render_chart_settings_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let tab = self.settings_tab;
        let cs = self.engine.workspace.chart_settings.clone();
        let ws_settings = self.engine.workspace.settings.clone();
        let stay = self.engine.workspace.stay_in_drawing;
        let sync_drw = self.engine.workspace.sync_drawings_all_charts;
        let q_right = self.engine.workspace.quant_on_right;
        let active_style = self
            .engine
            .workspace
            .active_cell()
            .map_or(PriceStyle::Candles, |c| c.price_style);
        let y_zoom = self
            .engine
            .workspace
            .active_cell()
            .map_or(1.0, |c| c.y_scale_zoom);

        let mut sidebar = div()
            .w(px(164.0))
            .p(px(12.0))
            .border_r_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .pb(px(6.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Chart Settings"),
            );

        for (idx, t) in SettingsTab::ALL.into_iter().enumerate() {
            let sel = t == tab;
            let tab_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            sidebar = sidebar.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("set-tab-{idx}")))
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(tab_bg))
                        .text_size(px(11.5))
                        .font_weight(if sel { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_soft }))
                        .cursor_pointer(),
                    tab_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.settings_tab = t;
                        cx.notify();
                    }),
                )
                .child(t.label()),
            );
        }

        let mut body = div()
            .id("cs-body-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .pr(px(4.0))
            .gap(px(7.0));
        match tab {
            SettingsTab::Symbol => {
                let mut style_chips = div().flex().flex_wrap().gap(px(4.0));
                for (idx, st) in [
                    PriceStyle::Candles,
                    PriceStyle::HollowCandles,
                    PriceStyle::Bars,
                    PriceStyle::Line,
                    PriceStyle::Area,
                    PriceStyle::HeikinAshi,
                    PriceStyle::Footprint,
                    PriceStyle::Tpo,
                ]
                .into_iter()
                .enumerate()
                {
                    let sel = st == active_style;
                    let sid = st.id();
                    let chip_el = div()
                        .id(SharedString::from(format!("cs-sty-{idx}")))
                        .px(px(7.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                        .cursor_pointer();
                    let chip = if sel {
                        motion::interactive_primary_btn(chip_el, pal.fg_bright)
                    } else {
                        motion::interactive_pill(chip_el, pal.bg, pal)
                    };
                    style_chips = style_chips.child(
                        chip.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "chart:setPriceStyle",
                                    json!({ "style": sid }),
                                    cx,
                                );
                            }),
                        )
                        .child(st.label()),
                    );
                }

                let depth_on = ws_settings.show_depth_overlay;
                body = body
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Series Style"),
                    )
                    .child(style_chips)
                    .child(setting_switch_row(
                        "cs-lpl",
                        "Last Price Line",
                        cs.show_last_price_line,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showLastPriceLine", "value": !cs.show_last_price_line }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-lplbl",
                        "Last Price Label",
                        cs.show_last_price_label,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showLastPriceLabel", "value": !cs.show_last_price_label }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-cd",
                        "Countdown to Bar Close",
                        cs.show_countdown,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showCountdown", "value": !cs.show_countdown }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-ba",
                        "Bid / Ask Lines",
                        cs.show_bid_ask || cs.appearance.show_bid_ask_lines,
                        pal,
                        move |this, cx| {
                            let next = !(cs.show_bid_ask || cs.appearance.show_bid_ask_lines);
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showBidAskLines", "value": next }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-sess-breaks",
                        "Session Breaks",
                        cs.appearance.show_session_breaks,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({
                                    "key": "showSessionBreaks",
                                    "value": !cs.appearance.show_session_breaks
                                }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-hl-marks",
                        "High / Low Price Markers",
                        cs.appearance.show_high_low_markers,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({
                                    "key": "showHighLowMarkers",
                                    "value": !cs.appearance.show_high_low_markers
                                }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-vpvr",
                        "VPVR Volume Profile (Visible Range)",
                        cs.appearance.show_vpvr,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({
                                    "key": "showVpvr",
                                    "value": !cs.appearance.show_vpvr
                                }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-depth",
                        "L2 Depth Overlay on Chart",
                        depth_on,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "settings:set",
                                json!({ "key": "depthOverlay", "value": !depth_on }),
                                cx,
                            );
                        },
                        cx,
                    ));
            }
            SettingsTab::StatusLine => {
                body = body
                    .child(setting_switch_row(
                        "cs-sym-nm",
                        "Symbol Name & Exchange",
                        cs.show_symbol_name,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showSymbolName", "value": !cs.show_symbol_name }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-ohlc",
                        "OHLC Values",
                        cs.show_ohlc,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showOhlc", "value": !cs.show_ohlc }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-chg",
                        "Bar Change Values & %",
                        cs.show_bar_change,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showBarChange", "value": !cs.show_bar_change }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-ind-t",
                        "Indicator Titles & Legends",
                        cs.show_indicator_titles,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showIndicatorTitles", "value": !cs.show_indicator_titles }),
                                cx,
                            );
                        },
                        cx,
                    ));
            }
            SettingsTab::ScalesAndLines => {
                let mut zoom_row = div().flex().gap(px(5.0));
                for (idx, (lbl, z)) in
                    [("0.75x", 0.75), ("1.0x Auto", 1.0), ("1.5x", 1.5), ("2.0x", 2.0)]
                        .into_iter()
                        .enumerate()
                {
                    let sel = (y_zoom - z).abs() < 0.05;
                    let btn_el = div()
                        .id(SharedString::from(format!("cs-yz-{idx}")))
                        .flex_1()
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                        .cursor_pointer();
                    let btn = if sel {
                        motion::interactive_primary_btn(btn_el, pal.fg_bright)
                    } else {
                        motion::interactive_pill(btn_el, pal.bg, pal)
                    };
                    zoom_row = zoom_row.child(
                        btn.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command("chart:setYZoom", json!({ "zoom": z }), cx);
                            }),
                        )
                        .child(lbl),
                    );
                }

                let mut margin_row = div().flex().gap(px(5.0));
                for (idx, m) in [5_u64, 10, 20, 30].into_iter().enumerate() {
                    let sel = u64::from(cs.right_margin_bars) == m;
                    let btn_el = div()
                        .id(SharedString::from(format!("cs-rm-{idx}")))
                        .flex_1()
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                        .cursor_pointer();
                    let btn = if sel {
                        motion::interactive_primary_btn(btn_el, pal.fg_bright)
                    } else {
                        motion::interactive_pill(btn_el, pal.bg, pal)
                    };
                    margin_row = margin_row.child(
                        btn.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "chart:updateSettings",
                                    json!({ "key": "rightMarginBars", "value": m }),
                                    cx,
                                );
                            }),
                        )
                        .child(format!("{m} bars")),
                    );
                }

                body = body
                    .child(setting_switch_row(
                        "cs-auto-scale",
                        "Auto-Scale Price Axis",
                        cs.appearance.auto_scale,
                        pal,
                        move |this, cx| {
                            let next = !cs.appearance.auto_scale;
                            if next {
                                let cell_idx = this
                                    .engine
                                    .workspace
                                    .active_tab()
                                    .map_or(0, |t| t.active_cell);
                                this.auto_scale_by_cell.insert(cell_idx, true);
                                this.manual_y_range_by_cell.remove(&cell_idx);
                            }
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "autoScale", "value": next }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-inv",
                        "Invert Price Scale",
                        cs.invert_scale,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "invertScale", "value": !cs.invert_scale }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Vertical Price Axis Zoom"),
                    )
                    .child(zoom_row)
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Right Margin Bars"),
                    )
                    .child(margin_row);
            }
            SettingsTab::Canvas => {
                let is_dark = ws_settings.color_scheme == ColorScheme::Dark;
                let dark_el = div()
                    .id("cs-th-dark")
                    .flex_1()
                    .py(px(7.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(if is_dark { pal.fg_bright } else { pal.bg }))
                    .flex()
                    .justify_center()
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(if is_dark {
                        pal.bg
                    } else {
                        pal.fg_soft
                    }))
                    .cursor_pointer();
                let dark_btn = if is_dark {
                    motion::interactive_primary_btn(dark_el, pal.fg_bright)
                } else {
                    motion::interactive_pill(dark_el, pal.bg, pal)
                };
                let light_el = div()
                    .id("cs-th-light")
                    .flex_1()
                    .py(px(7.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(if !is_dark { pal.fg_bright } else { pal.bg }))
                    .flex()
                    .justify_center()
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(if !is_dark {
                        pal.bg
                    } else {
                        pal.fg_soft
                    }))
                    .cursor_pointer();
                let light_btn = if !is_dark {
                    motion::interactive_primary_btn(light_el, pal.fg_bright)
                } else {
                    motion::interactive_pill(light_el, pal.bg, pal)
                };
                body = body
                    .child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .child(
                                dark_btn
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_command(
                                                "theme:set",
                                                json!({ "mode": "dark" }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child("Obsidian Dark"),
                            )
                            .child(
                                light_btn
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_command(
                                                "theme:set",
                                                json!({ "mode": "light" }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child("Vela Light"),
                            ),
                    )
                    .child(setting_switch_row(
                        "cs-gv",
                        "Vertical Grid Lines",
                        cs.show_grid_v,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showGridV", "value": !cs.show_grid_v }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-gh",
                        "Horizontal Grid Lines",
                        cs.show_grid_h,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showGridH", "value": !cs.show_grid_h }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-wm",
                        "Center Symbol Watermark",
                        cs.show_watermark,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "showWatermark", "value": !cs.show_watermark }),
                                cx,
                            );
                        },
                        cx,
                    ));
            }
            SettingsTab::Advanced => {
                let mut bars_row = div().flex().gap(px(5.0));
                for (idx, cnt) in [240_u64, 500, 1000, 2000].into_iter().enumerate() {
                    let sel = u64::from(cs.bars_to_fetch) == cnt;
                    let btn_el = div()
                        .id(SharedString::from(format!("cs-bf-{idx}")))
                        .flex_1()
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                        .cursor_pointer();
                    let btn = if sel {
                        motion::interactive_primary_btn(btn_el, pal.fg_bright)
                    } else {
                        motion::interactive_pill(btn_el, pal.bg, pal)
                    };
                    bars_row = bars_row.child(
                        btn.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command(
                                    "chart:updateSettings",
                                    json!({ "key": "barsToFetch", "value": cnt }),
                                    cx,
                                );
                            }),
                        )
                        .child(format!("{cnt}")),
                    );
                }

                let tray_on = ws_settings.tray_enabled;
                let keep_on = ws_settings.keep_running;
                body = body
                    .child(setting_switch_row(
                        "cs-stay",
                        "Stay in Drawing Mode",
                        stay,
                        pal,
                        move |this, cx| {
                            this.dispatch_command("chart:setStay", json!({ "on": !stay }), cx);
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-sync-ch",
                        "Sync Crosshair Across Panes",
                        cs.appearance.sync_crosshair,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({
                                    "key": "syncCrosshair",
                                    "value": !cs.appearance.sync_crosshair
                                }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-sync-sym",
                        "Sync Symbol Across Panes",
                        cs.appearance.sync_symbol,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({
                                    "key": "syncSymbol",
                                    "value": !cs.appearance.sync_symbol
                                }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-sync-tf",
                        "Sync Timeframe Across Panes",
                        cs.appearance.sync_timeframe,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({
                                    "key": "syncTimeframe",
                                    "value": !cs.appearance.sync_timeframe
                                }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-sync-drw",
                        "Sync Drawings Across Charts",
                        sync_drw,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "syncDrawings", "value": !sync_drw }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-qright",
                        "Dock Quant Sidebar on Right",
                        q_right,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "chart:updateSettings",
                                json!({ "key": "quantOnRight", "value": !q_right }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-tray",
                        "Watchlist Tray Popover",
                        tray_on,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "settings:set",
                                json!({ "key": "trayEnabled", "value": !tray_on }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(setting_switch_row(
                        "cs-keep",
                        "Keep Smart Router Running",
                        keep_on,
                        pal,
                        move |this, cx| {
                            this.dispatch_command(
                                "settings:set",
                                json!({ "key": "keepRunning", "value": !keep_on }),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Historical Bars to Fetch"),
                    )
                    .child(bars_row)
                    .child(
                        div()
                            .mt(px(4.0))
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border_faint))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgba(pal.fg_bright))
                                            .child(format!(
                                                "GALER v{}",
                                                env!("CARGO_PKG_VERSION")
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .child(match &self.update_status {
                                                UpdateStatus::Idle => {
                                                    "Automatic GitHub Releases updates active"
                                                        .to_owned()
                                                }
                                                UpdateStatus::Checking => {
                                                    "Checking GitHub Releases…".to_owned()
                                                }
                                                UpdateStatus::UpToDate {
                                                    current_version,
                                                    ..
                                                } => format!(
                                                    "Up to date (v{current_version})"
                                                ),
                                                UpdateStatus::Available(rel) => format!(
                                                    "Update v{} available",
                                                    rel.latest_version
                                                ),
                                                UpdateStatus::Downloading {
                                                    latest_version,
                                                    downloaded_bytes,
                                                    total_bytes,
                                                } => match total_bytes {
                                                    Some(tot) if *tot > 0 => format!(
                                                        "Downloading v{latest_version} ({:.0}%)",
                                                        (*downloaded_bytes as f64)
                                                            / (*tot as f64)
                                                            * 100.0
                                                    ),
                                                    _ => format!(
                                                        "Downloading v{latest_version} ({:.1} MB)",
                                                        (*downloaded_bytes as f64) / 1_048_576.0
                                                    ),
                                                },
                                                UpdateStatus::ReadyToInstall {
                                                    latest_version,
                                                    ..
                                                } => format!(
                                                    "v{latest_version} downloaded & verified"
                                                ),
                                                UpdateStatus::Error(err) => clip_str(err, 48),
                                            }),
                                    ),
                            )
                            .child({
                                let status_clone = self.update_status.clone();
                                let btn_lbl = match &status_clone {
                                    UpdateStatus::Checking => "Checking…",
                                    UpdateStatus::Available(_) => "Review update",
                                    UpdateStatus::Downloading { .. } => "Downloading…",
                                    UpdateStatus::ReadyToInstall { .. } => "Restart & Install",
                                    _ => "Check for updates",
                                };
                                motion::interactive_outlined(
                                    div()
                                        .id("cs-check-updates")
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border_strong))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .cursor_pointer(),
                                    pal.surface_elev,
                                    pal.border_strong,
                                    pal,
                                )
                                .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            match &status_clone {
                                                UpdateStatus::Available(_)
                                                | UpdateStatus::Downloading { .. } => {
                                                    this.open_popover(
                                                        PopoverKind::UpdatePopover,
                                                        None,
                                                        cx,
                                                    );
                                                }
                                                UpdateStatus::ReadyToInstall { .. } => {
                                                    this.install_ready_update(window, cx);
                                                }
                                                _ => {
                                                    this.check_for_updates_async(true, cx);
                                                }
                                            }
                                        }),
                                    )
                                    .child(btn_lbl)
                            }),
                    );
            }
        }

        isolate_overlay_surface(
            div()
                .id("modal-chart-settings")
                .w(px(640.0))
                .h(px(470.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .overflow_hidden(),
        )
        .child(sidebar)
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(tab.label()),
                            )
                            .child(
                                motion::interactive_pill(
                                    div()
                                        .id("cs-close")
                                        .p(px(4.0))
                                        .rounded(px(5.0))
                                        .cursor_pointer(),
                                    Rgba8::rgba(0, 0, 0, 0),
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        close_all_popovers(this);
                                        cx.notify();
                                    }),
                                )
                                .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                            ),
                    )
                    .child(body),
            )
    }

    // 21. Plug-and-Play Providers Settings Modal (1:1 T3 Code 2-pane Master-Detail Providers UI, 840x580)
    fn render_connect_agent_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active_tab = self.agent_setup_tab;
        let hostname = galer_acp::local_machine_hostname();
        let hover_bg = pal.surface_elev;
        let press_bg = motion::active_tint(pal.bg, pal);
        let soft_press_bg = motion::active_tint(pal.surface_elev, pal);
        let show_add = self.show_add_provider_menu;

        let body: AnyElement = match active_tab {
            AgentSetupTab::YourAgents => self.render_agent_setup_your_agents(pal, cx),
            AgentSetupTab::AcpRegistry => self.render_agent_setup_registry(pal, cx),
            AgentSetupTab::LiveProbe => self.render_agent_setup_probe(pal, cx),
        };

        let mut add_bar: Option<AnyElement> = None;
        if show_add {
            let add_options = [
                ("cag-add-agy", "antigravity", "+ Antigravity"),
                ("cag-add-claude", "claude-code", "+ Claude"),
                ("cag-add-codex", "codex", "+ Codex"),
                ("cag-add-opencode", "opencode", "+ OpenCode"),
            ];
            let mut strip = div()
                .px(px(20.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .bg(to_gpui_rgba(pal.surface_elev))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0));
            let mut left_btns = div().flex().items_center().gap(px(6.0)).child(
                div()
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Add account:"),
            );
            for (btn_id, family, lbl) in add_options {
                left_btns = left_btns.child(
                    motion::tactile_active(
                        div()
                            .id(btn_id)
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border))
                            .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .cursor_pointer(),
                        press_bg,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(new_id) =
                                this.orchestrator.add_provider_instance_clone(family, None)
                            {
                                let new_lbl = this
                                    .orchestrator
                                    .providers
                                    .iter()
                                    .find(|p| p.id == new_id)
                                    .map_or_else(String::new, |p| p.label.clone());
                                this.selected_agent_settings_id = new_id.clone();
                                sync_provider_settings_inputs(this, &new_id);
                                this.show_add_provider_menu = false;
                                this.agent_setup_tab = AgentSetupTab::YourAgents;
                                this.persist_orchestrator();
                                this.status_banner = format!("Added {new_lbl}");
                            }
                            cx.notify();
                        }),
                    )
                    .child(provider_logo(family, 13.0, pal))
                    .child(lbl),
                );
            }
            strip = strip.child(left_btns).child(
                motion::tactile_active(
                    div()
                        .id("cag-open-registry-link")
                        .px(px(8.0))
                        .py(px(3.5))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(to_gpui_rgba(pal.bg)))
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(pal.fg_soft))
                        .cursor_pointer(),
                    soft_press_bg,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.show_add_provider_menu = false;
                        this.agent_setup_tab = AgentSetupTab::AcpRegistry;
                        this.focused_input = Some(InputTarget::AcpRegistrySearch);
                        cx.notify();
                    }),
                )
                .child("Browse ACP registry ›"),
            );
            add_bar = Some(
                motion::animate_enter_y("cag-add-bar-in", -4.0, motion::DUR_FAST, strip)
                    .into_any_element(),
            );
        }

        let mut modal = isolate_overlay_surface(
            div()
                .id("modal-connect-agent")
                .w(px(880.0))
                .h(px(680.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border))
                .flex()
                .flex_col()
                .overflow_hidden(),
        )
            // 1. T3 Top Scope Strip: "Applying settings for [All workspaces ▾] on [DESKTOP-...]"
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(20.0))
                    .pt(px(14.0))
                    .pb(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Applying settings for")
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(3.5))
                                    .rounded(px(7.0))
                                    .bg(to_gpui_rgba(pal.surface_elev))
                                    .border_1()
                                    .border_color(to_gpui_rgba(pal.border))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("All workspaces ▾"),
                            )
                            .child("on")
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(3.5))
                                    .rounded(px(7.0))
                                    .bg(to_gpui_rgba(pal.surface_elev))
                                    .border_1()
                                    .border_color(to_gpui_rgba(pal.border))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(icon(IconKind::Monitor, 11.5, to_gpui_rgba(pal.fg_soft)))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(to_gpui_rgba(pal.fg_bright))
                                            .child(hostname),
                                    ),
                            ),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-close")
                                .p(px(5.0))
                                .rounded(px(6.0))
                                .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                .cursor_pointer(),
                            press_bg,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.show_add_provider_menu = false;
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            )
            // 2. T3 Providers Action Header: "Providers  +"  ...  "ACP Registry   Update all   ↻ Checked just now"
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(20.0))
                    .pb(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                motion::interactive_pill(
                                    div()
                                        .id("cag-providers-home")
                                        .px(px(4.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .cursor_pointer(),
                                    Rgba8::rgba(0, 0, 0, 0),
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.agent_setup_tab = AgentSetupTab::YourAgents;
                                        cx.notify();
                                    }),
                                )
                                .child(if active_tab == AgentSetupTab::AcpRegistry {
                                    "← Providers · ACP Registry"
                                } else {
                                    "Providers"
                                }),
                            )
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("cag-add-provider-plus")
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.5))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .hover(move |s| {
                                            s.bg(to_gpui_rgba(hover_bg))
                                                .text_color(to_gpui_rgba(pal.fg_bright))
                                        })
                                        .cursor_pointer(),
                                    press_bg,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.show_add_provider_menu =
                                            !this.show_add_provider_menu;
                                        cx.notify();
                                    }),
                                )
                                .child("+"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("cag-update-all")
                                        .px(px(5.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .hover(move |s| s.text_color(to_gpui_rgba(pal.fg_bright)))
                                        .cursor_pointer(),
                                    press_bg,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.status_banner =
                                            "Refreshing local provider versions & auth status…".to_owned();
                                        this.refresh_all_provider_auth_async(cx);
                                        cx.notify();
                                    }),
                                )
                                .child("Update all"),
                            )
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("cag-refresh-all-auth")
                                        .px(px(5.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(11.5))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .hover(move |s| s.text_color(to_gpui_rgba(pal.fg_bright)))
                                        .cursor_pointer(),
                                    press_bg,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.status_banner =
                                            "Checking local CLI OAuth across providers…".to_owned();
                                        this.refresh_all_provider_auth_async(cx);
                                        cx.notify();
                                    }),
                                )
                                .child(icon(IconKind::SyncArrows, 11.5, to_gpui_rgba(pal.fg_muted)))
                                .child("Checked just now"),
                            ),
                    ),
            );

        if let Some(bar) = add_bar {
            modal = modal.child(bar);
        }

        modal
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .px(px(20.0))
                    .pb(px(18.0))
                    .flex()
                    .child(body),
            )
    }

    fn render_agent_setup_your_agents(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_chat_pid = self
            .orchestrator
            .active_thread()
            .map_or_else(|| self.selected_provider_id.clone(), |t| t.provider_id.clone());
        let selected_pid = if self
            .orchestrator
            .providers
            .iter()
            .any(|p| p.id == self.selected_agent_settings_id)
        {
            self.selected_agent_settings_id.clone()
        } else {
            self.orchestrator
                .providers
                .iter()
                .find(|p| p.id == "antigravity")
                .or_else(|| self.orchestrator.providers.first())
                .map_or_else(|| "antigravity".to_owned(), |p| p.id.clone())
        };
        let hostname = galer_acp::local_machine_hostname();
        let hover_bg = pal.surface_elev;
        let press_bg = motion::active_tint(pal.bg, pal);
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);

        // Left Sidebar: T3 Code scrollable provider instances with live status + pill toggle
        let mut sidebar = div()
            .id("cag-providers-sidebar")
            .w(px(292.0))
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .flex()
            .flex_col()
            .overflow_y_scroll();

        let total = self.orchestrator.providers.len();
        for (idx, p) in self.orchestrator.providers.iter().enumerate() {
            let is_sel = p.id == selected_pid;
            let pid_select = p.id.clone();
            let pid_toggle = p.id.clone();
            let version_str = p.cli_version.clone().unwrap_or_default();
            let short_status = match p.status {
                ProviderStatus::Ready => {
                    let base_detail = p
                        .auth_detail
                        .split(" (")
                        .next()
                        .unwrap_or(&p.auth_detail)
                        .trim();
                    if base_detail.starts_with("Authenticated") {
                        clip_str(base_detail, 34)
                    } else {
                        format!("Authenticated · {}", clip_str(base_detail, 22))
                    }
                }
                ProviderStatus::NeedsSignIn => {
                    "Not authenticated · CLI not signed in".to_owned()
                }
                ProviderStatus::NotInstalled => format!("Not installed · `{}` missing", p.binary),
            };
            let is_err_status = p.status == ProviderStatus::NeedsSignIn;
            let is_missing = p.status == ProviderStatus::NotInstalled;

            let mut title_row = div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .whitespace_nowrap()
                        .child(clip_str(&p.label, 18)),
                );
            if !version_str.is_empty() {
                title_row = title_row.child(
                    div()
                        .font_family(crate::MONO_FONT)
                        .text_size(px(10.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .whitespace_nowrap()
                        .child(version_str),
                );
            }

            let mut status_row = div()
                .flex()
                .items_start()
                .gap(px(5.0))
                .min_w(px(0.0))
                .overflow_hidden();
            if is_err_status || is_missing {
                status_row = status_row.child(
                    div()
                        .mt(px(4.5))
                        .w(px(5.0))
                        .h(px(5.0))
                        .flex_shrink_0()
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(if is_err_status {
                            t3_rose(pal)
                        } else {
                            pal.fg_muted
                        })),
                );
            }
            status_row = status_row.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(if is_err_status {
                        pal.fg_soft
                    } else {
                        pal.fg_muted
                    }))
                    .child(short_status),
            );

            let toggle = render_t3_toggle_pill(
                SharedString::from(format!("cag-en-tog-{}", p.id)),
                p.enabled,
                pal,
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    let on = this.orchestrator.toggle_provider_enabled(&pid_toggle);
                    this.persist_orchestrator();
                    this.status_banner = format!(
                        "{} provider {}",
                        if on { "Enabled" } else { "Disabled" },
                        pid_toggle
                    );
                    cx.notify();
                },
                cx,
            );

            let mut row = motion::tactile_active(
                div()
                    .id(SharedString::from(format!("cag-prov-row-{idx}")))
                    .px(px(14.0))
                    .py(px(11.0))
                    .bg(to_gpui_rgba(if is_sel {
                        pal.surface_elev
                    } else {
                        Rgba8::rgba(0, 0, 0, 0)
                    }))
                    .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .cursor_pointer(),
                elev_press_bg,
            )
            .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.selected_agent_settings_id = pid_select.clone();
                        sync_provider_settings_inputs(this, &pid_select);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .mt(px(1.5))
                                .flex_shrink_0()
                                .child(provider_logo(&p.id, 18.0, pal)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .gap(px(2.5))
                                .child(title_row)
                                .child(status_row),
                        ),
                )
                .child(toggle);

            if idx + 1 < total {
                row = row
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border_faint));
            }
            sidebar = sidebar.child(row);
        }

        // Right Detail Inspector for the selected Provider Instance (1:1 T3 Code layout!)
        let detail: AnyElement = if let Some(sel) = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == selected_pid)
            .cloned()
        {
            let is_installed = sel.effective_binary().is_some() || sel.resolved_path.is_some();
            let is_signed_in = sel.status == ProviderStatus::Ready;
            let ver_text = sel
                .cli_version
                .clone()
                .unwrap_or_else(|| "v1.0".to_owned());

            let pid_probe = sel.id.clone();
            let pid_clone = sel.id.clone();
            let pid_usage = sel.id.clone();
            let pid_signout = sel.id.clone();
            let prov_for_signin = sel.clone();
            let prov_for_change = sel.clone();
            let runtime_path_display = sel
                .effective_binary()
                .map(str::to_owned)
                .or_else(|| sel.resolved_path.clone())
                .unwrap_or_else(|| "Install CLI binary on PATH".to_owned());

            let usage_toggle = render_t3_toggle_pill(
                SharedString::from(format!("cag-detail-usage-toggle-{}", sel.id)),
                sel.usage_access,
                pal,
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    let on = this.orchestrator.toggle_provider_usage_access(&pid_usage);
                    this.persist_orchestrator();
                    this.status_banner = format!(
                        "Usage access {}",
                        if on { "enabled" } else { "disabled" }
                    );
                    cx.notify();
                },
                cx,
            );

            let account_actions: AnyElement = if is_signed_in {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-change-account")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.launch_provider_signin_async(
                                    prov_for_change.clone(),
                                    cx,
                                );
                            }),
                        )
                        .child("Change account"),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-sign-out")
                                .px(px(6.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .hover(move |s| s.text_color(to_gpui_rgba(t3_rose(pal))))
                                .cursor_pointer(),
                            t3_rose_bg(),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.signout_provider_async(pid_signout.clone(), cx);
                            }),
                        )
                        .child("Sign out"),
                    )
                    .into_any_element()
            } else {
                motion::interactive_primary_btn(
                    div()
                        .id("cag-sign-in-primary")
                        .px(px(14.0))
                        .py(px(5.5))
                        .rounded(px(7.0))
                        .bg(to_gpui_rgba(pal.fg_bright))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.bg))
                        .cursor_pointer(),
                    pal.fg_bright,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.launch_provider_signin_async(prov_for_signin.clone(), cx);
                    }),
                )
                .child("Sign in")
                .into_any_element()
            };

            let is_builtin_core = matches!(
                sel.id.as_str(),
                "antigravity" | "claude-code" | "codex" | "gemini-cli" | "opencode"
            );
            let pid_delete = sel.id.clone();
            let lbl_delete = sel.label.clone();
            let (usage_pct, usage_caption) = {
                let total_turns: usize = self
                    .orchestrator
                    .threads
                    .iter()
                    .filter(|t| t.provider_id == sel.id)
                    .map(|t| t.entries.len())
                    .sum();
                let est_tok = self.last_stream_usage.map_or_else(
                    || (total_turns as u64).saturating_mul(650),
                    |(i, o)| i.saturating_add(o),
                );
                let budget = 200_000_u64;
                let pct = ((est_tok as f32) / (budget as f32)).clamp(0.03, 1.0);
                (
                    pct,
                    format!(
                        "{} · ~{}k / 200k session window",
                        if is_signed_in {
                            "BYOS Subscription active"
                        } else {
                            "Waiting for sign-in"
                        },
                        (est_tok / 1000).max(1)
                    ),
                )
            };

            div()
                .id("cag-provider-detail-scroll")
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(22.0))
                .py(px(13.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .overflow_y_scroll()
                // Header: Icon + Name | Delete (for cloned/custom) + version + refresh
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(provider_logo(&sel.id, 20.0, pal))
                                .child(
                                    div()
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(sel.label.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(!is_builtin_core, |el| {
                                    el.child(
                                        motion::interactive_pill(
                                            div()
                                                .id("cag-detail-delete-instance")
                                                .px(px(7.0))
                                                .py(px(3.0))
                                                .rounded(px(5.0))
                                                .bg(to_gpui_rgba(t3_rose_bg()))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_gpui_rgba(t3_rose_text(pal)))
                                                .cursor_pointer(),
                                            t3_rose_bg(),
                                            pal,
                                        )
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.orchestrator
                                                    .providers
                                                    .retain(|p| p.id != pid_delete);
                                                let next_id = this
                                                    .orchestrator
                                                    .providers
                                                    .first()
                                                    .map_or_else(
                                                        || "antigravity".to_owned(),
                                                        |p| p.id.clone(),
                                                    );
                                                if this.selected_provider_id == pid_delete {
                                                    this.selected_provider_id =
                                                        next_id.clone();
                                                }
                                                this.selected_agent_settings_id =
                                                    next_id.clone();
                                                sync_provider_settings_inputs(this, &next_id);
                                                this.persist_orchestrator();
                                                this.status_banner = format!(
                                                    "Removed provider instance {lbl_delete}"
                                                );
                                                cx.notify();
                                            }),
                                        )
                                        .child("Delete"),
                                    )
                                })
                                .child(
                                    motion::tactile_active(
                                        div()
                                            .id("cag-detail-refresh")
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .px(px(6.0))
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                            .cursor_pointer(),
                                        press_bg,
                                    )
                                    .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.probe_provider_async(
                                                    pid_probe.clone(),
                                                    false,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::MONO_FONT)
                                                .text_size(px(11.0))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .child(ver_text),
                                        )
                                        .child(icon(
                                            IconKind::SyncArrows,
                                            11.5,
                                            to_gpui_rgba(pal.fg_muted),
                                        )),
                                ),
                        ),
                )
                // Status
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.5))
                        .pb(px(9.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child("Status"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(to_gpui_rgba(if sel.status == ProviderStatus::NeedsSignIn {
                                    t3_rose(pal)
                                } else {
                                    pal.fg_soft
                                }))
                                .child(sel.auth_detail.clone()),
                        ),
                )
                // Display name row
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(14.0))
                        .pb(px(9.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child("Display name"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    motion::tactile_active(
                                        div()
                                            .id("cag-detail-clone-plus")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded(px(6.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(14.0))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .hover(move |s| {
                                                s.bg(to_gpui_rgba(hover_bg))
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                            })
                                            .cursor_pointer(),
                                        press_bg,
                                    )
                                    .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if let Some(new_id) = this
                                                    .orchestrator
                                                    .add_provider_instance_clone(&pid_clone, None)
                                                {
                                                    let lbl = this
                                                        .orchestrator
                                                        .providers
                                                        .iter()
                                                        .find(|p| p.id == new_id)
                                                        .map_or_else(String::new, |p| p.label.clone());
                                                    this.selected_agent_settings_id = new_id.clone();
                                                    sync_provider_settings_inputs(this, &new_id);
                                                    this.persist_orchestrator();
                                                    this.status_banner = format!("Added {lbl}");
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child("+"),
                                )
                                .child(div().w(px(200.0)).child(render_compact_input(
                                    self,
                                    "in-provider-display-name",
                                    InputTarget::ProviderDisplayName,
                                    "Provider display name",
                                    pal,
                                    cx,
                                ))),
                        ),
                )
                // Usage access row + live subscription quota progress bar
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .pb(px(9.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(14.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.5))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_gpui_rgba(pal.fg_bright))
                                                .child("Usage access"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .child(
                                                    "Reads local CLI sign-in to check your subscription limits.",
                                                ),
                                        ),
                                )
                                .child(usage_toggle),
                        )
                        .when(sel.usage_access, |el| {
                            let bar_col = if usage_pct > 0.85 {
                                t3_rose_text(pal)
                            } else if usage_pct > 0.65 {
                                t3_amber(pal)
                            } else {
                                t3_emerald(pal)
                            };
                            let usage_hash = motion::fnv_hash_str(&sel.id);
                            el.child(motion::animate_enter_y(
                                ("cag-usage-card", usage_hash),
                                4.0,
                                motion::DUR_FAST,
                                div()
                                    .p(px(8.0))
                                    .rounded(px(7.0))
                                    .bg(to_gpui_rgba(t3_card_bg(pal)))
                                    .border_1()
                                    .border_color(to_gpui_rgba(pal.border_faint))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                                    .child(usage_caption),
                                            )
                                            .child(
                                                div()
                                                    .font_family(crate::MONO_FONT)
                                                    .text_size(px(10.0))
                                                    .text_color(to_gpui_rgba(bar_col))
                                                    .child(format!("{:.0}%", usage_pct * 100.0)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(5.0))
                                            .rounded(px(99.0))
                                            .bg(to_gpui_rgba(pal.border_faint))
                                            .overflow_hidden()
                                            .child(motion::spring_progress_fill(
                                                ("cag-usage-bar", usage_hash),
                                                usage_pct,
                                                5.0,
                                                bar_col,
                                            )),
                                    ),
                            ))
                        }),
                )
                // Setup section
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(9.0))
                        .pb(px(9.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child("Setup"),
                        )
                        // Environment row
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_gpui_rgba(pal.fg_bright))
                                                .child("Environment"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .child("Device that runs this provider."),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(11.5))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .child(hostname),
                                ),
                        )
                        // Runtime row
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_gpui_rgba(pal.fg_bright))
                                                .child("Runtime"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(runtime_path_display),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(to_gpui_rgba(if is_installed {
                                            pal.fg_bright
                                        } else {
                                            pal.fg_muted
                                        }))
                                        .child(if is_installed {
                                            "Installed."
                                        } else {
                                            "Not installed."
                                        }),
                                ),
                        )
                        // Account row (Change account + Sign out OR Sign in)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_gpui_rgba(pal.fg_bright))
                                                .child("Account"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .child(if is_signed_in {
                                                    "Signed in."
                                                } else {
                                                    "Not signed in."
                                                }),
                                        ),
                                )
                                .child(account_actions),
                        ),
                )
                // Runtime section: Sign-in method, Binary path, Launch arguments, Active Quant provider
                .child(self.render_provider_runtime_section(&sel, &active_chat_pid, pal, cx))
                // Environment section: per-provider Variables
                .child(self.render_provider_env_section(&sel, pal, cx))
                // Models section: filter, custom models, favorites & enable/disable toggles
                .child(self.render_provider_models_section(&sel, pal, cx))
                // MCP One-Click Detect & Install section (Claude Code / Codex / Cursor)
                .child(self.render_mcp_one_click_section(pal, cx))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child("Select a provider on the left")
                .into_any_element()
        };

        // Crisp T3 Code bordered 2-pane container
        div()
            .flex_1()
            .min_h(px(0.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .bg(to_gpui_rgba(pal.bg))
            .flex()
            .overflow_hidden()
            .child(sidebar)
            .child(detail)
            .into_any_element()
    }

    fn render_provider_runtime_section(
        &self,
        sel: &ProviderInstance,
        active_chat_pid: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_active_chat = sel.id == active_chat_pid;
        let family = galer_acp::provider_driver_family(&sel.id);
        let signin_desc = match family {
            "antigravity" => {
                "Google account uses your existing Antigravity plan. Gemini API key charges per use."
            }
            "claude-code" => {
                "Claude subscription uses your Pro/Max/Team plan. Anthropic Console uses API billing."
            }
            "codex" => "ChatGPT account uses your Plus/Pro plan. API key uses OpenAI usage billing.",
            "gemini-cli" => {
                "Google account uses your Gemini CLI plan. Gemini API key uses API billing."
            }
            "opencode" => "OpenCode auth reuses your local OpenCode provider credentials.",
            _ => "Connects over standard Agent Client Protocol (ACP v1) stdio.",
        };
        let current_method = if sel.sign_in_method.is_empty() {
            "Default".to_owned()
        } else {
            sel.sign_in_method.clone()
        };

        let bin_hint = sel
            .binary_path_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(
                || "Auto-discovered on PATH when blank.".to_owned(),
                |p| format!("Override: {}", clip_str(p, 38)),
            );
        let args_hint = if sel.launch_args.trim().is_empty() {
            "Extra CLI flags appended on spawn.".to_owned()
        } else {
            format!("Active: {}", clip_str(sel.launch_args.trim(), 38))
        };
        let enabled_models_count = sel.models.iter().filter(|m| m.enabled).count();

        let pid_method = sel.id.clone();
        let pid_bin = sel.id.clone();
        let lbl_bin = sel.label.clone();
        let pid_args = sel.id.clone();
        let lbl_args = sel.label.clone();
        let pid_use = sel.id.clone();
        let default_model = sel.default_model_id.clone();
        let sel_label_use = sel.label.clone();
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);
        let is_dark = pal.scheme == ColorScheme::Dark;

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Runtime"),
            )
            // Sign-in method (selectable dropdown menu instead of click-to-cycle)
            .child({
                let methods: Vec<String> = if sel.available_sign_in_methods.is_empty() {
                    vec![current_method.clone()]
                } else {
                    sel.available_sign_in_methods.clone()
                };
                let mut method_block = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(to_gpui_rgba(pal.fg_bright))
                                            .child("Sign-in method"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .child(signin_desc),
                                    ),
                            )
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("cag-signin-method-select")
                                        .px(px(11.0))
                                        .py(px(5.5))
                                        .rounded(px(7.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .border_1()
                                        .border_color(to_gpui_rgba(if self.signin_dropdown_open {
                                            pal.accent_bright
                                        } else {
                                            pal.border
                                        }))
                                        .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                        .flex_shrink_0()
                                        .text_size(px(11.5))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .cursor_pointer(),
                                    elev_press_bg,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.signin_dropdown_open = !this.signin_dropdown_open;
                                        cx.notify();
                                    }),
                                )
                                .child(format!("{current_method} ▾")),
                            ),
                    );
                if self.signin_dropdown_open {
                    let mut menu = div()
                        .ml_auto()
                        .w(px(220.0))
                        .p(px(4.0))
                        .rounded(px(7.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_strong))
                        .flex()
                        .flex_col()
                        .gap(px(2.0));
                    for (m_idx, m_label) in methods.into_iter().enumerate() {
                        let is_cur = m_label == current_method;
                        let pid_set = pid_method.clone();
                        let val_set = m_label.clone();
                        menu = menu.child(
                            motion::tactile_active(
                                div()
                                    .id(SharedString::from(format!("cag-signin-opt-{m_idx}")))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(to_gpui_rgba(if is_cur {
                                        t3_soft_fill(pal)
                                    } else {
                                        pal.surface_elev
                                    }))
                                    .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(if is_cur {
                                        pal.fg_bright
                                    } else {
                                        pal.fg_soft
                                    }))
                                    .cursor_pointer(),
                                elev_press_bg,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(p) = this
                                        .orchestrator
                                        .providers
                                        .iter_mut()
                                        .find(|p| p.id == pid_set)
                                    {
                                        p.sign_in_method = val_set.clone();
                                    }
                                    this.signin_dropdown_open = false;
                                    this.persist_orchestrator();
                                    this.status_banner =
                                        format!("Sign-in method set to {val_set}");
                                    cx.notify();
                                }),
                            )
                            .child(m_label)
                            .when(is_cur, |el| {
                                el.child(icon(
                                    IconKind::Check,
                                    11.0,
                                    to_gpui_rgba(pal.fg_bright),
                                ))
                            }),
                        );
                    }
                    method_block = method_block.child(motion::animate_enter_y_elevated(
                        "cag-signin-menu-in",
                        4.0,
                        motion::DUR_FAST,
                        motion::surface_shadow_lg(is_dark),
                        menu,
                    ));
                }
                method_block
            })
            // Binary path override
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Binary path"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(bin_hint),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(div().w(px(184.0)).child(render_compact_input(
                                self,
                                "in-provider-binary-path",
                                InputTarget::ProviderBinaryPath,
                                "Automatic (PATH)",
                                pal,
                                cx,
                            )))
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("cag-apply-binary-path")
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border))
                                        .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .cursor_pointer(),
                                    elev_press_bg,
                                )
                                .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let val = this
                                                .inputs
                                                .get(InputTarget::ProviderBinaryPath)
                                                .trim()
                                                .to_owned();
                                            this.orchestrator
                                                .set_provider_binary_path(&pid_bin, &val);
                                            this.persist_orchestrator();
                                            this.focused_input = None;
                                            this.status_banner = if val.is_empty() {
                                                format!(
                                                    "Reset {lbl_bin} binary path to Automatic (PATH)"
                                                )
                                            } else {
                                                format!("Set {lbl_bin} binary path to {val}")
                                            };
                                            cx.notify();
                                        }),
                                    )
                                    .child("Apply"),
                            ),
                    ),
            )
            // Launch arguments
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Launch arguments"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(args_hint),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(div().w(px(184.0)).child(render_compact_input(
                                self,
                                "in-provider-launch-args",
                                InputTarget::ProviderLaunchArgs,
                                "e.g. --chrome",
                                pal,
                                cx,
                            )))
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("cag-apply-launch-args")
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border))
                                        .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .cursor_pointer(),
                                    elev_press_bg,
                                )
                                .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let val = this
                                                .inputs
                                                .get(InputTarget::ProviderLaunchArgs)
                                                .trim()
                                                .to_owned();
                                            this.orchestrator
                                                .set_provider_launch_args(&pid_args, &val);
                                            this.persist_orchestrator();
                                            this.focused_input = None;
                                            this.status_banner = if val.is_empty() {
                                                format!("Cleared launch arguments for {lbl_args}")
                                            } else {
                                                format!("Updated launch arguments for {lbl_args}")
                                            };
                                            cx.notify();
                                        }),
                                    )
                                    .child("Apply"),
                            ),
                    ),
            )
            // Active Quant provider selector row
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .pt(px(2.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Active Quant provider"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(format!(
                                        "{enabled_models_count}/{} models enabled via ACP v1",
                                        sel.models.len()
                                    )),
                            ),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-use-in-chat")
                                .px(px(12.0))
                                .py(px(5.5))
                                .rounded(px(7.0))
                                .bg(to_gpui_rgba(if is_active_chat {
                                    t3_soft_fill(pal)
                                } else {
                                    pal.surface_elev
                                }))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.orchestrator
                                        .select_provider_model(&pid_use, &default_model);
                                    this.selected_provider_id = pid_use.clone();
                                    this.model_picker_tab = pid_use.clone();
                                    this.persist_orchestrator();
                                    this.status_banner =
                                        format!("Quant chat now using {sel_label_use}");
                                    cx.notify();
                                }),
                            )
                            .child(if is_active_chat {
                                "✓ Active in chat"
                            } else {
                                "Use in chat"
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_provider_env_section(
        &self,
        sel: &ProviderInstance,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let show_add = self.show_add_env_var;
        let is_secret = self.provider_env_sensitive;
        let pid_save = sel.id.clone();
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);
        let press_bg = motion::active_tint(pal.bg, pal);

        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Environment"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(format!("Variables · {}", sel.env_vars.len())),
                            ),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-toggle-add-env")
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.show_add_env_var = !this.show_add_env_var;
                                    if this.show_add_env_var {
                                        this.focused_input = Some(InputTarget::ProviderEnvKey);
                                    } else {
                                        this.focused_input = None;
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(if show_add { "Cancel" } else { "+ Add variable" }),
                    ),
            );

        if show_add {
            section = section.child(
                div()
                    .p(px(8.0))
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(t3_card_bg(pal)))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(132.0)).child(render_compact_input(
                        self,
                        "in-provider-env-key",
                        InputTarget::ProviderEnvKey,
                        "KEY_NAME",
                        pal,
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(80.0)).child(render_compact_input(
                        self,
                        "in-provider-env-val",
                        InputTarget::ProviderEnvValue,
                        "value",
                        pal,
                        cx,
                    )))
                    .child({
                        let sens_bg = if is_secret {
                            t3_soft_fill(pal)
                        } else {
                            pal.bg
                        };
                        motion::interactive_outlined(
                            div()
                                .id("cag-env-sensitive-toggle")
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(sens_bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(if is_secret {
                                    pal.fg_bright
                                } else {
                                    pal.fg_soft
                                }))
                                .cursor_pointer(),
                            sens_bg,
                            pal.border,
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.provider_env_sensitive = !this.provider_env_sensitive;
                                cx.notify();
                            }),
                        )
                        .child(icon(
                            if is_secret {
                                IconKind::Lock
                            } else {
                                IconKind::Eye
                            },
                            10.5,
                            to_gpui_rgba(if is_secret {
                                t3_amber(pal)
                            } else {
                                pal.fg_muted
                            }),
                        ))
                        .child(if is_secret { "Secret" } else { "Plain" })
                    })
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("cag-env-save")
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let k = this
                                        .inputs
                                        .get(InputTarget::ProviderEnvKey)
                                        .trim()
                                        .to_owned();
                                    let v = this
                                        .inputs
                                        .get(InputTarget::ProviderEnvValue)
                                        .to_owned();
                                    let sens = this.provider_env_sensitive;
                                    match this
                                        .orchestrator
                                        .upsert_provider_env_var(&pid_save, &k, &v, sens)
                                    {
                                        Ok(saved) => {
                                            this.inputs.clear(InputTarget::ProviderEnvKey);
                                            this.inputs.clear(InputTarget::ProviderEnvValue);
                                            this.show_add_env_var = false;
                                            this.focused_input = None;
                                            this.persist_orchestrator();
                                            this.status_banner =
                                                format!("Saved environment variable {saved}");
                                        }
                                        Err(err) => {
                                            this.status_banner = err;
                                        }
                                    }
                                    cx.notify();
                                }),
                            )
                            .child("Save"),
                    ),
            );
        }

        if sel.env_vars.is_empty() {
            if !show_add {
                section = section.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child("No custom environment variables configured."),
                );
            }
        } else {
            let mut rows = div().flex().flex_col().gap(px(4.0));
            for (e_idx, env) in sel.env_vars.iter().enumerate() {
                let pid_rm = sel.id.clone();
                let key_rm = env.key.clone();
                let val_display = if env.sensitive {
                    "••••••••".to_owned()
                } else {
                    clip_str(&env.value, 28)
                };
                let hover_bg = pal.surface_elev;

                rows = rows.child(
                    div()
                        .id(SharedString::from(format!("cag-env-row-{e_idx}")))
                        .px(px(9.0))
                        .py(px(5.5))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(t3_card_bg(pal)))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .whitespace_nowrap()
                                        .child(env.key.clone()),
                                )
                                .when(env.sensitive, |el| {
                                    el.child(icon(
                                        IconKind::Lock,
                                        10.0,
                                        to_gpui_rgba(pal.fg_muted),
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(10.5))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .whitespace_nowrap()
                                        .child(val_display),
                                )
                                .child(
                                    motion::tactile_active(
                                        div()
                                            .id(SharedString::from(format!("cag-env-rm-{e_idx}")))
                                            .w(px(20.0))
                                            .h(px(20.0))
                                            .rounded(px(4.0))
                                            .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.0))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .cursor_pointer(),
                                        press_bg,
                                    )
                                    .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if this
                                                    .orchestrator
                                                    .remove_provider_env_var(&pid_rm, &key_rm)
                                                {
                                                    this.persist_orchestrator();
                                                    this.status_banner =
                                                        format!("Removed env var {key_rm}");
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child("×"),
                                ),
                        ),
                );
            }
            section = section.child(rows);
        }

        section.into_any_element()
    }

    fn render_provider_models_section(
        &self,
        sel: &ProviderInstance,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = sel.models.len();
        let fav_count = sel.models.iter().filter(|m| m.favorite).count();
        let hidden_count = sel.models.iter().filter(|m| !m.enabled).count();
        let all_enabled = hidden_count == 0 && total > 0;
        let allow_custom = galer_acp::provider_driver_family(&sel.id) != "antigravity";
        let show_add = allow_custom && self.show_add_custom_model;
        let filter_q = self
            .inputs
            .get(InputTarget::ProviderModelFilter)
            .trim()
            .to_lowercase();

        let pid_bulk = sel.id.clone();
        let pid_add = sel.id.clone();
        let hover_bg = pal.surface_elev;
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);
        let press_bg = motion::active_tint(pal.bg, pal);

        let mut header_actions = div().flex().items_center().gap(px(6.0)).flex_shrink_0().child(
            motion::tactile_active(
                div()
                    .id("cag-models-bulk-toggle")
                    .px(px(8.5))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border))
                    .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .cursor_pointer(),
                elev_press_bg,
            )
            .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let next = !all_enabled;
                        this.orchestrator.set_all_models_enabled(&pid_bulk, next);
                        this.persist_orchestrator();
                        this.status_banner = if next {
                            "Enabled all models on provider".to_owned()
                        } else {
                            "Disabled all models on provider".to_owned()
                        };
                        cx.notify();
                    }),
                )
                .child(if all_enabled {
                    "Disable all"
                } else {
                    "Enable all"
                }),
        );

        if allow_custom {
            header_actions = header_actions.child(
                motion::tactile_active(
                    div()
                        .id("cag-toggle-add-custom-model")
                        .px(px(8.5))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border))
                        .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .cursor_pointer(),
                    elev_press_bg,
                )
                .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.show_add_custom_model = !this.show_add_custom_model;
                            if this.show_add_custom_model {
                                this.focused_input = Some(InputTarget::ProviderCustomModelSlug);
                            } else {
                                this.focused_input = None;
                            }
                            cx.notify();
                        }),
                    )
                    .child(if show_add {
                        "Cancel"
                    } else {
                        "+ Add custom model"
                    }),
            );
        }

        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pb(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("Models"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(format!(
                                        "{total} models · {fav_count} fav · {hidden_count} hidden"
                                    )),
                            ),
                    )
                    .child(header_actions),
            );

        if sel.models.len() > 5 {
            let mut filter_row = div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(icon(IconKind::Search, 11.5, to_gpui_rgba(pal.fg_muted)))
                .child(render_compact_input(
                    self,
                    "in-provider-model-filter",
                    InputTarget::ProviderModelFilter,
                    "Filter models...",
                    pal,
                    cx,
                ));
            if !filter_q.is_empty() {
                filter_row = filter_row.child(
                    motion::tactile_active(
                        div()
                            .id("cag-model-filter-clear")
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer(),
                        press_bg,
                    )
                    .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.inputs.clear(InputTarget::ProviderModelFilter);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 10.0, to_gpui_rgba(pal.fg_muted))),
                );
            }
            section = section.child(filter_row);
        }

        if show_add {
            section = section.child(
                div()
                    .p(px(8.0))
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(t3_card_bg(pal)))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(render_compact_input(
                        self,
                        "in-provider-custom-model",
                        InputTarget::ProviderCustomModelSlug,
                        "Model slug (e.g. claude-opus-4-6-custom)",
                        pal,
                        cx,
                    ))
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("cag-add-custom-model-submit")
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let slug = this
                                        .inputs
                                        .get(InputTarget::ProviderCustomModelSlug)
                                        .trim()
                                        .to_owned();
                                    match this.orchestrator.add_custom_model(&pid_add, &slug, None)
                                    {
                                        Ok(added) => {
                                            this.inputs
                                                .clear(InputTarget::ProviderCustomModelSlug);
                                            this.show_add_custom_model = false;
                                            this.focused_input = None;
                                            this.persist_orchestrator();
                                            this.status_banner =
                                                format!("Added custom model {added}");
                                        }
                                        Err(err) => {
                                            this.status_banner = err;
                                        }
                                    }
                                    cx.notify();
                                }),
                            )
                            .child("Add"),
                    ),
            );
        }

        let mut rows = div().flex().flex_col().gap(px(4.0));
        let mut shown = 0usize;
        for (m_idx, m) in sel.models.iter().enumerate() {
            if !filter_q.is_empty() {
                let hits = m.name.to_lowercase().contains(&filter_q)
                    || m.id.to_lowercase().contains(&filter_q)
                    || m.sub_provider
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(&filter_q));
                if !hits {
                    continue;
                }
            }
            shown += 1;

            let pid_fav = sel.id.clone();
            let mid_fav = m.id.clone();
            let mname_fav = m.name.clone();
            let pid_tog = sel.id.clone();
            let mid_tog = m.id.clone();
            let mname_tog = m.name.clone();
            let pid_rm = sel.id.clone();
            let mid_rm = m.id.clone();
            let mname_rm = m.name.clone();

            let star_col = if m.favorite {
                pal.flare_warm
            } else {
                with_alpha(pal.fg_muted, 145)
            };

            let mut title_line = div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(if m.enabled {
                            pal.fg_bright
                        } else {
                            pal.fg_muted
                        }))
                        .whitespace_nowrap()
                        .child(m.name.clone()),
                );

            if m.supports_fast || !m.service_tiers.is_empty() {
                title_line = title_line.child(render_cap_pill("Fast", false, pal));
            }
            if m.supports_ultracode {
                title_line = title_line.child(render_cap_pill("Ultracode", true, pal));
            }
            if m.is_custom {
                title_line = title_line.child(render_cap_pill("Custom", true, pal));
            }
            if m.is_legacy {
                title_line = title_line.child(render_cap_pill("Legacy", false, pal));
            }

            let mut right_ctrl = div().flex().items_center().gap(px(7.0)).flex_shrink_0();
            if m.is_custom {
                right_ctrl = right_ctrl.child(
                    motion::tactile_active(
                        div()
                            .id(SharedString::from(format!("cag-m-rm-{m_idx}")))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .cursor_pointer(),
                        press_bg,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.orchestrator.remove_custom_model(&pid_rm, &mid_rm) {
                                this.persist_orchestrator();
                                this.status_banner =
                                    format!("Removed custom model {mname_rm}");
                            }
                            cx.notify();
                        }),
                    )
                    .child("×"),
                );
            }
            right_ctrl = right_ctrl.child(render_t3_toggle_pill(
                SharedString::from(format!("cag-m-tog-{}-{m_idx}", sel.id)),
                m.enabled,
                pal,
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    let on = this.orchestrator.toggle_model_enabled(&pid_tog, &mid_tog);
                    this.persist_orchestrator();
                    this.status_banner = format!(
                        "{} {mname_tog}",
                        if on { "Enabled" } else { "Hidden" }
                    );
                    cx.notify();
                },
                cx,
            ));

            rows = rows.child(
                div()
                    .id(SharedString::from(format!("cag-m-row-{m_idx}")))
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(t3_card_bg(pal)))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id(SharedString::from(format!("cag-m-fav-{m_idx}")))
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded(px(4.0))
                                        .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .cursor_pointer(),
                                    press_bg,
                                )
                                .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let fav = this
                                                .orchestrator
                                                .toggle_model_favorite(&pid_fav, &mid_fav);
                                            this.persist_orchestrator();
                                            this.status_banner = if fav {
                                                format!("Pinned {mname_fav} to Favorites")
                                            } else {
                                                format!("Unpinned {mname_fav}")
                                            };
                                            cx.notify();
                                        }),
                                    )
                                    .child(icon(IconKind::Star, 11.5, to_gpui_rgba(star_col))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .child(title_line)
                                    .child(
                                        div()
                                            .font_family(crate::MONO_FONT)
                                            .text_size(px(10.0))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(format!("{} · {}", m.id, m.context_window)),
                                    ),
                            ),
                    )
                    .child(right_ctrl),
            );
        }

        if shown == 0 {
            rows = rows.child(
                div()
                    .py(px(14.0))
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("No models match your filter."),
            );
        }

        section.child(rows).into_any_element()
    }

    fn render_agent_setup_registry(&self, pal: ThemePalette, cx: &mut Context<Self>) -> AnyElement {
        let query = self
            .inputs
            .get(InputTarget::AcpRegistrySearch)
            .trim()
            .to_lowercase();
        let hover_bg = pal.surface_elev;
        let press_bg = motion::active_tint(pal.bg, pal);
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);

        let filtered: Vec<_> = self
            .orchestrator
            .registry
            .iter()
            .filter(|e| {
                query.is_empty()
                    || e.name.to_lowercase().contains(&query)
                    || e.id.to_lowercase().contains(&query)
                    || e.description.to_lowercase().contains(&query)
                    || e.command.to_lowercase().contains(&query)
                    || e.distribution.to_lowercase().contains(&query)
            })
            .collect();

        let mut list = div()
            .id("cag-registry-scroll")
            .flex_1()
            .min_h(px(0.0))
            .px(px(20.0))
            .flex()
            .flex_col()
            .overflow_y_scroll();

        if filtered.is_empty() {
            list = list.child(
                div()
                    .py(px(16.0))
                    .text_size(px(11.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("No ACP registry entries match your search. Enter a local stdio command below."),
            );
        } else {
            let total = filtered.len();
            for (idx, entry) in filtered.into_iter().enumerate() {
                let eid = entry.id.clone();
                let added = entry.added;

                let mut row = div()
                    .id(SharedString::from(format!("cag-reg-row-{idx}")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .py(px(10.0));

                if idx + 1 < total {
                    row = row
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint));
                }

                row = row
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(provider_logo(&entry.id, 18.0, pal))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                                    .child(entry.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                                    .child(format!(
                                                        "v{} · {}",
                                                        entry.version, entry.distribution
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(to_gpui_rgba(pal.fg_soft))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(entry.description.clone()),
                                    ),
                            ),
                    )
                    .child(if added {
                        div()
                            .id(SharedString::from(format!("cag-reg-add-{idx}")))
                            .px(px(6.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(t3_emerald(pal)))
                            .flex_shrink_0()
                            .child("✓ Added")
                            .into_any_element()
                    } else {
                        motion::tactile_active(
                            div()
                                .id(SharedString::from(format!("cag-reg-add-{idx}")))
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .flex_shrink_0()
                                .cursor_pointer(),
                            press_bg,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(msg) = this.orchestrator.add_registry_agent(&eid) {
                                    this.status_banner = msg;
                                    cx.notify();
                                }
                            }),
                        )
                        .child("+ Add")
                        .into_any_element()
                    });

                list = list.child(row);
            }
        }

        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(20.0))
                    .pt(px(12.0))
                    .pb(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(render_text_input(
                        self,
                        "in-acp-registry-search",
                        InputTarget::AcpRegistrySearch,
                        "Search ACP registry (goose, kiro, aider, amp, cline)...",
                        pal,
                        false,
                        cx,
                    )))
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-registry-sync-live")
                                .px(px(10.0))
                                .h(px(28.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.refresh_acp_registry_async(cx);
                                }),
                            )
                            .child(icon(IconKind::SyncArrows, 11.0, to_gpui_rgba(pal.fg_soft)))
                            .child("Sync"),
                    ),
            )
            .child(list)
            .child(
                div()
                    .px(px(20.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .flex_shrink_0()
                            .child("Enter manually"),
                    )
                    .child(div().flex_1().child(render_compact_input(
                        self,
                        "in-custom-acp-cmd",
                        InputTarget::CustomAcpCmd,
                        "e.g. goose acp or my-agent --acp",
                        pal,
                        cx,
                    )))
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-add-local-btn")
                                .px(px(10.0))
                                .h(px(26.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .flex_shrink_0()
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    submit_input(this, InputTarget::CustomAcpCmd, cx);
                                }),
                            )
                            .child("Add"),
                    ),
            )
            .into_any_element()
    }

    fn render_agent_setup_probe(&self, pal: ThemePalette, cx: &mut Context<Self>) -> AnyElement {
        let active_pid = self
            .orchestrator
            .active_thread()
            .map_or_else(|| self.selected_provider_id.clone(), |t| t.provider_id.clone());
        let hover_bg = t3_soft_fill(pal);
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);

        let mut probe_section = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("ACP v1 probe"),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("cag-run-probe")
                                .px(px(10.0))
                                .py(px(4.5))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.probe_provider_async(active_pid.clone(), false, cx);
                                }),
                            )
                            .child("Run probe"),
                    ),
            );

        if let Some(probe) = &self.orchestrator.last_probe {
            let ok_col = if probe.ready {
                t3_emerald(pal)
            } else {
                t3_amber(pal)
            };
            let rows = [
                ("Protocol", format!("ACP v{}", probe.protocol_version)),
                (
                    "Agent",
                    format!(
                        "{} · {}",
                        probe.agent_title,
                        if probe.ready { "Ready" } else { "Sign in required" }
                    ),
                ),
                ("Session", probe.session_id.clone()),
                ("Auth", probe.auth_methods.join(", ")),
                ("Models", format!("{} available", probe.models_count)),
                ("Detail", probe.detail.clone()),
            ];

            let mut table = div().flex().flex_col().child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border))
                    .child(
                        div()
                            .w(px(120.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("Check"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("Result"),
                    ),
            );

            for (k, v) in rows {
                table = table.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .py(px(7.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .child(
                            div()
                                .w(px(120.0))
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .child(k),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .text_color(to_gpui_rgba(if k == "Agent" {
                                    ok_col
                                } else {
                                    pal.fg_bright
                                }))
                                .child(v),
                        ),
                );
            }
            probe_section = probe_section.child(table);
        } else {
            probe_section = probe_section.child(
                div()
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .text_size(px(11.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("No probe run yet. Run a disposable initialize + session/new check above or click Probe on any agent."),
            );
        }

        let mut threads_col = div().flex().flex_col().child(
            div()
                .pb(px(6.0))
                .border_b_1()
                .border_color(to_gpui_rgba(pal.border))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_gpui_rgba(pal.fg_bright))
                .child(format!("Sessions ({})", self.orchestrator.threads.len())),
        );

        let total_threads = self.orchestrator.threads.len();
        for (idx, t) in self.orchestrator.threads.iter().enumerate() {
            let st_col = thread_status_color(t.status, pal);
            let open_tid = t.id.clone();
            let ttitle = t.title.clone();

            let mut row = div()
                .id(SharedString::from(format!("cag-thr-{idx}")))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .py(px(9.0));

            if idx + 1 < total_threads {
                row = row
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border_faint));
            }

            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded(px(99.0))
                                .bg(to_gpui_rgba(st_col))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(1.5))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(t.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(format!(
                                            "{} · {} · {} · {}",
                                            t.role,
                                            t.provider_id,
                                            t.model_id,
                                            thread_status_label(t.status)
                                        )),
                                ),
                        ),
                )
                .child(
                    motion::interactive_pill(
                        div()
                            .id(SharedString::from(format!("cag-thr-open-{idx}")))
                            .px(px(6.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .cursor_pointer(),
                        Rgba8::rgba(0, 0, 0, 0),
                        pal,
                    )
                    .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.orchestrator.active_thread_id = open_tid.clone();
                                this.quant_panel_view = QuantPanelView::Chat;
                                this.status_banner = format!("Opened thread: {ttitle}");
                                close_all_popovers(this);
                                this.dispatch_command(
                                    "quant:toggle",
                                    json!({ "open": true }),
                                    cx,
                                );
                            }),
                        )
                        .child("Open ›"),
                );

            threads_col = threads_col.child(row);
        }

        div()
            .id("cag-probe-scroll")
            .flex_1()
            .min_h(px(0.0))
            .px(px(20.0))
            .py(px(14.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .overflow_y_scroll()
            .child(probe_section)
            .child(threads_col)
            .into_any_element()
    }

    // 21b. T3 Code Workflows Inbox & Swarm Control Plane Modal (`WorkflowsPage` + `WorkflowInbox` + `WorkflowRunTrack`, 920x580)
    fn render_workflows_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let scope = self.workflows_scope;
        let counts = self.orchestrator.counts();
        let amber = t3_amber(pal);
        let tab_active_bg = t3_soft_fill(pal);
        let hover_bg = pal.surface_elev;
        let press_bg = motion::active_tint(pal.bg, pal);
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);

        // Clean borderless header tab strip (`Needs you (N)` · `All runs (N)` · `Definitions`)
        let scope_tabs = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child({
                let sel = scope == WorkflowsScopeTab::NeedsYou;
                let mut tab_el = motion::tactile_active(
                    div()
                        .id("wf-scope-needs")
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(9.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(if sel { tab_active_bg } else { pal.bg }))
                        .when(!sel, |el| el.hover(move |s| s.bg(to_gpui_rgba(hover_bg))))
                        .cursor_pointer(),
                    press_bg,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.workflows_scope = WorkflowsScopeTab::NeedsYou;
                        cx.notify();
                    }),
                );
                if counts.needs_you > 0 {
                    tab_el = tab_el.child(motion::pulsing_dot("wf-needs-dot", 5.5, amber));
                }
                tab_el.child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(if sel { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_muted }))
                        .child(format!("Needs you ({})", counts.needs_you)),
                )
            })
            .child({
                let sel = scope == WorkflowsScopeTab::AllRuns;
                motion::tactile_active(
                    div()
                        .id("wf-scope-all")
                        .px(px(9.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(if sel { tab_active_bg } else { pal.bg }))
                        .when(!sel, |el| el.hover(move |s| s.bg(to_gpui_rgba(hover_bg))))
                        .text_size(px(11.5))
                        .font_weight(if sel { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_muted }))
                        .cursor_pointer(),
                    press_bg,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.workflows_scope = WorkflowsScopeTab::AllRuns;
                        cx.notify();
                    }),
                )
                .child(format!("All runs ({})", counts.total))
            })
            .child({
                let sel = scope == WorkflowsScopeTab::Definitions;
                motion::tactile_active(
                    div()
                        .id("wf-scope-defs")
                        .px(px(9.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(if sel { tab_active_bg } else { pal.bg }))
                        .when(!sel, |el| el.hover(move |s| s.bg(to_gpui_rgba(hover_bg))))
                        .text_size(px(11.5))
                        .font_weight(if sel { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_muted }))
                        .cursor_pointer(),
                    press_bg,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.workflows_scope = WorkflowsScopeTab::Definitions;
                        cx.notify();
                    }),
                )
                .child("Definitions")
            });

        let header = div()
            .h(px(44.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .px(px(16.0))
            .bg(to_gpui_rgba(pal.bg))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("Workflows"),
                    )
                    .child(scope_tabs),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div().w(px(184.0)).child(render_compact_input(
                            self,
                            "in-wf-swarm-goal",
                            InputTarget::SwarmGoal,
                            "Swarm goal...",
                            pal,
                            cx,
                        )),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("wf-launch-swarm-btn")
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(tab_active_bg)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .flex_shrink_0()
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if this.workflows_scope == WorkflowsScopeTab::Definitions {
                                    this.workflows_scope = WorkflowsScopeTab::NeedsYou;
                                }
                                submit_input(this, InputTarget::SwarmGoal, cx);
                            }),
                        )
                        .child("+ Run swarm"),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("wf-modal-close")
                                .p(px(5.0))
                                .rounded(px(6.0))
                                .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                .cursor_pointer(),
                            press_bg,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            );

        let body: AnyElement = if scope == WorkflowsScopeTab::Definitions {
            self.render_workflows_definitions(pal, cx)
        } else {
            let filtered: Vec<&WorkflowRun> = self
                .orchestrator
                .runs
                .iter()
                .filter(|r| scope == WorkflowsScopeTab::AllRuns || r.needs_you())
                .collect();

            let selected_run: Option<&WorkflowRun> = filtered
                .iter()
                .copied()
                .find(|r| r.run_id == self.selected_workflow_run_id)
                .or_else(|| filtered.first().copied());

            let selected_id = selected_run.map_or("", |r| r.run_id.as_str());
            let left_list = self.render_workflows_run_list(&filtered, selected_id, pal, cx);
            let right_detail: AnyElement = match selected_run {
                Some(run) => self.render_workflows_run_inspector(run, pal, cx),
                None => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .p(px(28.0))
                    .child(icon(IconKind::Workflow, 20.0, to_gpui_rgba(pal.fg_muted)))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("No workflow selected"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Run a swarm above or switch to All runs to inspect completed executions."),
                    )
                    .into_any_element(),
            };

            div()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(left_list)
                .child(right_detail)
                .into_any_element()
        };

        isolate_overlay_surface(
            div()
                .id("modal-workflows")
                .w(px(920.0))
                .h(px(580.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border))
                .flex()
                .flex_col()
                .overflow_hidden(),
        )
            .child(header)
            .child(body)
    }

    fn render_workflows_definitions(&self, pal: ThemePalette, cx: &mut Context<Self>) -> AnyElement {
        let code_bg = t3_card_bg(pal);
        let hover_bg = t3_soft_fill(pal);
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);
        let mut list = div()
            .id("wf-defs-scroll")
            .flex_1()
            .min_h(px(0.0))
            .px(px(24.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .overflow_y_scroll();

        let total = self.orchestrator.definitions.len();
        for (idx, def) in self.orchestrator.definitions.iter().enumerate() {
            let run_goal = format!("{} ({})", def.title, def.name);
            let meta_line = format!(
                "{}@v{} · triggers: {} · roles: {}",
                def.name,
                def.version,
                def.triggers.join(", "),
                def.swarm_roles.join(", ")
            );

            let mut toml_block = div()
                .p(px(11.0))
                .rounded(px(8.0))
                .bg(to_gpui_rgba(code_bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .flex()
                .flex_col()
                .gap(px(1.5))
                .font_family(crate::MONO_FONT)
                .text_size(px(10.5));

            for line in def.source_toml.lines() {
                let col = if line.trim_start().starts_with('[') {
                    pal.fg_bright
                } else {
                    pal.fg_muted
                };
                toml_block = toml_block.child(
                    div()
                        .text_color(to_gpui_rgba(col))
                        .child(if line.is_empty() {
                            " ".to_owned()
                        } else {
                            line.to_owned()
                        }),
                );
            }

            let mut section = div()
                .id(SharedString::from(format!("wf-def-card-{idx}")))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0));

            if idx + 1 < total {
                section = section
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border_faint));
            }

            section = section
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(def.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(meta_line),
                                ),
                        )
                        .child(
                            motion::tactile_active(
                                div()
                                    .id(SharedString::from(format!("wf-def-run-{idx}")))
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(to_gpui_rgba(pal.surface_elev))
                                    .border_1()
                                    .border_color(to_gpui_rgba(pal.border))
                                    .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .flex_shrink_0()
                                    .cursor_pointer(),
                                elev_press_bg,
                            )
                            .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.workflows_scope = WorkflowsScopeTab::NeedsYou;
                                        this.launch_async_swarm(&run_goal, cx);
                                    }),
                                )
                                .child("Run swarm"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(pal.fg_soft))
                        .child(def.description.clone()),
                )
                .child(toml_block);

            list = list.child(section);
        }

        list.into_any_element()
    }

    fn render_workflows_run_list(
        &self,
        filtered: &[&WorkflowRun],
        selected_id: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = pal.surface_elev;
        let press_bg = motion::active_tint(pal.bg, pal);
        let elev_press_bg = motion::active_tint(pal.surface_elev, pal);
        let mut col = div()
            .id("wf-runs-list")
            .w(px(310.0))
            .flex_shrink_0()
            .h_full()
            .bg(to_gpui_rgba(pal.bg))
            .border_r_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .flex()
            .flex_col()
            .overflow_y_scroll();

        if filtered.is_empty() {
            col = col.child(
                div()
                    .px(px(20.0))
                    .py(px(28.0))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("All caught up"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("No workflow runs currently require your input."),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("wf-show-all-runs-btn")
                                .mt(px(2.0))
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .hover(move |s| s.bg(to_gpui_rgba(t3_soft_fill(pal))))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            elev_press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.workflows_scope = WorkflowsScopeTab::AllRuns;
                                    cx.notify();
                                }),
                            )
                            .child("Show all runs"),
                    ),
            );
            return col.into_any_element();
        }

        for (idx, run) in filtered.iter().enumerate() {
            let sel = run.run_id == selected_id;
            let tone = run.tone();
            let rid = run.run_id.clone();
            let sym_text = short_symbol(&run.symbol);
            let child_cnt = run.children.len();
            let age_text = compact_age(&run.updated_at);
            let (chip_letters, chip_bg, chip_fg) =
                workflow_chip_meta(&run.workflow, &run.title, pal);

            let waiting_status = run.questions.first().map(|q| q.name.replace(['-', '_'], " "));
            let (status_line, status_col) = match waiting_status {
                Some(label) => (label, t3_amber(pal)),
                None => (run.phase_text(), pal.fg_muted),
            };

            let right_meta = if child_cnt > 0 {
                format!("{child_cnt} agents · {age_text}")
            } else {
                age_text
            };

            let display_title = if run.title.chars().count() > 24 {
                let cut: String = run.title.chars().take(23).collect();
                format!("{cut}…")
            } else {
                run.title.clone()
            };

            col = col.child(
                motion::tactile_active(
                    div()
                        .id(SharedString::from(format!("wf-run-row-{idx}")))
                        .px(px(14.0))
                        .py(px(10.0))
                        .bg(to_gpui_rgba(if sel { pal.surface_elev } else { pal.bg }))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .when(!sel, |el| el.hover(move |s| s.bg(to_gpui_rgba(hover_bg))))
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .cursor_pointer(),
                    if sel { elev_press_bg } else { press_bg },
                )
                .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.selected_workflow_run_id = rid.clone();
                            cx.notify();
                        }),
                    )
                    // Line 1: 18x18 WorkflowChip + medium title + muted right-aligned symbol
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .rounded(px(4.0))
                                            .bg(to_gpui_rgba(chip_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .text_size(px(8.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgba(chip_fg))
                                            .child(chip_letters),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(to_gpui_rgba(if sel {
                                                pal.fg_bright
                                            } else {
                                                pal.fg
                                            }))
                                            .child(display_title),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .flex_shrink_0()
                                    .child(sym_text),
                            ),
                    )
                    // Line 2: minimalist 8-dot T3 track + muted counter
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(render_workflow_dot_track(
                                run.done_steps(),
                                run.ended_at.is_none(),
                                tone,
                                8,
                                pal,
                            ))
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .flex_shrink_0()
                                    .child(format!("{}/{}", run.done_steps(), run.steps.len())),
                            ),
                    )
                    // Line 3: quiet status line + right-aligned agent count & age
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(status_col))
                                    .child(status_line),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .flex_shrink_0()
                                    .child(right_meta),
                            ),
                    ),
            );
        }

        col.into_any_element()
    }

    fn render_workflows_run_inspector(
        &self,
        run: &WorkflowRun,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_paused = run.status == WorkflowRunStatus::Paused;
        let rid_step = run.run_id.clone();
        let rid_pause = run.run_id.clone();
        let rid_cancel = run.run_id.clone();
        let hover_bg = pal.surface_elev;
        let press_bg = motion::active_tint(pal.bg, pal);
        let cancel_press = motion::active_tint(t3_rose_bg(), pal);

        let mut inspector = div()
            .id("wf-run-inspector")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .px(px(24.0))
            .py(px(18.0))
            .bg(to_gpui_rgba(pal.bg))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .overflow_y_scroll();

        // Clean unboxed editorial header + quiet text controls (Step · Pause · Cancel)
        let mut header_block = div()
            .pb(px(14.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(run.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(format!(
                                        "{}@v{} · {} · started {}",
                                        run.workflow,
                                        run.version,
                                        short_symbol(&run.symbol),
                                        run.started_at
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("wf-ctrl-step")
                                        .px(px(7.0))
                                        .py(px(4.0))
                                        .rounded(px(5.0))
                                        .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                        .text_size(px(11.0))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .cursor_pointer(),
                                    press_bg,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.status_banner = this
                                            .orchestrator
                                            .control_workflow(&rid_step, "step");
                                        cx.notify();
                                    }),
                                )
                                .child("Step"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.border_strong))
                                    .child("·"),
                            )
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("wf-ctrl-pause")
                                        .px(px(7.0))
                                        .py(px(4.0))
                                        .rounded(px(5.0))
                                        .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                        .text_size(px(11.0))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .cursor_pointer(),
                                    press_bg,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let act = if is_paused { "resume" } else { "pause" };
                                        this.status_banner = this
                                            .orchestrator
                                            .control_workflow(&rid_pause, act);
                                        cx.notify();
                                    }),
                                )
                                .child(if is_paused { "Resume" } else { "Pause" }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.border_strong))
                                    .child("·"),
                            )
                            .child(
                                motion::tactile_active(
                                    div()
                                        .id("wf-ctrl-cancel")
                                        .px(px(7.0))
                                        .py(px(4.0))
                                        .rounded(px(5.0))
                                        .hover(move |s| s.bg(to_gpui_rgba(t3_rose_bg())))
                                        .text_size(px(11.0))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .cursor_pointer(),
                                    cancel_press,
                                )
                                .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.status_banner = this
                                                .orchestrator
                                                .control_workflow(&rid_cancel, "cancel");
                                            cx.notify();
                                        }),
                                    )
                                    .child("Cancel"),
                            ),
                    ),
            );

        if let Some(ref detail) = run.detail
            && run.questions.is_empty()
        {
            header_block = header_block.child(
                div()
                    .text_size(px(11.5))
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .child(detail.clone()),
            );
        }

        inspector = inspector.child(header_block);

        // T3 `APPROVAL NEEDED` Decision Block(s)
        for q in &run.questions {
            inspector = inspector.child(self.render_workflow_question_card(q, pal, cx));
        }

        // Clean Step Timeline (flat hairline-separated rows, zero pill badges)
        let mut steps_section = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Steps"),
                    )
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(format!("{}/{}", run.done_steps(), run.steps.len())),
                    ),
            );

        let step_total = run.steps.len();
        for (idx, step) in run.steps.iter().enumerate() {
            let is_pending = step.status == WorkflowStepStatus::Pending;
            let dot_col = step_status_color(step.status, pal);

            let dot_el: AnyElement = if is_pending {
                div()
                    .w(px(6.0))
                    .h(px(6.0))
                    .mt(px(5.0))
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_strong))
                    .flex_shrink_0()
                    .into_any_element()
            } else {
                div()
                    .w(px(6.0))
                    .h(px(6.0))
                    .mt(px(5.0))
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(dot_col))
                    .flex_shrink_0()
                    .into_any_element()
            };

            let mut title_line = div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(if is_pending {
                            pal.fg_muted
                        } else {
                            pal.fg_bright
                        }))
                        .child(step.name.clone()),
                );

            if let Some(ref role) = step.agent_role {
                let role_meta = match step.provider_id.as_deref() {
                    Some(prov) => format!("{role} · {prov}"),
                    None => role.clone(),
                };
                title_line = title_line.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(role_meta),
                );
            }

            let mut step_text = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(title_line);

            if let Some(summary) = step.result_summary.as_ref().or(step.detail.as_ref()) {
                step_text = step_text.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(if is_pending {
                            pal.fg_muted
                        } else {
                            pal.fg_soft
                        }))
                        .child(summary.clone()),
                );
            }

            let mut step_right = div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .flex_shrink_0()
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(step.started_at.clone()),
                );

            if let Some(ref tid) = step.thread_id {
                let open_tid = tid.clone();
                let sname = step.name.clone();
                step_right = step_right.child(
                    motion::tactile_active(
                        div()
                            .id(SharedString::from(format!("wf-step-thr-{idx}")))
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .cursor_pointer(),
                        press_bg,
                    )
                    .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.orchestrator.active_thread_id = open_tid.clone();
                                this.quant_panel_view = QuantPanelView::Chat;
                                this.status_banner = format!("Inspecting step thread: {sname}");
                                close_all_popovers(this);
                                this.dispatch_command("quant:toggle", json!({ "open": true }), cx);
                            }),
                        )
                        .child("Thread ›"),
                );
            }

            let mut step_row = div()
                .id(SharedString::from(format!("wf-step-row-{idx}")))
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .py(px(9.0));

            if idx + 1 < step_total {
                step_row = step_row
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border_faint));
            }

            steps_section = steps_section.child(
                step_row
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .items_start()
                            .gap(px(10.0))
                            .child(dot_el)
                            .child(step_text),
                    )
                    .child(step_right),
            );
        }

        inspector = inspector.child(steps_section);

        // Parallel Swarm Workers (`run.children`) — compact quiet rows with 5-dot mini track
        if !run.children.is_empty() {
            let mut workers_section = div().flex().flex_col().child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.border))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Swarm workers"),
                    )
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(format!("{}", run.children.len())),
                    ),
            );

            let worker_total = run.children.len();
            for (idx, child) in run.children.iter().enumerate() {
                let c_tone = child.tone();
                let worker_tid = child
                    .steps
                    .iter()
                    .find_map(|s| s.thread_id.clone())
                    .unwrap_or_else(|| self.orchestrator.active_thread_id.clone());
                let clean_title = child
                    .title
                    .strip_prefix("Worker · ")
                    .unwrap_or(&child.title)
                    .to_owned();
                let ctitle = clean_title.clone();
                let subtitle = child
                    .detail
                    .clone()
                    .unwrap_or_else(|| child.phase_text());

                let mut worker_row = div()
                    .id(SharedString::from(format!("wf-child-worker-{idx}")))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0));

                if idx + 1 < worker_total {
                    worker_row = worker_row
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint));
                }

                workers_section = workers_section.child(
                    worker_row
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(1.5))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(clean_title),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(subtitle),
                                ),
                        )
                        .child(div().w(px(88.0)).flex_shrink_0().child(
                            render_workflow_dot_track(
                                child.done_steps(),
                                child.ended_at.is_none(),
                                c_tone,
                                5,
                                pal,
                            ),
                        ))
                        .child(
                            motion::tactile_active(
                                div()
                                    .id(SharedString::from(format!("wf-child-inspect-{idx}")))
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                    .flex_shrink_0()
                                    .cursor_pointer(),
                                press_bg,
                            )
                            .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.orchestrator.active_thread_id = worker_tid.clone();
                                        this.quant_panel_view = QuantPanelView::Chat;
                                        this.status_banner =
                                            format!("Inspecting worker: {ctitle}");
                                        close_all_popovers(this);
                                        this.dispatch_command(
                                            "quant:toggle",
                                            json!({ "open": true }),
                                            cx,
                                        );
                                    }),
                                )
                                .child("Inspect ›"),
                        ),
                );
            }

            inspector = inspector.child(workers_section);
        }

        inspector.into_any_element()
    }

    fn render_workflow_question_card(
        &self,
        q: &WorkflowQuestion,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open_tid = q
            .thread_id
            .clone()
            .unwrap_or_else(|| self.orchestrator.active_thread_id.clone());
        let hover_bg = pal.surface_elev;
        let press_bg = motion::active_tint(pal.bg, pal);

        let mut choices_row = div().flex().items_center().gap(px(8.0)).pt(px(2.0));
        for (idx, choice) in q.choices.iter().enumerate() {
            let rid = q.run_id.clone();
            let qname = q.name.clone();
            let cid = choice.id.clone();

            let clean_label = choice
                .label
                .split_once(" · ")
                .filter(|(prefix, _)| prefix.chars().all(|c| c.is_ascii_digit()))
                .map_or_else(|| choice.label.clone(), |(_, rest)| rest.to_owned());

            let is_primary = choice.tone == "primary";
            let is_danger = choice.tone == "danger";

            let mut btn = div()
                .id(SharedString::from(format!("wf-choice-{idx}")))
                .flex_1()
                .min_w(px(0.0))
                .h(px(32.0))
                .px(px(12.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(11.5))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let note = this.inputs.get(InputTarget::WorkflowReason).trim().to_owned();
                        let reason = (!note.is_empty()).then_some(note.as_str());
                        let res = this.orchestrator.answer_workflow_question(
                            &mut this.engine,
                            &rid,
                            &qname,
                            &cid,
                            reason,
                        );
                        this.inputs.clear(InputTarget::WorkflowReason);
                        this.focused_input = None;
                        this.status_banner = res;
                        cx.notify();
                    }),
                );

            btn = if is_primary {
                motion::interactive_primary_btn(
                    btn.bg(to_gpui_rgba(t3_blue()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255))),
                    t3_blue(),
                )
            } else if is_danger {
                motion::interactive_pill(
                    btn.bg(to_gpui_rgba(t3_rose_bg()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(t3_rose_text(pal))),
                    t3_rose_bg(),
                    pal,
                )
            } else {
                motion::tactile_active(
                    btn.bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border))
                        .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.fg_bright)),
                    press_bg,
                )
            };

            choices_row = choices_row.child(btn.child(clean_label));
        }

        div()
            .p(px(16.0))
            .rounded(px(10.0))
            .bg(to_gpui_rgba(t3_card_bg(pal)))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("APPROVAL NEEDED"),
                    )
                    .child(
                        motion::tactile_active(
                            div()
                                .id("wf-q-open-thread")
                                .px(px(5.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .cursor_pointer(),
                            press_bg,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.orchestrator.active_thread_id = open_tid.clone();
                                    this.quant_panel_view = QuantPanelView::Chat;
                                    this.status_banner =
                                        "Opened coordinator thread from Workflows Inbox".to_owned();
                                    close_all_popovers(this);
                                    this.dispatch_command(
                                        "quant:toggle",
                                        json!({ "open": true }),
                                        cx,
                                    );
                                }),
                            )
                            .child("Open thread ›"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(q.title.clone()),
                    )
                    .when_some(q.quant_meta.as_ref(), |el, qmeta| {
                        el.child(crate::panels::render_quant_decision_meta_block(qmeta, pal))
                    })
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(q.prompt.clone()),
                    ),
            )
            .child(render_compact_input(
                self,
                "in-wf-reason",
                InputTarget::WorkflowReason,
                "Optional note...",
                pal,
                cx,
            ))
            .child(choices_row)
            .into_any_element()
    }

    // 22. Searchable Command Palette (`Ctrl+K`)
    fn render_command_palette_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let q = self
            .inputs
            .get(InputTarget::CommandPaletteSearch)
            .trim()
            .to_lowercase();
        let all = galer_engine::commands::all_commands();
        let filtered: Vec<_> = all
            .iter()
            .filter(|c| {
                q.is_empty()
                    || c.id.to_lowercase().contains(&q)
                    || c.label.to_lowercase().contains(&q)
                    || c.category.to_lowercase().contains(&q)
            })
            .collect();

        let mut list = div()
            .id("cp-list-scroll")
            .flex()
            .flex_col()
            .h(px(340.0))
            .min_h(px(0.0))
            .pr(px(4.0))
            .overflow_y_scroll()
            .gap(px(3.0));
        for (idx, cmd) in filtered.iter().enumerate() {
            let cid = cmd.id;
            list = list.child(
                motion::interactive_outlined(
                    div()
                        .id(SharedString::from(format!("cp-row-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(9.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .cursor_pointer(),
                    pal.bg,
                    pal.border_faint,
                    pal,
                )
                .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            close_all_popovers(this);
                            this.inputs.clear(InputTarget::CommandPaletteSearch);
                            execute_palette_command(this, cid, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(cmd.id),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(cmd.label),
                            ),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .font_family(crate::MONO_FONT)
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.quant_text))
                            .child(cmd.shortcut.unwrap_or(cmd.category)),
                    ),
            );
        }

        isolate_overlay_surface(
            div()
                .id("modal-command-palette")
                .w(px(548.0))
                .max_h(px(480.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(8.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(format!("Command Palette ({} Registered CommandSpecs)", all.len())),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("cp-close")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            )
            .child(render_text_input(
                self,
                "in-cmd-palette",
                InputTarget::CommandPaletteSearch,
                "Search 72 commands (chart:, router:, quant:, replay:, alerts:)...",
                pal,
                false,
                cx,
            ))
            .child(list)
    }

    // 23. Tray & Diagnostics Popover
    fn render_tray_popover(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let live = self.live_streaming;
        let db_str = self
            .db_path
            .as_ref()
            .map_or_else(|| "In-Memory Session".to_owned(), |p| p.display().to_string());

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-tray")
                .absolute()
                .top(px(40.0))
                .right(px(58.0))
                .w(px(292.0))
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(7.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("Watchlist Tray & Diagnostics"),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("tray-pop-x")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            );

        for (idx, sym) in self
            .engine
            .workspace
            .settings
            .tray_pinned
            .clone()
            .into_iter()
            .enumerate()
        {
            let sid = sym.as_str().to_owned();
            let q = self.engine.quotes.get(&sid);
            let px_str = q.map_or_else(
                || "-".to_owned(),
                |tick| format!("{} ({:+.2}%)", format_price(tick.last), tick.change_pct),
            );
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("tray-sym-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .font_family(crate::MONO_FONT)
                        .text_size(px(11.0))
                        .cursor_pointer(),
                    pal.bg,
                    pal,
                )
                .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            close_all_popovers(this);
                            this.dispatch_command("tray:openSymbol", json!({ "id": sid }), cx);
                        }),
                    )
                    .child(
                        div()
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(sym.symbol_part().to_owned()),
                    )
                    .child(div().text_color(to_gpui_rgba(pal.fg_soft)).child(px_str)),
            );
        }

        panel
            .child(setting_switch_row(
                "tray-live-sw",
                "Live Market Stream (1 Hz)",
                live,
                pal,
                |this, cx| {
                    this.set_live_streaming(!this.live_streaming, cx);
                },
                cx,
            ))
            .child(
                div()
                    .p(px(7.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(format!("Storage: {db_str}"))
                    .child(format!(
                        "Rev {} · {} tabs · {} series · {} drawings · {} cmds",
                        self.engine.workspace.revision,
                        self.engine.workspace.tabs.len(),
                        self.engine.series_cache.len(),
                        self.engine.drawings.objects.len(),
                        galer_engine::commands::all_commands().len()
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        motion::interactive_outlined(
                            div()
                                .id("tray-diag-btn")
                                .flex_1()
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .flex()
                                .justify_center()
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            pal.bg,
                            pal.border,
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.dispatch_command("diagnostics:collect", json!({}), cx);
                            }),
                        )
                        .child("Diagnostics"),
                    )
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("tray-png-btn")
                                .flex_1()
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .flex()
                                .justify_center()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                this.export_snapshot_png(cx);
                            }),
                        )
                        .child("Export PNG"),
                    ),
            )
    }

    /// Floating Favorites Drawing Bar anchored over the chart canvas.
    pub fn render_favorites_drawing_bar(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let armed = self.engine.workspace.armed_tool.as_deref();
        let is_dark = pal.scheme == ColorScheme::Dark;

        let mut bar = isolate_overlay_surface(
            div()
                .id("float-fav-draw-bar")
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(9.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong)),
        )
            .child(icon(IconKind::StarFilled, 12.0, to_gpui_rgba(pal.flare_warm)));

        for (idx, tid) in self.engine.workspace.favorite_tools.iter().enumerate() {
            let is_armed = armed == Some(tid.as_str());
            let tid_c = tid.clone();
            let tool_ik = drawing_tool_icon(tid);
            let tool_btn_el = div()
                .id(SharedString::from(format!("favbar-tool-{idx}")))
                .w(px(26.0))
                .h(px(24.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(if is_armed { pal.fg_bright } else { pal.bg }))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer();
            let tool_btn = if is_armed {
                motion::interactive_primary_btn(tool_btn_el, pal.fg_bright)
            } else {
                motion::interactive_pill(tool_btn_el, pal.bg, pal)
            };
            bar = bar.child(
                tool_btn
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.pending_drawing = None;
                            this.pending_brush = None;
                            this.pending_multi_points = None;
                            this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                            this.dispatch_command("chart:setTool", json!({ "type": tid_c }), cx);
                        }),
                    )
                    .child(icon(
                        tool_ik,
                        13.5,
                        to_gpui_rgba(if is_armed { pal.bg } else { pal.fg_soft }),
                    )),
            );
        }

        let bar = bar.child(
            motion::interactive_pill(
                div()
                    .id("favbar-hide")
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer(),
                Rgba8::rgba(0, 0, 0, 0),
                pal,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.dispatch_command("chart:setFavoritesBar", json!({ "on": false }), cx);
                }),
            )
            .child(icon(IconKind::Close, 10.0, to_gpui_rgba(pal.fg_muted))),
        );

        motion::animate_enter_y_elevated(
            "float-fav-draw-in",
            5.0,
            motion::DUR_NORMAL,
            motion::surface_shadow_lg(is_dark),
            bar,
        )
    }

    /// Floating Bar Replay Playback Bar (`Cut | Play/Pause | Step +1 | Speed | Exit`).
    pub fn render_replay_floating_bar(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rp = &self.engine.workspace.replay;
        let playing = rp.playing;
        let is_dark = pal.scheme == ColorScheme::Dark;
        let next_speed = match rp.speed_x {
            1 => 2_u32,
            2 => 5,
            5 => 10,
            _ => 1,
        };

        let pick_active = self.replay_pick_bar_mode;
        let pick_btn_el = div()
            .id("rpl-pick-bar")
            .px(px(7.0))
            .py(px(4.0))
            .rounded(px(5.0))
            .bg(to_gpui_rgba(if pick_active {
                pal.accent_bright
            } else {
                pal.bg
            }))
            .text_size(px(10.5))
            .font_weight(if pick_active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(to_gpui_rgba(if pick_active {
                Rgba8::rgb(255, 255, 255)
            } else {
                pal.fg
            }))
            .cursor_pointer();
        let pick_btn = if pick_active {
            motion::interactive_primary_btn(pick_btn_el, pal.accent_bright)
        } else {
            motion::interactive_pill(pick_btn_el, pal.bg, pal)
        };

        let bar = isolate_overlay_surface(
            div()
                .id("float-replay-bar")
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgba(pal.quant_text))
                .child(icon(IconKind::Replay, 13.0, to_gpui_rgba(pal.quant_text)))
                .child("Bar Replay"),
        )
        .child(
            pick_btn
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.replay_pick_bar_mode = !this.replay_pick_bar_mode;
                        this.status_banner = if this.replay_pick_bar_mode {
                            "Bar Replay: click any candle on the chart to cut replay there"
                                .to_owned()
                        } else {
                            "Exited Bar Replay bar picker".to_owned()
                        };
                        cx.notify();
                    }),
                )
                .child(if pick_active { "Pick Bar…" } else { "Pick Bar" }),
        )
        .child(
            motion::interactive_pill(
                div()
                    .id("rpl-cut")
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg))
                    .cursor_pointer(),
                pal.bg,
                pal,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.dispatch_command(
                        "replay:control",
                        json!({ "action": "cut", "cutBars": 60 }),
                        cx,
                    );
                }),
            )
            .child("Cut -60"),
        )
        .child(
            motion::interactive_primary_btn(
                div()
                    .id("rpl-play-pause")
                    .w(px(28.0))
                    .h(px(24.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.fg_bright))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer(),
                pal.fg_bright,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let act = if playing { "pause" } else { "play" };
                    this.dispatch_command("replay:control", json!({ "action": act }), cx);
                }),
            )
            .child(icon(
                if playing {
                    IconKind::Pause
                } else {
                    IconKind::Play
                },
                12.0,
                to_gpui_rgba(pal.bg),
            )),
        )
        .child(
            motion::interactive_pill(
                div()
                    .id("rpl-step")
                    .w(px(28.0))
                    .h(px(24.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer(),
                pal.bg,
                pal,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.dispatch_command(
                        "replay:control",
                        json!({ "action": "step", "bars": 1 }),
                        cx,
                    );
                }),
            )
            .child(icon(IconKind::StepForward, 12.0, to_gpui_rgba(pal.fg_bright))),
        )
        .child(
            motion::interactive_pill(
                div()
                    .id("rpl-speed")
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .cursor_pointer(),
                pal.bg,
                pal,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.dispatch_command(
                        "replay:control",
                        json!({ "action": "speed", "speed": next_speed }),
                        cx,
                    );
                }),
            )
            .child(format!("{}x", rp.speed_x)),
        )
        .child(
            div()
                .font_family(crate::MONO_FONT)
                .text_size(px(10.5))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(format!("-{} bars", rp.cut_bars_from_end)),
        )
        .child(
            motion::interactive_primary_btn(
                div()
                    .id("rpl-exit")
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.down))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                    .cursor_pointer(),
                pal.down,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.dispatch_command("replay:control", json!({ "action": "exit" }), cx);
                }),
            )
            .child("Exit"),
        );

        motion::animate_enter_y_elevated(
            "float-replay-in",
            6.0,
            motion::DUR_NORMAL,
            motion::surface_shadow_lg(is_dark),
            bar,
        )
    }

    /// Floating Capture-for-Quant Banner Pill shown when `DrawingMode::Capture` is active.
    pub fn render_capture_exit_pill(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sym = self
            .engine
            .active_symbol()
            .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
        let tf = self.engine.active_timeframe().label();
        let is_dark = pal.scheme == ColorScheme::Dark;

        let pill = isolate_overlay_surface(
            div()
                .id("float-capture-pill")
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(99.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.quant_text)),
        )
            .child(icon(IconKind::CaptureFrame, 14.0, to_gpui_rgba(pal.quant_text)))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Capture for Quant · Drag chart region"),
            )
            .child(
                motion::interactive_primary_btn(
                    div()
                        .id("cap-attach-btn")
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(pal.fg_bright))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.bg))
                        .cursor_pointer(),
                    pal.fg_bright,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.quant_attachment =
                            Some(format!("Captured Chart Region ({sym} · {tf})"));
                        this.capture_rect = None;
                        this.capture_dragging = false;
                        this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                        this.dispatch_command("quant:toggle", json!({ "open": true }), cx);
                    }),
                )
                .child("Attach to Quant"),
            )
            .child(
                motion::interactive_pill(
                    div()
                        .id("cap-exit-btn")
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .cursor_pointer(),
                    pal.bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.capture_rect = None;
                        this.capture_dragging = false;
                        this.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
                    }),
                )
                .child("Exit"),
            );

        motion::animate_enter_y_elevated(
            "float-capture-in",
            5.0,
            motion::DUR_NORMAL,
            motion::surface_shadow_lg(is_dark),
            pill,
        )
    }

    /// MCP One-Click Detect & Install section inside Provider Settings (`Claude Code`, `Codex`, `Cursor`).
    fn render_mcp_one_click_section(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let clients = self.mcp_clients_cache.clone();

        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(10.0))
            .border_t_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("MCP One-Click Server Install"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(
                                        "Register `galer-cli mcp` inside external AI coding agents.",
                                    ),
                            ),
                    )
                    .child(
                        motion::interactive_outlined(
                            div()
                                .id("mcp-detect-refresh")
                                .px(px(8.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .cursor_pointer(),
                            pal.surface_elev,
                            pal.border,
                            pal,
                        )
                        .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.refresh_mcp_clients_async(true, cx);
                                }),
                            )
                            .child("Detect"),
                    ),
            );

        if clients.is_empty() {
            list = list.child(
                div()
                    .p(px(9.0))
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(t3_card_bg(pal)))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Scanning local MCP clients (Claude Code, Codex, Cursor)…"),
            );
        }

        for (idx, st) in clients.into_iter().enumerate() {
            let client = st.client;
            let lbl = st.label.clone();
            let preview_open = self.mcp_preview_client == Some(client);
            let badge_col = if st.galer_installed {
                t3_emerald(pal)
            } else if st.client_detected {
                t3_blue()
            } else {
                pal.fg_muted
            };
            let badge_txt = if st.galer_installed {
                "Installed"
            } else if st.client_detected {
                "Detected"
            } else {
                "Not found"
            };
            list = list.child(
                div()
                    .p(px(9.0))
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(t3_card_bg(pal)))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                                    .child(st.label),
                                            )
                                            .child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(to_gpui_rgba(with_alpha(badge_col, 32)))
                                                    .text_size(px(9.5))
                                                    .text_color(to_gpui_rgba(badge_col))
                                                    .child(badge_txt),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .font_family(crate::MONO_FONT)
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .child(clip_str(&st.config_path, 54)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        motion::interactive_outlined(
                                            div()
                                                .id(SharedString::from(format!("mcp-prev-{idx}")))
                                                .px(px(7.0))
                                                .py(px(4.0))
                                                .rounded(px(5.0))
                                                .bg(to_gpui_rgba(pal.surface_elev))
                                                .border_1()
                                                .border_color(to_gpui_rgba(pal.border))
                                                .text_size(px(10.5))
                                                .text_color(to_gpui_rgba(pal.fg_soft))
                                                .cursor_pointer(),
                                            pal.surface_elev,
                                            pal.border,
                                            pal,
                                        )
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.preview_mcp_client_async(client, cx);
                                            }),
                                        )
                                        .child(if preview_open { "Hide" } else { "Preview" }),
                                    )
                                    .child({
                                        let inst_el = div()
                                            .id(SharedString::from(format!("mcp-inst-{idx}")))
                                            .px(px(9.0))
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .bg(to_gpui_rgba(if st.galer_installed {
                                                pal.surface_elev
                                            } else {
                                                pal.fg_bright
                                            }))
                                            .border_1()
                                            .border_color(to_gpui_rgba(pal.border))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(to_gpui_rgba(if st.galer_installed {
                                                pal.fg_soft
                                            } else {
                                                pal.bg
                                            }))
                                            .cursor_pointer();
                                        let inst_btn = if st.galer_installed {
                                            motion::interactive_outlined(
                                                inst_el,
                                                pal.surface_elev,
                                                pal.border,
                                                pal,
                                            )
                                        } else {
                                            motion::interactive_primary_btn(inst_el, pal.fg_bright)
                                        };
                                        inst_btn
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.install_mcp_client_async(
                                                        client,
                                                        lbl.clone(),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child(if st.galer_installed {
                                                "Reinstall"
                                            } else {
                                                "Install"
                                            })
                                    }),
                            ),
                    )
                    .when(preview_open, |el| {
                        let snippet = self
                            .mcp_preview_data
                            .as_ref()
                            .map_or_else(|| "Loading MCP config preview…".to_owned(), |p| p.snippet.clone());
                        el.child(motion::animate_enter_y(
                            ("mcp-prev-body", idx as u64),
                            4.0,
                            motion::DUR_FAST,
                            div()
                                .p(px(8.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border_faint))
                                .font_family(crate::MONO_FONT)
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .child(snippet),
                        ))
                    }),
            );
        }

        list.into_any_element()
    }

    /// Indicator Parameter & Style Editor popover (`Period`, `Fast/Slow/Signal`, `Std Dev`, `PriceSource`, color swatches).
    fn render_indicator_params_popover(
        &self,
        slug: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let params = self.indicator_params_for(slug);
        let slug_owned = slug.to_owned();
        let slug_reset = slug.to_owned();
        let swatches: [u32; 6] = [
            0x0038_BDF8,
            0x0022_AB94,
            0x00FF_C060,
            0x00F4_72B6,
            0x00A7_8BFA,
            0x00F2_3645,
        ];

        let mut src_row = div().flex().items_center().gap(px(4.0));
        for (idx, src) in PriceSource::ALL.into_iter().enumerate() {
            let active = params.source == src;
            let s_key = slug_owned.clone();
            let src_el = div()
                .id(SharedString::from(format!("indp-src-{idx}")))
                .flex_1()
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(if active { pal.fg_bright } else { pal.bg }))
                .border_1()
                .border_color(to_gpui_rgba(pal.border))
                .flex()
                .justify_center()
                .text_size(px(10.5))
                .text_color(to_gpui_rgba(if active { pal.bg } else { pal.fg_soft }))
                .cursor_pointer();
            let src_btn = if active {
                motion::interactive_primary_btn(src_el, pal.fg_bright)
            } else {
                motion::interactive_outlined(src_el, pal.bg, pal.border, pal)
            };
            src_row = src_row.child(
                src_btn
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let mut next = this.indicator_params_for(&s_key);
                            next.source = src;
                            this.indicator_params_map.insert(s_key.clone(), next);
                            this.indicator_cache.borrow_mut().clear();
                            cx.notify();
                        }),
                    )
                    .child(src.label()),
            );
        }

        let mut col_row = div().flex().items_center().gap(px(6.0));
        for (idx, hex) in swatches.into_iter().enumerate() {
            let active = params.color_hex == Some(hex);
            let s_key = slug_owned.clone();
            let swatch = Rgba8::from_hex(hex);
            let h_swatch = motion::accent_hover(swatch);
            let a_swatch = motion::accent_active(swatch);
            col_row = col_row.child(
                div()
                    .id(SharedString::from(format!("indp-col-{idx}")))
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(swatch))
                    .border_1()
                    .border_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.border
                    }))
                    .hover(move |s| {
                        s.bg(to_gpui_rgba(h_swatch))
                            .border_color(to_gpui_rgba(pal.fg_bright))
                    })
                    .active(move |s| {
                        s.bg(to_gpui_rgba(a_swatch))
                            .border_color(to_gpui_rgba(pal.fg_bright))
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let mut next = this.indicator_params_for(&s_key);
                            next.color_hex = Some(hex);
                            this.indicator_params_map.insert(s_key.clone(), next);
                            this.indicator_cache.borrow_mut().clear();
                            cx.notify();
                        }),
                    ),
            );
        }

        isolate_overlay_surface(
            div()
                .id("pop-indicator-params")
                .absolute()
                .top(px(124.0))
                .left(px(self.chart_toolbar_popover_x(92.0, false)))
                .w(px(286.0))
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(8.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(format!("Indicator · {}", slug.to_uppercase())),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("indp-close")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Period"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-ind-period",
                                InputTarget::IndicatorPeriod,
                                "14",
                                pal,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Std Dev / Mult"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-ind-stddev",
                                InputTarget::IndicatorStdDev,
                                "2.0",
                                pal,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Fast"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-ind-fast",
                                InputTarget::IndicatorFastPeriod,
                                "12",
                                pal,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Slow"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-ind-slow",
                                InputTarget::IndicatorSlowPeriod,
                                "26",
                                pal,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Signal"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-ind-sig",
                                InputTarget::IndicatorSignalPeriod,
                                "9",
                                pal,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Price Source"),
            )
            .child(src_row)
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Plot Color"),
            )
            .child(col_row)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(4.0))
                    .child(
                        motion::interactive_outlined(
                            div()
                                .id("indp-reset")
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .cursor_pointer(),
                            pal.bg,
                            pal.border,
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let def = IndicatorParams::for_slug(&slug_reset);
                                this.indicator_params_map.remove(&slug_reset);
                                this.indicator_cache.borrow_mut().clear();
                                this.inputs.set(
                                    InputTarget::IndicatorPeriod,
                                    def.period.to_string(),
                                );
                                this.inputs.set(
                                    InputTarget::IndicatorFastPeriod,
                                    def.fast_period.to_string(),
                                );
                                this.inputs.set(
                                    InputTarget::IndicatorSlowPeriod,
                                    def.slow_period.to_string(),
                                );
                                this.inputs.set(
                                    InputTarget::IndicatorSignalPeriod,
                                    def.signal_period.to_string(),
                                );
                                this.inputs.set(
                                    InputTarget::IndicatorStdDev,
                                    format!("{:.2}", def.std_dev),
                                );
                                this.status_banner =
                                    format!("Reset {slug_reset} parameters to defaults");
                                cx.notify();
                            }),
                        )
                        .child("Defaults"),
                    )
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("indp-apply")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.apply_indicator_params_from_inputs(cx);
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child("Apply"),
                    ),
            )
    }

    /// Standalone Provider Sign-In Method dropdown popover.
    fn render_provider_signin_menu(
        &self,
        provider_id: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let prov = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == provider_id);
        let current = prov
            .map(|p| p.sign_in_method.clone())
            .unwrap_or_else(|| "Default".to_owned());
        let methods = prov
            .map(|p| p.available_sign_in_methods.clone())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| vec![current.clone()]);

        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-provider-signin")
                .absolute()
                .top(px(120.0))
                .right(px(160.0))
                .w(px(220.0))
                .p(px(6.0))
                .rounded(px(8.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(2.0)),
        );

        for (idx, method) in methods.into_iter().enumerate() {
            let sel = method == current;
            let pid_owned = provider_id.to_owned();
            let m_val = method.clone();
            let row_bg = if sel { pal.selected_bg } else { pal.surface_elev };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("pop-signin-item-{idx}")))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(row_bg))
                        .text_size(px(11.5))
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_soft }))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(p) = this
                            .orchestrator
                            .providers
                            .iter_mut()
                            .find(|p| p.id == pid_owned)
                        {
                            p.sign_in_method = m_val.clone();
                        }
                        this.persist_orchestrator();
                        close_all_popovers(this);
                        cx.notify();
                    }),
                )
                .child(method),
            );
        }
        panel
    }

    /// T3-style GitHub Releases Auto-Update Popover anchored cleanly under the topbar update pill.
    fn render_update_popover(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let current_ver = env!("CARGO_PKG_VERSION");
        let mut card = isolate_overlay_surface(
            div()
                .id("pop-auto-update")
                .absolute()
                .top(px(42.0))
                .right(px(96.0))
                .w(px(336.0))
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(10.0)),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child("GALER Update"),
                            )
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(format!("v{current_ver}")),
                            ),
                    )
                    .child(
                        motion::interactive_pill(
                            div()
                                .id("upd-pop-close")
                                .p(px(4.0))
                                .rounded(px(5.0))
                                .cursor_pointer(),
                            Rgba8::rgba(0, 0, 0, 0),
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                close_all_popovers(this);
                                cx.notify();
                            }),
                        )
                        .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                    ),
            );

        match &self.update_status {
            UpdateStatus::Available(rel) => {
                let rel_dl = rel.clone();
                let rel_url = rel.release_url.clone();
                let dismiss_ver = rel.latest_version.clone();
                let notes_preview = if rel.release_notes.trim().is_empty() {
                    "New GALER desktop build available on GitHub Releases.".to_owned()
                } else {
                    clip_str(rel.release_notes.trim(), 240)
                };
                card = card
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border_faint))
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(t3_emerald(pal)))
                                    .child(format!(
                                        "v{} → v{}",
                                        rel.current_version, rel.latest_version
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(if rel.installer_sha256.is_some() {
                                        "SHA-256 verified"
                                    } else {
                                        "GitHub Release"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(notes_preview),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                motion::interactive_primary_btn(
                                    div()
                                        .id("upd-download-btn")
                                        .flex_1()
                                        .py(px(7.0))
                                        .rounded(px(7.0))
                                        .bg(to_gpui_rgba(pal.fg_bright))
                                        .flex()
                                        .justify_center()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgba(pal.bg))
                                        .cursor_pointer(),
                                    pal.fg_bright,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.download_available_update_async(
                                            rel_dl.clone(),
                                            cx,
                                        );
                                    }),
                                )
                                .child("Download & Install"),
                            )
                            .child(
                                motion::interactive_outlined(
                                    div()
                                        .id("upd-dismiss-btn")
                                        .px(px(10.0))
                                        .py(px(7.0))
                                        .rounded(px(7.0))
                                        .bg(to_gpui_rgba(pal.bg))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border))
                                        .text_size(px(11.0))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .cursor_pointer(),
                                    pal.bg,
                                    pal.border,
                                    pal,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.update_dismissed_version =
                                            Some(dismiss_ver.clone());
                                        close_all_popovers(this);
                                        cx.notify();
                                    }),
                                )
                                .child("Dismiss"),
                            ),
                    )
                    .when(!rel_url.is_empty(), |el| {
                        let url_copy = rel_url.clone();
                        el.child(
                            motion::interactive_pill(
                                div()
                                    .id("upd-view-github")
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(t3_blue()))
                                    .cursor_pointer(),
                                Rgba8::rgba(0, 0, 0, 0),
                                pal,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_external_url_async(url_copy.clone(), cx);
                                }),
                            )
                            .child("View on GitHub ↗"),
                        )
                    });
            }
            UpdateStatus::Downloading {
                latest_version,
                downloaded_bytes,
                total_bytes,
            } => {
                let frac = match total_bytes {
                    Some(tot) if *tot > 0 => ((*downloaded_bytes as f32) / (*tot as f32))
                        .clamp(0.02, 1.0),
                    _ => 0.35,
                };
                let stats_lbl = match total_bytes {
                    Some(tot) if *tot > 0 => format!(
                        "{:.1} MB / {:.1} MB ({:.0}%)",
                        (*downloaded_bytes as f64) / 1_048_576.0,
                        (*tot as f64) / 1_048_576.0,
                        frac * 100.0
                    ),
                    _ => format!("{:.1} MB downloaded…", (*downloaded_bytes as f64) / 1_048_576.0),
                };
                card = card
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(format!("Downloading GALER v{latest_version}…")),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(6.0))
                            .rounded(px(99.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .overflow_hidden()
                            .child(motion::spring_progress_fill(
                                ("upd-dl-bar", motion::fnv_hash_str(latest_version)),
                                frac,
                                6.0,
                                t3_blue(),
                            )),
                    )
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(stats_lbl),
                    );
            }
            UpdateStatus::ReadyToInstall {
                latest_version,
                sha256_verified,
                ..
            } => {
                let ready_accent = t3_emerald(pal);
                card = card
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(ready_accent))
                            .child(format!(
                                "GALER v{latest_version} downloaded{}",
                                if *sha256_verified {
                                    " & SHA-256 verified."
                                } else {
                                    "."
                                }
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(
                                "GALER will save your workspace, run the installer, and restart automatically.",
                            ),
                    )
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("upd-restart-install")
                                .w_full()
                                .py(px(7.0))
                                .rounded(px(7.0))
                                .bg(to_gpui_rgba(ready_accent))
                                .flex()
                                .justify_center()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            ready_accent,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.install_ready_update(window, cx);
                            }),
                        )
                        .child("Restart & Install"),
                    );
            }
            UpdateStatus::Checking => {
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(motion::pulsing_dot("upd-checking-dot", 6.0, t3_blue()))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .child("Checking GitHub Releases for updates…"),
                        ),
                );
            }
            UpdateStatus::UpToDate {
                current_version, ..
            } => {
                card = card
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_gpui_rgba(t3_emerald(pal)))
                            .child(format!("GALER v{current_version} is up to date.")),
                    )
                    .child(
                        motion::interactive_outlined(
                            div()
                                .id("upd-check-again")
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.bg))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border))
                                .flex()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .cursor_pointer(),
                            pal.bg,
                            pal.border,
                            pal,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.check_for_updates_async(true, cx);
                            }),
                        )
                        .child("Check again"),
                    );
            }
            UpdateStatus::Idle | UpdateStatus::Error(_) => {
                let msg = match &self.update_status {
                    UpdateStatus::Error(err) => err.clone(),
                    _ => "Click below to check GitHub Releases for newer GALER desktop builds."
                        .to_owned(),
                };
                card = card
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(msg),
                    )
                    .child(
                        motion::interactive_primary_btn(
                            div()
                                .id("upd-retry-check")
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(to_gpui_rgba(pal.fg_bright))
                                .flex()
                                .justify_center()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.bg))
                                .cursor_pointer(),
                            pal.fg_bright,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.check_for_updates_async(true, cx);
                            }),
                        )
                        .child("Check for updates"),
                    );
            }
        }

        card
    }

    /// TradingView `Alt+G` Go-To Date / Timestamp jump modal.
    fn render_go_to_date_modal(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active_key = self
            .engine
            .workspace
            .active_cell()
            .map(|c| (c.symbol.as_str().to_owned(), c.timeframe.seconds));
        let latest_ms = active_key
            .as_ref()
            .and_then(|k| self.engine.series_cache.get(k))
            .and_then(|s| s.last().map(|b| b.time_ms))
            .or_else(|| self.engine.quotes.values().next().map(|q| q.timestamp_ms))
            .unwrap_or(1_766_000_000_000);
        let presets: [(&str, i64); 4] = [
            ("Latest", latest_ms),
            ("-1 Day", latest_ms.saturating_sub(86_400_000)),
            ("-7 Days", latest_ms.saturating_sub(7 * 86_400_000)),
            ("-30 Days", latest_ms.saturating_sub(30 * 86_400_000)),
        ];
        let mut quick_row = div().flex().items_center().gap(px(5.0));
        for (idx, (lbl, target_ms)) in presets.into_iter().enumerate() {
            quick_row = quick_row.child(
                motion::interactive_outlined(
                    div()
                        .id(SharedString::from(format!("goto-pre-{idx}")))
                        .flex_1()
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border))
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(pal.fg_soft))
                        .cursor_pointer(),
                    pal.bg,
                    pal.border,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.dispatch_command(
                            "chart:goTo",
                            json!({ "timestampMs": target_ms }),
                            cx,
                        );
                    }),
                )
                .child(lbl),
            );
        }

        isolate_overlay_surface(
            div()
                .id("modal-go-to-date")
                .w(px(380.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(10.0)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child("Go to Date / Timestamp (Alt+G)"),
                )
                .child(
                    motion::interactive_pill(
                        div()
                            .id("goto-close")
                            .p(px(4.0))
                            .rounded(px(5.0))
                            .cursor_pointer(),
                        Rgba8::rgba(0, 0, 0, 0),
                        pal,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            close_all_popovers(this);
                            cx.notify();
                        }),
                    )
                    .child(icon(IconKind::Close, 13.0, to_gpui_rgba(pal.fg_muted))),
                ),
        )
        .child(render_text_input(
            self,
            "in-goto-date",
            InputTarget::GoToDate,
            "YYYY-MM-DD, YYYY-MM-DD HH:MM, or epoch ms…",
            pal,
            false,
            cx,
        ))
        .child(quick_row)
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(6.0))
                .child(
                    motion::interactive_outlined(
                        div()
                            .id("goto-cancel")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border))
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .cursor_pointer(),
                        pal.bg,
                        pal.border,
                        pal,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            close_all_popovers(this);
                            cx.notify();
                        }),
                    )
                    .child("Cancel"),
                )
                .child(
                    motion::interactive_primary_btn(
                        div()
                            .id("goto-submit")
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(pal.fg_bright))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.bg))
                            .cursor_pointer(),
                        pal.fg_bright,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            submit_input(this, InputTarget::GoToDate, cx);
                        }),
                    )
                    .child("Go to"),
                ),
        )
    }

    /// TradingView bottom-bar Timezone Selector popover (`UTC`, `NY`, `LDN`, `FRA`, `SGP`, `TYO`).
    fn render_timezone_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut panel = isolate_overlay_surface(
            div()
                .id("pop-timezone-menu")
                .absolute()
                .bottom(px(42.0))
                .right(px(56.0))
                .w(px(236.0))
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong))
                .flex()
                .flex_col()
                .gap(px(3.0)),
        )
        .child(
            div()
                .px(px(6.0))
                .pb(px(3.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child("Chart Display Timezone"),
        );

        let active_tz_offset = self
            .engine
            .workspace
            .chart_settings
            .appearance
            .timezone_offset_mins;
        for (idx, (_id, short_lbl, full_lbl, offset_mins)) in TIMEZONE_PRESETS.into_iter().enumerate()
        {
            let sel = active_tz_offset == offset_mins;
            let short_owned = short_lbl.to_owned();
            let row_bg = if sel {
                pal.selected_bg
            } else {
                pal.surface_elev
            };
            panel = panel.child(
                motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("tz-opt-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer(),
                    row_bg,
                    pal,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.set_timezone_offset(offset_mins, &short_owned, cx);
                    }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg }))
                        .child(full_lbl),
                )
                .when(sel, |el| {
                    el.child(icon(IconKind::Check, 11.0, to_gpui_rgba(pal.accent_bright)))
                }),
            );
        }

        panel
    }

    /// TradingView price-axis hover `+` quick-action menu (`Add Alert`, `Buy Limit`, `Sell Limit`).
    fn render_price_axis_action_menu(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (cell_idx, price, y_frac) = self.price_axis_action?;
        let px_str = format_price(price);
        let hover_bg = pal.selected_bg;
        let press_bg = motion::active_tint(pal.selected_bg, pal);
        let top_px = (92.0 + y_frac * 460.0).clamp(92.0, 560.0);
        let right_px = if self.engine.workspace.right_dock_open {
            422.0
        } else {
            132.0
        };
        let qty = self.order_qty.max(0.01);

        Some(
            isolate_overlay_surface(
                div()
                    .id("pop-price-axis-plus")
                    .absolute()
                    .top(px(top_px))
                    .right(px(right_px))
                    .w(px(216.0))
                    .p(px(6.0))
                    .rounded(px(9.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_strong))
                    .flex()
                    .flex_col()
                    .gap(px(2.0)),
            )
            .child(
                div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(format!("Price Level · ${px_str}")),
            )
            .child(
                motion::tactile_active(
                    div()
                        .id("pa-add-alert")
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.flare_warm))
                        .cursor_pointer(),
                    press_bg,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.set_active_cell(cell_idx, cx);
                        this.dispatch_command(
                            "alerts:create",
                            json!({
                                "condition": "crossing",
                                "price": price,
                                "message": format!("Price crossed ${}", format_price(price))
                            }),
                            cx,
                        );
                    }),
                )
                .child(format!("Add Alert @ ${px_str}")),
            )
            .child(
                motion::tactile_active(
                    div()
                        .id("pa-buy-limit")
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.up))
                        .cursor_pointer(),
                    press_bg,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.set_active_cell(cell_idx, cx);
                        this.dispatch_command(
                            "router:executePaper",
                            json!({
                                "side": "buy",
                                "quantity": qty,
                                "orderType": "limit",
                                "limitPrice": price,
                                "timeInForce": "GTC"
                            }),
                            cx,
                        );
                        this.dispatch_command(
                            "bottom:set",
                            json!({ "tab": "orders", "open": true }),
                            cx,
                        );
                    }),
                )
                .child(format!("Buy Limit ({qty:.2}) @ ${px_str}")),
            )
            .child(
                motion::tactile_active(
                    div()
                        .id("pa-sell-limit")
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.down))
                        .cursor_pointer(),
                    press_bg,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close_all_popovers(this);
                        this.set_active_cell(cell_idx, cx);
                        this.dispatch_command(
                            "router:executePaper",
                            json!({
                                "side": "sell",
                                "quantity": qty,
                                "orderType": "limit",
                                "limitPrice": price,
                                "timeInForce": "GTC"
                            }),
                            cx,
                        );
                        this.dispatch_command(
                            "bottom:set",
                            json!({ "tab": "orders", "open": true }),
                            cx,
                        );
                    }),
                )
                .child(format!("Sell Limit ({qty:.2}) @ ${px_str}")),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{chart_popover_left_x, drawing_flyout_top_y, toolbar_popover_left_x};
    use galer_workspace::GridLayout;

    #[test]
    fn popover_x_accounts_for_left_quant_column_width() {
        assert!((chart_popover_left_x(false, false, 160.0) - 160.0).abs() < 1e-4);
        assert!((chart_popover_left_x(true, false, 160.0) - 472.0).abs() < 1e-4);
        assert!((chart_popover_left_x(true, true, 160.0) - 160.0).abs() < 1e-4);

        assert!((chart_popover_left_x(false, false, 54.0) - 54.0).abs() < 1e-4);
        assert!((chart_popover_left_x(true, false, 54.0) - 366.0).abs() < 1e-4);
    }

    #[test]
    fn toolbar_popover_x_shifts_for_quant_and_pinned_tf_count() {
        assert!((toolbar_popover_left_x(true, false, 6, 340.0) - 652.0).abs() < 1e-4);
        assert!((toolbar_popover_left_x(false, false, 8, 340.0) - 404.0).abs() < 1e-4);
        assert!((toolbar_popover_left_x(false, false, 0, 100.0) - 12.0).abs() < 1e-4);
    }

    #[test]
    fn layout_menu_presets_match_grid_layout_all_one_to_one() {
        assert_eq!(GridLayout::ALL.len(), 13);
        for grid in GridLayout::ALL {
            assert_eq!(GridLayout::parse(grid.id()).ok(), Some(grid));
        }
    }

    #[test]
    fn drawing_flyout_anchors_beside_parent_row_and_rail() {
        let groups = [
            ("Lines", 118.0_f32),
            ("Fibonacci", 150.0_f32),
            ("Patterns", 182.0_f32),
            ("Measurements", 214.0_f32),
            ("Shapes", 246.0_f32),
            ("Text", 278.0_f32),
            ("Icons", 310.0_f32),
        ];
        for (grp, expected_y) in groups {
            assert!(
                (drawing_flyout_top_y(grp, None) - expected_y).abs() < 1e-4,
                "default Y mismatch for {grp}"
            );
        }
        // Captured pointer Y overrides default and clamps within safe window bounds.
        assert!((drawing_flyout_top_y("Shapes", Some(248.0)) - 248.0).abs() < 1e-4);
        assert!((drawing_flyout_top_y("Lines", Some(20.0)) - 78.0).abs() < 1e-4);
        assert!((drawing_flyout_top_y("Icons", Some(600.0)) - 340.0).abs() < 1e-4);
        // X sits right beside the 48px drawing rail (54px closed/right, 366px with left Quant open).
        assert!((chart_popover_left_x(true, false, 54.0) - 366.0).abs() < 1e-4);
        assert!((chart_popover_left_x(false, false, 54.0) - 54.0).abs() < 1e-4);
        assert!((chart_popover_left_x(true, true, 54.0) - 54.0).abs() < 1e-4);
    }
}
