use galer_types::{
    ColorScheme, CompareScaleMode, CrosshairMode, DrawingMode, GalerError, GalerResult,
    InstrumentId, PriceStyle, SnapMode, Timeframe, ViewMode,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Supported multi-chart grid layouts (1..=16 cells), including asymmetric Vela presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GridLayout {
    #[default]
    Single,
    SplitHorizontal,
    SplitVertical,
    ThreeByOne,
    TwoPlusOne,
    OnePlusTwo,
    Grid2x2,
    ThreePlusOne,
    Grid2x3,
    ThreeByTwo,
    FourByTwo,
    Grid3x3,
    Grid4x4,
}

impl GridLayout {
    pub const ALL: [Self; 13] = [
        Self::Single,
        Self::SplitHorizontal,
        Self::SplitVertical,
        Self::ThreeByOne,
        Self::TwoPlusOne,
        Self::OnePlusTwo,
        Self::Grid2x2,
        Self::ThreePlusOne,
        Self::Grid2x3,
        Self::ThreeByTwo,
        Self::FourByTwo,
        Self::Grid3x3,
        Self::Grid4x4,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Single => "1x1",
            Self::SplitHorizontal => "1x2",
            Self::SplitVertical => "2x1",
            Self::ThreeByOne => "3x1",
            Self::TwoPlusOne => "2+1",
            Self::OnePlusTwo => "1+2",
            Self::Grid2x2 => "2x2",
            Self::ThreePlusOne => "3+1",
            Self::Grid2x3 => "2x3",
            Self::ThreeByTwo => "3x2",
            Self::FourByTwo => "4x2",
            Self::Grid3x3 => "3x3",
            Self::Grid4x4 => "4x4",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Single => "Single (1x1)",
            Self::SplitHorizontal => "Split Horizontal (1x2)",
            Self::SplitVertical => "Split Vertical (2x1)",
            Self::ThreeByOne => "Three Columns (3x1)",
            Self::TwoPlusOne => "Two + One (2+1)",
            Self::OnePlusTwo => "One + Two (1+2)",
            Self::Grid2x2 => "Quad Grid (2x2)",
            Self::ThreePlusOne => "Three + One (3+1)",
            Self::Grid2x3 => "Six Grid (2x3)",
            Self::ThreeByTwo => "Six Tall (3x2)",
            Self::FourByTwo => "Eight Grid (4x2)",
            Self::Grid3x3 => "Nine Grid (3x3)",
            Self::Grid4x4 => "Sixteen Grid (4x4)",
        }
    }

    /// Returns `(rows, cols)` bounding dimensions for this grid preset.
    pub const fn dimensions(self) -> (usize, usize) {
        match self {
            Self::Single => (1, 1),
            Self::SplitHorizontal => (1, 2),
            Self::SplitVertical => (2, 1),
            Self::ThreeByOne => (1, 3),
            Self::TwoPlusOne => (2, 2),
            Self::OnePlusTwo => (2, 2),
            Self::Grid2x2 => (2, 2),
            Self::ThreePlusOne => (2, 3),
            Self::Grid2x3 => (2, 3),
            Self::ThreeByTwo => (3, 2),
            Self::FourByTwo => (2, 4),
            Self::Grid3x3 => (3, 3),
            Self::Grid4x4 => (4, 4),
        }
    }

    /// Alias for [`Self::dimensions`] returning `(rows, cols)`.
    pub const fn rows_cols(self) -> (usize, usize) {
        self.dimensions()
    }

    /// Exact chart cell count rendered by this layout (handles asymmetric presets accurately).
    pub const fn cell_count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::SplitHorizontal | Self::SplitVertical => 2,
            Self::ThreeByOne | Self::TwoPlusOne | Self::OnePlusTwo => 3,
            Self::Grid2x2 | Self::ThreePlusOne => 4,
            Self::Grid2x3 | Self::ThreeByTwo => 6,
            Self::FourByTwo => 8,
            Self::Grid3x3 => 9,
            Self::Grid4x4 => 16,
        }
    }

    /// Returns `true` for asymmetric multi-chart presets (`2+1`, `1+2`, `3+1`).
    pub const fn is_asymmetric(self) -> bool {
        matches!(self, Self::TwoPlusOne | Self::OnePlusTwo | Self::ThreePlusOne)
    }

    pub fn parse(spec: &str) -> GalerResult<Self> {
        match spec.trim().to_lowercase().as_str() {
            "1x1" | "single" => Ok(Self::Single),
            "1x2" | "split-horizontal" | "2h" => Ok(Self::SplitHorizontal),
            "2x1" | "split-vertical" | "2v" => Ok(Self::SplitVertical),
            "3x1" | "three-by-one" | "3h" => Ok(Self::ThreeByOne),
            "2+1" | "two-plus-one" => Ok(Self::TwoPlusOne),
            "1+2" | "one-plus-two" => Ok(Self::OnePlusTwo),
            "2x2" | "grid-2x2" | "4" => Ok(Self::Grid2x2),
            "3+1" | "three-plus-one" => Ok(Self::ThreePlusOne),
            "2x3" | "grid-2x3" | "6" => Ok(Self::Grid2x3),
            "3x2" | "three-by-two" => Ok(Self::ThreeByTwo),
            "4x2" | "four-by-two" | "8" => Ok(Self::FourByTwo),
            "3x3" | "grid-3x3" | "9" => Ok(Self::Grid3x3),
            "4x4" | "grid-4x4" | "16" => Ok(Self::Grid4x4),
            other => Err(GalerError::InvalidInput(format!("unknown layout: {other}"))),
        }
    }

    /// Convenience `Option`-returning lookup matching [`Self::id`] / [`Self::parse`].
    pub fn from_str_id(spec: &str) -> Option<Self> {
        Self::parse(spec).ok()
    }
}

/// Comparison overlay attached to a chart cell (`Compare or add symbol`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompareSeries {
    pub symbol: InstrumentId,
    pub mode: CompareScaleMode,
    pub color_hex: u32,
}

/// Viewport state for one chart cell in a workspace grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartCell {
    pub cell_index: usize,
    pub symbol: InstrumentId,
    pub timeframe: Timeframe,
    pub price_style: PriceStyle,
    pub visible_bars: usize,
    pub right_offset: i32,
    #[serde(default = "default_one")]
    pub y_scale_zoom: f64,
    pub indicators: Vec<String>,
    #[serde(default)]
    pub hidden_indicators: Vec<String>,
    #[serde(default)]
    pub compares: Vec<CompareSeries>,
    pub goto_range_ms: Option<(i64, i64)>,
    pub mark_time_ms: Option<i64>,
    pub mark_label: Option<String>,
}

fn default_one() -> f64 {
    1.0
}

impl ChartCell {
    pub fn new(cell_index: usize, symbol: InstrumentId, timeframe: Timeframe) -> Self {
        Self {
            cell_index,
            symbol,
            timeframe,
            price_style: PriceStyle::Candles,
            visible_bars: 120,
            right_offset: 0,
            y_scale_zoom: 1.0,
            indicators: vec!["ema-20".to_owned(), "ema-50".to_owned()],
            hidden_indicators: Vec::new(),
            compares: Vec::new(),
            goto_range_ms: None,
            mark_time_ms: None,
            mark_label: None,
        }
    }
}

/// Persistent TradingView chart appearance, overlay, magnet, timezone, and sync settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartAppearanceSettings {
    pub show_session_breaks: bool,
    pub show_high_low_markers: bool,
    pub show_bid_ask_lines: bool,
    pub show_countdown: bool,
    pub show_vpvr: bool,
    pub magnet_mode: String,
    pub timezone_offset_mins: i32,
    pub sync_crosshair: bool,
    pub sync_symbol: bool,
    pub sync_timeframe: bool,
    pub auto_scale: bool,
}

impl Default for ChartAppearanceSettings {
    fn default() -> Self {
        Self {
            show_session_breaks: false,
            show_high_low_markers: false,
            show_bid_ask_lines: false,
            show_countdown: true,
            show_vpvr: false,
            magnet_mode: "off".to_owned(),
            timezone_offset_mins: 0,
            sync_crosshair: true,
            sync_symbol: false,
            sync_timeframe: false,
            auto_scale: true,
        }
    }
}

impl ChartAppearanceSettings {
    /// Converts `magnet_mode` (`"off"` | `"weak"` | `"strong"`) into [`SnapMode`].
    pub fn snap_mode(&self) -> SnapMode {
        match self.magnet_mode.trim().to_ascii_lowercase().as_str() {
            "weak" => SnapMode::Weak,
            "strong" => SnapMode::Strong,
            _ => SnapMode::Off,
        }
    }

    /// Updates `magnet_mode` from a [`SnapMode`].
    pub fn set_snap_mode(&mut self, mode: SnapMode) {
        self.magnet_mode = match mode {
            SnapMode::Off => "off".to_owned(),
            SnapMode::Weak => "weak".to_owned(),
            SnapMode::Strong => "strong".to_owned(),
        };
    }

    /// Human-readable TradingView timezone offset label (e.g. `"UTC"`, `"UTC-5"`, `"UTC+8"`, `"UTC+5:30"`).
    pub fn timezone_label(&self) -> String {
        let mins = self.timezone_offset_mins.clamp(-720, 840);
        if mins == 0 {
            return "UTC".to_owned();
        }
        let sign = if mins > 0 { '+' } else { '-' };
        let abs = mins.unsigned_abs();
        let hours = abs / 60;
        let rem_mins = abs % 60;
        if rem_mins == 0 {
            format!("UTC{sign}{hours}")
        } else {
            format!("UTC{sign}{hours}:{rem_mins:02}")
        }
    }
}

/// Vela 5-tab Chart Settings model (`Symbol`, `Status line`, `Scales and lines`, `Canvas`, `Advanced`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartSettings {
    pub show_watermark: bool,
    pub show_symbol_name: bool,
    pub show_ohlc: bool,
    pub show_bar_change: bool,
    pub show_indicator_titles: bool,
    pub show_grid_v: bool,
    pub show_grid_h: bool,
    pub show_last_price_line: bool,
    pub show_last_price_label: bool,
    pub show_countdown: bool,
    pub show_bid_ask: bool,
    pub invert_scale: bool,
    pub right_margin_bars: u32,
    pub bars_to_fetch: u32,
    #[serde(default)]
    pub appearance: ChartAppearanceSettings,
}

impl Default for ChartSettings {
    fn default() -> Self {
        Self {
            show_watermark: true,
            show_symbol_name: true,
            show_ohlc: true,
            show_bar_change: true,
            show_indicator_titles: true,
            show_grid_v: true,
            show_grid_h: true,
            show_last_price_line: true,
            show_last_price_label: true,
            show_countdown: true,
            show_bid_ask: false,
            invert_scale: false,
            right_margin_bars: 10,
            bars_to_fetch: 500,
            appearance: ChartAppearanceSettings::default(),
        }
    }
}

/// Vela Order Book header & context-sensitive display settings (`Book | DOM | Trades`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderBookConfig {
    /// `None` = Combined (Global NBBO across 4 venues), `Some("binance"|"coinbase"|"okx"|"kraken")`.
    pub venue_filter: Option<String>,
    pub tick_group: f64,
    pub size_in_quote: bool,
    pub cumulative_bars: bool,
    pub tape_paused: bool,
    pub highlight_mult: f64,
}

impl Default for OrderBookConfig {
    fn default() -> Self {
        Self {
            venue_filter: None,
            tick_group: 1.0,
            size_in_quote: false,
            cumulative_bars: true,
            tape_paused: false,
            highlight_mult: 3.0,
        }
    }
}

/// Vela Watchlist `View` popover settings (`Display`, `Group by`, `Sort by`, `Details`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchlistConfig {
    pub display_financials: bool,
    pub group_by_asset: bool,
    pub sort_by: String,
    pub show_details: bool,
}

impl Default for WatchlistConfig {
    fn default() -> Self {
        Self {
            display_financials: false,
            group_by_asset: true,
            sort_by: "manual".to_owned(),
            show_details: true,
        }
    }
}

/// Multi-chart layout sync switches matching Vela's Layout popover.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutSyncConfig {
    pub symbol: bool,
    pub interval: bool,
    pub crosshair: bool,
    pub time: bool,
    pub date_range: bool,
    pub style: bool,
}

impl Default for LayoutSyncConfig {
    fn default() -> Self {
        Self {
            symbol: false,
            interval: true,
            crosshair: true,
            time: true,
            date_range: false,
            style: false,
        }
    }
}

/// Interactive Bar Replay state (`Replay` button).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayState {
    pub active: bool,
    pub playing: bool,
    pub cut_bars_from_end: usize,
    pub speed_x: u32,
    #[serde(default)]
    pub cut_timestamp_ms: Option<i64>,
}

impl Default for ReplayState {
    fn default() -> Self {
        Self {
            active: false,
            playing: false,
            cut_bars_from_end: 40,
            speed_x: 1,
            cut_timestamp_ms: None,
        }
    }
}

/// Saved indicator template (`Indicator Templates` bookmark menu).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndicatorTemplate {
    pub id: String,
    pub name: String,
    pub indicators: Vec<String>,
}

/// Trade journal note entry (`Journal` panel) with optional execution receipt & realized P&L link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub id: String,
    pub timestamp_ms: i64,
    pub symbol: String,
    pub tag: String,
    pub note: String,
    #[serde(default)]
    pub trade_id: Option<String>,
    #[serde(default)]
    pub realized_pnl: Option<f64>,
}

/// Watchlist container synced between right dock and tray popover, including per-symbol color flags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Watchlist {
    pub id: String,
    pub name: String,
    pub symbols: Vec<InstrumentId>,
    /// Optional color flag tag keyed by canonical `InstrumentId` string (e.g. `"red"`, `"green"`, `"amber"`, `"blue"`).
    #[serde(default)]
    pub flags: BTreeMap<String, String>,
}

/// Persisted desktop preferences mirroring `settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsState {
    pub version: u32,
    pub tray_enabled: bool,
    pub tray_pinned: Vec<InstrumentId>,
    pub open_at_login: bool,
    pub keep_running: bool,
    pub update_channel: String,
    pub color_scheme: ColorScheme,
    pub show_depth_overlay: bool,
    pub favorites_bar: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            version: 1,
            tray_enabled: true,
            tray_pinned: Vec::new(),
            open_at_login: false,
            keep_running: true,
            update_channel: "stable".to_owned(),
            color_scheme: ColorScheme::Dark,
            show_depth_overlay: false,
            favorites_bar: false,
        }
    }
}

/// Workspace tab state (multi-tab + multi-window).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceTab {
    pub id: String,
    pub title: String,
    pub layout: GridLayout,
    pub active_cell: usize,
    pub cells: Vec<ChartCell>,
}

impl WorkspaceTab {
    pub fn new(id: impl Into<String>, title: impl Into<String>, symbol: InstrumentId) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            layout: GridLayout::Single,
            active_cell: 0,
            cells: vec![ChartCell::new(0, symbol, Timeframe::M15)],
        }
    }

    pub fn active_cell(&self) -> Option<&ChartCell> {
        self.cells.get(self.active_cell).or_else(|| self.cells.first())
    }

    pub fn active_cell_mut(&mut self) -> Option<&mut ChartCell> {
        let idx = self.active_cell;
        if idx < self.cells.len() {
            self.cells.get_mut(idx)
        } else {
            self.cells.first_mut()
        }
    }

    pub fn set_layout(&mut self, layout: GridLayout) {
        self.layout = layout;
        let needed = layout.cell_count();
        let fallback_sym = self.cells.first().map(|c| c.symbol.clone());
        let fallback_tf = self
            .cells
            .first()
            .map_or(Timeframe::M15, |c| c.timeframe);
        let diverse_defaults = [
            "BINANCE:BTCUSDT",
            "BINANCE:ETHUSDT",
            "NASDAQ:NVDA",
            "FX:EURUSD",
            "COMMODITY:XAUUSD",
            "NASDAQ:AAPL",
            "BINANCE:SOLUSDT",
            "NYSE:SPY",
        ];
        while self.cells.len() < needed {
            let idx = self.cells.len();
            let chosen = diverse_defaults
                .iter()
                .filter_map(|s| InstrumentId::new(*s).ok())
                .find(|cand| !self.cells.iter().any(|c| c.symbol == *cand))
                .or_else(|| fallback_sym.clone());
            if let Some(sym) = chosen {
                self.cells.push(ChartCell::new(idx, sym, fallback_tf));
            } else {
                break;
            }
        }
        self.cells.truncate(needed);
        if self.active_cell >= self.cells.len() {
            self.active_cell = 0;
        }
    }
}

/// Far-right rail inspector panel selection (matches all 9 Vela `#quant-widgets` panels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum InspectorTab {
    Watchlist,
    Alerts,
    OrderPanel,
    #[default]
    OrderBook,
    Journal,
    PineEditor,
    ObjectTree,
    DataWindow,
    Tables,
}

/// Sub-tab inside the Order Book panel (`Book | DOM | Trades`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OrderBookSubTab {
    #[default]
    Book,
    Dom,
    Trades,
}

/// Filter segmented control inside Watchlist (`All | Gainers | Losers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WatchlistFilter {
    #[default]
    All,
    Gainers,
    Losers,
}

/// Bottom drawer tab selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BottomTab {
    #[default]
    Backtest,
    Orders,
    Console,
}

/// Root serializable workspace document (pure data, undoable).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceDocument {
    pub active_tab_id: String,
    pub tabs: Vec<WorkspaceTab>,
    pub watchlists: Vec<Watchlist>,
    pub active_watchlist_id: String,
    pub watchlist_filter: WatchlistFilter,
    pub orderbook_subtab: OrderBookSubTab,
    pub active_range: String,
    pub timeframe_favorites: Vec<Timeframe>,
    pub crosshair: CrosshairMode,
    pub snap: SnapMode,
    pub stay_in_drawing: bool,
    pub drawing_mode: Option<DrawingMode>,
    pub armed_tool: Option<String>,
    pub favorite_tools: Vec<String>,
    pub view_mode: ViewMode,
    pub quant_chat_open: bool,
    pub drawing_rail_collapsed: bool,
    pub inspector_tab: InspectorTab,
    pub bottom_tab: BottomTab,
    pub bottom_open: bool,
    pub right_dock_open: bool,
    #[serde(default)]
    pub quant_on_right: bool,
    #[serde(default)]
    pub sync_drawings_all_charts: bool,
    #[serde(default)]
    pub drawings_hidden: bool,
    #[serde(default)]
    pub drawings_locked_all: bool,
    #[serde(default)]
    pub chart_settings: ChartSettings,
    #[serde(default)]
    pub orderbook_config: OrderBookConfig,
    #[serde(default)]
    pub watchlist_config: WatchlistConfig,
    #[serde(default)]
    pub layout_sync: LayoutSyncConfig,
    #[serde(default)]
    pub replay: ReplayState,
    #[serde(default)]
    pub favorite_indicators: Vec<String>,
    #[serde(default)]
    pub indicator_templates: Vec<IndicatorTemplate>,
    #[serde(default)]
    pub journal_entries: Vec<JournalEntry>,
    #[serde(default = "default_pine_source")]
    pub pine_script_source: String,
    pub settings: SettingsState,
    pub revision: u64,
}

fn default_pine_source() -> String {
    "//@version=6\nstrategy(\"GALER EMA Cross\", overlay=true, fee_bps=4.0)\nfast = ta.ema(close, 9)\nslow = ta.ema(close, 21)\nif ta.crossover(fast, slow)\n    strategy.entry(\"Long\", strategy.long)\nif ta.crossunder(fast, slow)\n    strategy.entry(\"Short\", strategy.short)".to_owned()
}

impl WorkspaceDocument {
    pub fn default_seeded() -> GalerResult<Self> {
        let btc = InstrumentId::new("BINANCE:BTCUSDT")?;
        let eth = InstrumentId::new("BINANCE:ETHUSDT")?;
        let sol = InstrumentId::new("BINANCE:SOLUSDT")?;
        let nvda = InstrumentId::new("NASDAQ:NVDA")?;
        let aapl = InstrumentId::new("NASDAQ:AAPL")?;
        let eurusd = InstrumentId::new("FX:EURUSD")?;
        let xauusd = InstrumentId::new("COMMODITY:XAUUSD")?;

        let tab1 = WorkspaceTab::new("ws-main", "BTCUSDT · 15m", btc.clone());
        let mut tab2 = WorkspaceTab::new("ws-equities", "NVDA · 1h", nvda.clone());
        if let Some(cell) = tab2.active_cell_mut() {
            cell.timeframe = Timeframe::H1;
        }

        let watchlists = vec![
            Watchlist {
                id: "wl-core".to_owned(),
                name: "Global Liquidity".to_owned(),
                symbols: vec![btc.clone(), eth, sol, nvda, aapl, eurusd, xauusd],
                flags: BTreeMap::new(),
            },
            Watchlist {
                id: "wl-crypto".to_owned(),
                name: "Crypto Perps".to_owned(),
                symbols: vec![
                    btc.clone(),
                    InstrumentId::new("BINANCE:ETHUSDT")?,
                    InstrumentId::new("BINANCE:SOLUSDT")?,
                ],
                flags: BTreeMap::new(),
            },
        ];

        let settings = SettingsState {
            tray_pinned: vec![btc, InstrumentId::new("NASDAQ:NVDA")?],
            ..SettingsState::default()
        };

        Ok(Self {
            active_tab_id: "ws-main".to_owned(),
            tabs: vec![tab1, tab2],
            watchlists,
            active_watchlist_id: "wl-core".to_owned(),
            watchlist_filter: WatchlistFilter::All,
            orderbook_subtab: OrderBookSubTab::Book,
            active_range: "7D".to_owned(),
            timeframe_favorites: vec![
                Timeframe::M1,
                Timeframe::M5,
                Timeframe::M15,
                Timeframe::H1,
                Timeframe::H4,
                Timeframe::D1,
            ],
            crosshair: CrosshairMode::Active,
            snap: SnapMode::Off,
            stay_in_drawing: false,
            drawing_mode: None,
            armed_tool: None,
            favorite_tools: vec![
                "trendline".to_owned(),
                "hline".to_owned(),
                "fib-retracement".to_owned(),
                "rect".to_owned(),
                "long-position".to_owned(),
            ],
            view_mode: ViewMode::Chart,
            quant_chat_open: false,
            drawing_rail_collapsed: false,
            inspector_tab: InspectorTab::OrderBook,
            bottom_tab: BottomTab::Backtest,
            bottom_open: false,
            right_dock_open: true,
            quant_on_right: false,
            sync_drawings_all_charts: false,
            drawings_hidden: false,
            drawings_locked_all: false,
            chart_settings: ChartSettings::default(),
            orderbook_config: OrderBookConfig::default(),
            watchlist_config: WatchlistConfig::default(),
            layout_sync: LayoutSyncConfig::default(),
            replay: ReplayState::default(),
            favorite_indicators: vec!["ema-20".to_owned(), "rsi-14".to_owned()],
            indicator_templates: vec![
                IndicatorTemplate {
                    id: "tpl-trend".to_owned(),
                    name: "Trend Momentum (EMA 20/50 + RSI)".to_owned(),
                    indicators: vec!["ema-20".to_owned(), "ema-50".to_owned(), "rsi-14".to_owned()],
                },
                IndicatorTemplate {
                    id: "tpl-vol".to_owned(),
                    name: "Volatility & Flow (VWAP + BB)".to_owned(),
                    indicators: vec!["vwap".to_owned(), "bb-20".to_owned()],
                },
                IndicatorTemplate {
                    id: "tpl-smc".to_owned(),
                    name: "SMC Liquidity Structure".to_owned(),
                    indicators: vec!["smc-swings".to_owned(), "ema-20".to_owned()],
                },
            ],
            journal_entries: vec![JournalEntry {
                id: "jrn-001".to_owned(),
                timestamp_ms: 1_766_050_484_000,
                symbol: "BINANCE:BTCUSDT".to_owned(),
                tag: "Liquidity Sweep".to_owned(),
                note: "Monitored multi-venue NBBO tightening to 2.00 bps ahead of breakout.".to_owned(),
                trade_id: None,
                realized_pnl: None,
            }],
            pine_script_source: default_pine_source(),
            settings,
            revision: 1,
        })
    }

    pub fn active_tab(&self) -> Option<&WorkspaceTab> {
        self.tabs
            .iter()
            .find(|t| t.id == self.active_tab_id)
            .or_else(|| self.tabs.first())
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut WorkspaceTab> {
        let target_id = self.active_tab_id.clone();
        if let Some(pos) = self.tabs.iter().position(|t| t.id == target_id) {
            self.tabs.get_mut(pos)
        } else {
            self.tabs.first_mut()
        }
    }

    pub fn active_cell(&self) -> Option<&ChartCell> {
        self.active_tab().and_then(WorkspaceTab::active_cell)
    }

    pub fn active_cell_mut(&mut self) -> Option<&mut ChartCell> {
        self.active_tab_mut().and_then(WorkspaceTab::active_cell_mut)
    }

    pub fn active_watchlist(&self) -> Option<&Watchlist> {
        self.watchlists
            .iter()
            .find(|w| w.id == self.active_watchlist_id)
            .or_else(|| self.watchlists.first())
    }

    pub fn active_watchlist_mut(&mut self) -> Option<&mut Watchlist> {
        let target_id = self.active_watchlist_id.clone();
        if let Some(pos) = self.watchlists.iter().position(|w| w.id == target_id) {
            self.watchlists.get_mut(pos)
        } else {
            self.watchlists.first_mut()
        }
    }

    pub fn appearance(&self) -> &ChartAppearanceSettings {
        &self.chart_settings.appearance
    }

    pub fn appearance_mut(&mut self) -> &mut ChartAppearanceSettings {
        &mut self.chart_settings.appearance
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn grid_layout_resizes_cells_cleanly() {
        let mut doc = WorkspaceDocument::default_seeded().unwrap();
        doc.active_tab_mut().unwrap().set_layout(GridLayout::Grid2x2);
        assert_eq!(doc.active_tab().unwrap().cells.len(), 4);
        doc.active_tab_mut().unwrap().set_layout(GridLayout::Grid4x4);
        assert_eq!(doc.active_tab().unwrap().cells.len(), 16);
        doc.active_tab_mut().unwrap().set_layout(GridLayout::Single);
        assert_eq!(doc.active_tab().unwrap().cells.len(), 1);
    }

    #[test]
    fn all_13_grid_layouts_including_asymmetric_presets_roundtrip() {
        assert_eq!(GridLayout::ALL.len(), 13);
        let mut doc = WorkspaceDocument::default_seeded().unwrap();
        for layout in GridLayout::ALL {
            assert_eq!(GridLayout::parse(layout.id()).unwrap(), layout);
            assert_eq!(GridLayout::from_str_id(layout.id()), Some(layout));
            assert!(!layout.label().is_empty());
            doc.active_tab_mut().unwrap().set_layout(layout);
            assert_eq!(doc.active_tab().unwrap().cells.len(), layout.cell_count());
        }
        assert_eq!(GridLayout::ThreeByOne.cell_count(), 3);
        assert_eq!(GridLayout::TwoPlusOne.cell_count(), 3);
        assert_eq!(GridLayout::OnePlusTwo.cell_count(), 3);
        assert_eq!(GridLayout::ThreePlusOne.cell_count(), 4);
        assert_eq!(GridLayout::ThreeByTwo.cell_count(), 6);
        assert_eq!(GridLayout::FourByTwo.cell_count(), 8);
        assert!(GridLayout::TwoPlusOne.is_asymmetric());
        assert!(GridLayout::OnePlusTwo.is_asymmetric());
        assert!(GridLayout::ThreePlusOne.is_asymmetric());
        assert!(!GridLayout::Grid2x2.is_asymmetric());
    }

    #[test]
    fn chart_appearance_settings_defaults_and_backwards_compat() {
        let def = ChartAppearanceSettings::default();
        assert!(!def.show_session_breaks);
        assert!(!def.show_high_low_markers);
        assert!(!def.show_bid_ask_lines);
        assert!(def.show_countdown);
        assert!(!def.show_vpvr);
        assert_eq!(def.magnet_mode, "off");
        assert_eq!(def.timezone_offset_mins, 0);
        assert!(def.sync_crosshair);
        assert!(!def.sync_symbol);
        assert!(!def.sync_timeframe);
        assert!(def.auto_scale);
        assert_eq!(def.snap_mode(), SnapMode::Off);
        assert_eq!(def.timezone_label(), "UTC");

        let mut custom = def.clone();
        custom.set_snap_mode(SnapMode::Strong);
        assert_eq!(custom.magnet_mode, "strong");
        assert_eq!(custom.snap_mode(), SnapMode::Strong);
        custom.timezone_offset_mins = -300;
        assert_eq!(custom.timezone_label(), "UTC-5");
        custom.timezone_offset_mins = 330;
        assert_eq!(custom.timezone_label(), "UTC+5:30");

        let mut doc = WorkspaceDocument::default_seeded().unwrap();
        assert_eq!(doc.appearance(), &ChartAppearanceSettings::default());
        assert!(!doc.drawings_hidden);
        assert!(!doc.drawings_locked_all);
        assert_eq!(doc.replay.cut_timestamp_ms, None);
        doc.appearance_mut().show_vpvr = true;
        assert!(doc.chart_settings.appearance.show_vpvr);
    }
}
