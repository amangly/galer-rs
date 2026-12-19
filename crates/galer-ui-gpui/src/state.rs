//! Shared interactive UI state types for GPUI popovers, text inputs, multi-point drawings,
//! measure ruler, capture-for-quant, and chart settings tabs.

use galer_drawings::{ChartPoint, DrawingKind};
use galer_types::OrderKind;
use std::collections::BTreeMap;

/// Active floating dropdown, flyout, or modal popover in the workstation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopoverKind {
    SymbolSearch,
    CompareSymbol,
    TimeframeMenu,
    ChartStyleMenu,
    LayoutMenu,
    IndicatorsModal,
    FavoriteIndicatorsMenu,
    IndicatorTemplatesMenu,
    WorkspacesMenu,
    /// Left-rail drawing group flyout (`Lines`, `Fibonacci`, `Patterns`, `Measurements`, `Shapes`, `Text`, `Icons`).
    DrawingGroupFlyout(String),
    MagnetMenu,
    OrderBookVenueMenu,
    OrderBookTickMenu,
    OrderBookSettingsMenu,
    WatchlistViewMenu,
    QuantChatOptionsMenu,
    QuantModelMenu,
    QuantPermissionsMenu,
    QuantAttachmentsMenu,
    QuantQuickActionsMenu,
    ChartSettingsModal,
    ConnectAgentModal,
    WorkflowsModal,
    CommandPalette,
    TrayPopover,
    /// Indicator parameter & style editor popover for a specific attached indicator slug.
    IndicatorParamsPopover(String),
    /// Provider sign-in method selector dropdown inside Agent Settings.
    ProviderSignInMenu(String),
    /// T3-style GitHub Releases Auto-Update popover anchored under the topbar update pill.
    UpdatePopover,
    /// TradingView `Alt+G` Go-To Date & Timestamp jump modal.
    GoToDateModal,
    /// TradingView bottom-bar Timezone selector popover (`UTC`, `NY`, `LDN`, `TYO`, `SGP`, `FRA`).
    TimezoneMenu,
    /// TradingView price-axis hover `+` quick-action menu (`Add Alert`, `Buy Limit`, `Sell Limit`).
    PriceAxisActionMenu,
}

impl PopoverKind {
    /// Returns `true` for large modal dialogs that dim the workstation and strictly isolate
    /// mouse-wheel scroll, drag, and pointer interactions from the chart canvas behind them.
    pub const fn is_modal(&self) -> bool {
        matches!(
            self,
            Self::SymbolSearch
                | Self::CompareSymbol
                | Self::IndicatorsModal
                | Self::ChartSettingsModal
                | Self::ConnectAgentModal
                | Self::WorkflowsModal
                | Self::CommandPalette
                | Self::GoToDateModal
        )
    }
}

/// Drag-zoom selection rectangle for the TradingView Magnifier Zoom-In mode.
#[derive(Debug, Clone, Copy)]
pub struct ZoomBoxRect {
    pub cell_idx: usize,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// Supported TradingView chart display timezone presets `(id, short_label, full_label, offset_mins)`.
pub const TIMEZONE_PRESETS: [(&str, &str, &str, i32); 6] = [
    ("utc", "UTC", "UTC (Coordinated Universal Time)", 0),
    ("ny", "UTC-5 NY", "New York (UTC-5)", -300),
    ("ldn", "UTC+0 LDN", "London (UTC+0)", 0),
    ("fra", "UTC+1 FRA", "Frankfurt (UTC+1)", 60),
    ("sgp", "UTC+8 SGP", "Singapore / Hong Kong (UTC+8)", 480),
    ("tyo", "UTC+9 TYO", "Tokyo (UTC+9)", 540),
];

/// Which editable text input currently holds keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InputTarget {
    QuantPrompt,
    SymbolSearch,
    CompareSearch,
    CustomTimeframe,
    IndicatorSearch,
    DrawingFlyoutSearch,
    WatchlistSearch,
    WatchlistAddSymbol,
    CommandPaletteSearch,
    OrderQty,
    OrderLimitPrice,
    OrderStopLoss,
    OrderTakeProfit,
    AlertPrice,
    AlertMessage,
    JournalNote,
    PineEditor,
    TemplateName,
    WorkspaceName,
    WorkflowReason,
    AcpRegistrySearch,
    CustomAcpCmd,
    SwarmGoal,
    ProviderDisplayName,
    ModelPickerSearch,
    ProviderBinaryPath,
    ProviderLaunchArgs,
    ProviderModelFilter,
    ProviderCustomModelSlug,
    ProviderEnvKey,
    ProviderEnvValue,
    ThreadSearch,
    ThreadRename,
    DrawingLabelEdit,
    WatchlistNewName,
    WatchlistRename,
    OrderStopPrice,
    OrderTrailingBps,
    IndicatorPeriod,
    IndicatorFastPeriod,
    IndicatorSlowPeriod,
    IndicatorSignalPeriod,
    IndicatorStdDev,
    GoToDate,
}

/// Active sub-view inside the T3-style Agentic Quant control panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantPanelView {
    Chat,
    Swarm,
    Workflows,
}

/// Top scope toggle in T3 Code's `WorkflowsPage` (`Needs You | All Runs | Definitions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowsScopeTab {
    NeedsYou,
    AllRuns,
    Definitions,
}

/// Tabs inside the T3-style `Connect & Setup Agents` modal (`Your Agents | ACP Registry | Live Probe`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSetupTab {
    YourAgents,
    AcpRegistry,
    LiveProbe,
}

/// Tabs in the 5-tab `Chart Settings` modal matching Vela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Symbol,
    StatusLine,
    ScalesAndLines,
    Canvas,
    Advanced,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::Symbol,
        Self::StatusLine,
        Self::ScalesAndLines,
        Self::Canvas,
        Self::Advanced,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Symbol => "Symbol",
            Self::StatusLine => "Status line",
            Self::ScalesAndLines => "Scales and lines",
            Self::Canvas => "Canvas",
            Self::Advanced => "Advanced",
        }
    }
}

/// Tabs in the `Connect an Agent` modal (BYOS ACP CLI onboarding, zero login).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectAgentTab {
    ClaudeCode,
    CodexCli,
    GeminiCli,
    OpenCode,
    StdioMcp,
}

impl ConnectAgentTab {
    pub const ALL: [Self; 5] = [
        Self::ClaudeCode,
        Self::CodexCli,
        Self::GeminiCli,
        Self::OpenCode,
        Self::StdioMcp,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::CodexCli => "Codex CLI",
            Self::GeminiCli => "Gemini CLI",
            Self::OpenCode => "OpenCode",
            Self::StdioMcp => "MCP / Stdio",
        }
    }

    pub const fn provider_id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::CodexCli => "codex",
            Self::GeminiCli => "gemini-cli",
            Self::OpenCode => "opencode",
            Self::StdioMcp => "antigravity",
        }
    }
}

/// Market asset-class filter tabs in Vela's Symbol Search & Compare modals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolClassTab {
    All,
    Crypto,
    Stocks,
    Etfs,
    Forex,
    Indices,
    Commodities,
    Bonds,
    Futures,
    Memecoins,
}

impl SymbolClassTab {
    pub const ALL: [Self; 10] = [
        Self::All,
        Self::Crypto,
        Self::Stocks,
        Self::Etfs,
        Self::Forex,
        Self::Indices,
        Self::Commodities,
        Self::Bonds,
        Self::Futures,
        Self::Memecoins,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Crypto => "Crypto",
            Self::Stocks => "Stocks",
            Self::Etfs => "ETFs",
            Self::Forex => "Forex",
            Self::Indices => "Indices",
            Self::Commodities => "Commodities",
            Self::Bonds => "Bonds",
            Self::Futures => "Futures",
            Self::Memecoins => "Memecoins",
        }
    }

    /// Maps this UI tab to the canonical `galer_data::search_live_symbols_filtered` class filter.
    pub const fn api_filter(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Crypto | Self::Memecoins => Some("Crypto"),
            Self::Stocks => Some("Stocks"),
            Self::Etfs => Some("ETFs"),
            Self::Forex => Some("Forex"),
            Self::Indices => Some("Indices"),
            Self::Commodities | Self::Futures => Some("Commodities"),
            Self::Bonds => Some("Bonds"),
        }
    }

    /// Maps a canonical `galer_data` asset-class label (`"Crypto"`, `"Stocks"`, `"ETFs"`,
    /// `"Indices"`, `"Forex"`, `"Commodities"`, `"Bonds"`) to a [`SymbolClassTab`].
    pub fn from_asset_class_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "crypto" | "cryptocurrency" => Self::Crypto,
            "stocks" | "equity" | "stock" => Self::Stocks,
            "etfs" | "etf" => Self::Etfs,
            "forex" | "fx" | "currency" => Self::Forex,
            "indices" | "index" => Self::Indices,
            "commodities" | "commodity" => Self::Commodities,
            "bonds" | "bond" | "rates" | "economy" => Self::Bonds,
            "futures" | "future" => Self::Futures,
            "memecoins" => Self::Memecoins,
            _ => Self::Stocks,
        }
    }
}

/// Indicator library category tabs in Vela's Indicators modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndicatorCategoryTab {
    All,
    Favorites,
    MyScripts,
    Basic,
    OrderFlow,
    Trend,
    Momentum,
    Volatility,
    Volume,
    Structure,
}

impl IndicatorCategoryTab {
    pub const ALL: [Self; 10] = [
        Self::All,
        Self::Favorites,
        Self::MyScripts,
        Self::Basic,
        Self::OrderFlow,
        Self::Trend,
        Self::Momentum,
        Self::Volatility,
        Self::Volume,
        Self::Structure,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Favorites => "Favorites",
            Self::MyScripts => "My scripts",
            Self::Basic => "Basic",
            Self::OrderFlow => "Order flow",
            Self::Trend => "Trend",
            Self::Momentum => "Momentum",
            Self::Volatility => "Volatility",
            Self::Volume => "Volume",
            Self::Structure => "Structure",
        }
    }
}

/// Complete multi-point drawing object projected onto the GPU chart canvas.
#[derive(Debug, Clone)]
pub struct CanvasDrawing {
    pub id: String,
    pub kind: DrawingKind,
    pub points: Vec<ChartPoint>,
    pub color_hex: u32,
    pub label: Option<String>,
    pub locked: bool,
}

/// Active 2-point rubber-band preview while placing a drawing on the chart.
#[derive(Debug, Clone)]
pub struct PendingDrawing {
    pub cell_idx: usize,
    pub kind: DrawingKind,
    pub anchor: ChartPoint,
    pub cursor: ChartPoint,
    pub color_hex: u32,
}

/// Active Measure Ruler selection (`+ΔPrice (+Δ%) · N bars · Duration`).
#[derive(Debug, Clone)]
pub struct MeasureOverlay {
    pub cell_idx: usize,
    pub anchor: ChartPoint,
    pub cursor: ChartPoint,
    pub locked: bool,
    pub timeframe_ms: i64,
}

/// Active Capture-for-Quant selection box in normalized canvas coordinates `[0..1]`.
#[derive(Debug, Clone, Copy)]
pub struct CaptureRect {
    pub cell_idx: usize,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// Overlay comparison symbol polyline (`Same % scale` / `New price scale`).
#[derive(Debug, Clone)]
pub struct CompareOverlay {
    pub label: String,
    pub color_hex: u32,
    pub closes: Vec<f64>,
}

/// Right-click context menu state anchored to chart canvas or workspace tab.
#[derive(Debug, Clone)]
pub enum ContextMenuState {
    ChartCanvas {
        x: f32,
        y: f32,
        cell_idx: usize,
        price: f64,
        time_ms: i64,
    },
    WorkspaceTab {
        x: f32,
        y: f32,
        tab_id: String,
    },
}

/// Active sub-tab in the Strategy Backtester bottom drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StrategyTesterTab {
    #[default]
    Overview,
    Performance,
    Trades,
    LiveScorecard,
}

impl StrategyTesterTab {
    pub const ALL: [Self; 4] = [
        Self::Overview,
        Self::Performance,
        Self::Trades,
        Self::LiveScorecard,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Performance => "Performance",
            Self::Trades => "Trades",
            Self::LiveScorecard => "Live Scorecard",
        }
    }
}

/// Active sub-tab in the Watchlist right-dock panel (`Quotes | News | Calendar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WatchlistDockTab {
    #[default]
    Quotes,
    News,
    Calendar,
}

impl WatchlistDockTab {
    pub const ALL: [Self; 3] = [Self::Quotes, Self::News, Self::Calendar];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Quotes => "Watchlist",
            Self::News => "News",
            Self::Calendar => "Calendar",
        }
    }
}

/// Active sub-tab in the Tables & Screener right-dock panel (`Screener | News | Calendar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TablesDockTab {
    #[default]
    Screener,
    News,
    Calendar,
}

impl TablesDockTab {
    pub const ALL: [Self; 3] = [Self::Screener, Self::News, Self::Calendar];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Screener => "Screener",
            Self::News => "News",
            Self::Calendar => "Calendar",
        }
    }
}

/// Multi-market asset-class filter pills inside the Live Screener panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenerAssetFilter {
    #[default]
    All,
    Crypto,
    Stocks,
    Forex,
    Indices,
    Commodities,
    Bonds,
}

impl ScreenerAssetFilter {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Crypto,
        Self::Stocks,
        Self::Forex,
        Self::Indices,
        Self::Commodities,
        Self::Bonds,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Crypto => "Crypto",
            Self::Stocks => "Stocks",
            Self::Forex => "Forex",
            Self::Indices => "Indices",
            Self::Commodities => "Commodities",
            Self::Bonds => "Bonds",
        }
    }

    pub fn matches_asset_class(self, class_name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Crypto => class_name.eq_ignore_ascii_case("Crypto"),
            Self::Stocks => {
                class_name.eq_ignore_ascii_case("Stocks") || class_name.eq_ignore_ascii_case("ETFs")
            }
            Self::Forex => class_name.eq_ignore_ascii_case("Forex"),
            Self::Indices => class_name.eq_ignore_ascii_case("Indices"),
            Self::Commodities => class_name.eq_ignore_ascii_case("Commodities"),
            Self::Bonds => class_name.eq_ignore_ascii_case("Bonds"),
        }
    }
}

/// Sort column in the Live Multi-Market Screener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenerSortField {
    Symbol,
    Price,
    #[default]
    ChangePct,
    Volume,
}

impl ScreenerSortField {
    pub const ALL: [Self; 4] = [Self::Symbol, Self::Price, Self::ChangePct, Self::Volume];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Symbol => "Sym",
            Self::Price => "Price",
            Self::ChangePct => "Chg%",
            Self::Volume => "Vol",
        }
    }
}

/// Impact level filter for the Live Economic Calendar (`All | High | Med | Low`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CalendarImpactFilter {
    #[default]
    All,
    High,
    Medium,
    Low,
}

impl CalendarImpactFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::High, Self::Medium, Self::Low];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::High => "High",
            Self::Medium => "Med",
            Self::Low => "Low",
        }
    }

    pub fn matches_impact(self, impact: &str) -> bool {
        match self {
            Self::All => true,
            Self::High => impact.eq_ignore_ascii_case("High"),
            Self::Medium => impact.eq_ignore_ascii_case("Medium") || impact.eq_ignore_ascii_case("Med"),
            Self::Low => impact.eq_ignore_ascii_case("Low"),
        }
    }
}

/// Active interactive vector drawing drag operation on the chart canvas.
#[derive(Debug, Clone)]
pub enum DrawingDragMode {
    Move {
        drawing_id: String,
        cell_idx: usize,
        last_time_ms: i64,
        last_price: f64,
    },
    ResizeAnchor {
        drawing_id: String,
        cell_idx: usize,
        anchor_index: usize,
    },
}

/// Kind of autocomplete token currently being edited in the T3 Quant Composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerAutocompleteKind {
    Slash,
    Mention,
}

/// One candidate suggestion in the Quant Composer `/` slash or `@` symbol popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerAutocompleteItem {
    pub kind: ComposerAutocompleteKind,
    pub insert: String,
    pub label: String,
    pub detail: String,
}

/// Clamps `idx` to a valid UTF-8 character boundary within `s`.
fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i = i.saturating_sub(1);
    }
    i
}

/// Returns the previous UTF-8 character boundary strictly before `idx` (or 0).
fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = clamp_char_boundary(s, idx);
    if i == 0 {
        return 0;
    }
    i = i.saturating_sub(1);
    while i > 0 && !s.is_char_boundary(i) {
        i = i.saturating_sub(1);
    }
    i
}

/// Returns the next UTF-8 character boundary strictly after `idx` (or `s.len()`).
fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = clamp_char_boundary(s, idx);
    if i >= s.len() {
        return s.len();
    }
    i = i.saturating_add(1);
    while i < s.len() && !s.is_char_boundary(i) {
        i = i.saturating_add(1);
    }
    i
}

/// Holds live text buffers, UTF-8 caret offsets, select-all state, undo stacks, and
/// prompt history for all editable GPUI inputs across panels & modals.
#[derive(Debug, Clone)]
pub struct InputStore {
    pub buffers: BTreeMap<InputTarget, String>,
    pub carets: BTreeMap<InputTarget, usize>,
    pub select_all_active: BTreeMap<InputTarget, bool>,
    pub undo_stacks: BTreeMap<InputTarget, Vec<String>>,
    pub redo_stacks: BTreeMap<InputTarget, Vec<String>>,
    pub prompt_history: Vec<String>,
    pub prompt_history_idx: Option<usize>,
    pub prompt_draft_before_history: String,
}

impl Default for InputStore {
    fn default() -> Self {
        let mut buffers = BTreeMap::new();
        buffers.insert(InputTarget::OrderQty, "0.50".to_owned());
        buffers.insert(InputTarget::OrderLimitPrice, "".to_owned());
        buffers.insert(InputTarget::OrderStopLoss, "".to_owned());
        buffers.insert(InputTarget::OrderTakeProfit, "".to_owned());
        buffers.insert(InputTarget::OrderStopPrice, "".to_owned());
        buffers.insert(InputTarget::OrderTrailingBps, "50".to_owned());
        buffers.insert(InputTarget::AlertPrice, "".to_owned());
        buffers.insert(InputTarget::AlertMessage, "Price alert triggered".to_owned());
        buffers.insert(InputTarget::JournalNote, "".to_owned());
        buffers.insert(InputTarget::TemplateName, "My Setup".to_owned());
        buffers.insert(InputTarget::WorkspaceName, "Quant Desk".to_owned());
        Self {
            buffers,
            carets: BTreeMap::new(),
            select_all_active: BTreeMap::new(),
            undo_stacks: BTreeMap::new(),
            redo_stacks: BTreeMap::new(),
            prompt_history: Vec::new(),
            prompt_history_idx: None,
            prompt_draft_before_history: String::new(),
        }
    }
}

impl InputStore {
    pub fn get(&self, target: InputTarget) -> &str {
        self.buffers.get(&target).map_or("", String::as_str)
    }

    pub fn caret(&self, target: InputTarget) -> usize {
        let s = self.get(target);
        match self.carets.get(&target).copied() {
            Some(c) => clamp_char_boundary(s, c),
            None => s.len(),
        }
    }

    pub fn set_caret(&mut self, target: InputTarget, byte_idx: usize) {
        let clamped = clamp_char_boundary(self.get(target), byte_idx);
        self.carets.insert(target, clamped);
        self.select_all_active.insert(target, false);
    }

    pub fn is_selected_all(&self, target: InputTarget) -> bool {
        self.select_all_active.get(&target).copied().unwrap_or(false) && !self.get(target).is_empty()
    }

    pub fn select_all(&mut self, target: InputTarget) {
        let len = self.get(target).len();
        self.carets.insert(target, len);
        self.select_all_active.insert(target, len > 0);
    }

    pub fn clear_selection(&mut self, target: InputTarget) {
        self.select_all_active.insert(target, false);
    }

    fn push_undo_snapshot(&mut self, target: InputTarget) {
        let current = self.get(target).to_owned();
        let stack = self.undo_stacks.entry(target).or_default();
        if stack.last().is_some_and(|prev| prev == &current) {
            return;
        }
        stack.push(current);
        if stack.len() > 64 {
            let excess = stack.len().saturating_sub(64);
            let _ = stack.drain(0..excess);
        }
        if let Some(redo) = self.redo_stacks.get_mut(&target) {
            redo.clear();
        }
    }

    pub fn set(&mut self, target: InputTarget, value: impl Into<String>) {
        let val = value.into();
        let len = val.len();
        self.buffers.insert(target, val);
        self.carets.insert(target, len);
        self.select_all_active.insert(target, false);
    }

    pub fn insert_at_caret(&mut self, target: InputTarget, s: &str) {
        if s.is_empty() {
            return;
        }
        self.push_undo_snapshot(target);
        let replace_all = self.is_selected_all(target);
        let pos = if replace_all { 0 } else { self.caret(target) };
        let buf = self.buffers.entry(target).or_default();
        if replace_all {
            buf.clear();
        }
        let safe_pos = clamp_char_boundary(buf, pos);
        buf.insert_str(safe_pos, s);
        let next_pos = safe_pos.saturating_add(s.len());
        self.carets.insert(target, next_pos);
        self.select_all_active.insert(target, false);
        if target == InputTarget::QuantPrompt {
            self.prompt_history_idx = None;
        }
    }

    pub fn push_str(&mut self, target: InputTarget, s: &str) {
        self.insert_at_caret(target, s);
    }

    pub fn backspace_at_caret(&mut self, target: InputTarget) {
        if self.is_selected_all(target) {
            self.push_undo_snapshot(target);
            self.clear(target);
            return;
        }
        let pos = self.caret(target);
        if pos == 0 {
            return;
        }
        self.push_undo_snapshot(target);
        let buf = self.buffers.entry(target).or_default();
        let safe_pos = clamp_char_boundary(buf, pos);
        let prev = prev_char_boundary(buf, safe_pos);
        if prev < safe_pos {
            let _ = buf.drain(prev..safe_pos);
            self.carets.insert(target, prev);
        }
        self.select_all_active.insert(target, false);
        if target == InputTarget::QuantPrompt {
            self.prompt_history_idx = None;
        }
    }

    pub fn delete_forward_at_caret(&mut self, target: InputTarget) {
        if self.is_selected_all(target) {
            self.push_undo_snapshot(target);
            self.clear(target);
            return;
        }
        let pos = self.caret(target);
        let len = self.get(target).len();
        if pos >= len {
            return;
        }
        self.push_undo_snapshot(target);
        let buf = self.buffers.entry(target).or_default();
        let safe_pos = clamp_char_boundary(buf, pos);
        let next = next_char_boundary(buf, safe_pos);
        if safe_pos < next {
            let _ = buf.drain(safe_pos..next);
            self.carets.insert(target, safe_pos);
        }
        self.select_all_active.insert(target, false);
    }

    pub fn pop_char(&mut self, target: InputTarget) {
        self.backspace_at_caret(target);
    }

    pub fn clear(&mut self, target: InputTarget) {
        self.buffers.insert(target, String::new());
        self.carets.insert(target, 0);
        self.select_all_active.insert(target, false);
    }

    pub fn undo(&mut self, target: InputTarget) -> bool {
        let Some(prev) = self.undo_stacks.get_mut(&target).and_then(Vec::pop) else {
            return false;
        };
        let current = self.get(target).to_owned();
        let redo_stack = self.redo_stacks.entry(target).or_default();
        redo_stack.push(current);
        if redo_stack.len() > 64 {
            let excess = redo_stack.len().saturating_sub(64);
            let _ = redo_stack.drain(0..excess);
        }
        let len = prev.len();
        self.buffers.insert(target, prev);
        self.carets.insert(target, len);
        self.select_all_active.insert(target, false);
        true
    }

    pub fn redo(&mut self, target: InputTarget) -> bool {
        let Some(next) = self.redo_stacks.get_mut(&target).and_then(Vec::pop) else {
            return false;
        };
        let current = self.get(target).to_owned();
        let undo_stack = self.undo_stacks.entry(target).or_default();
        undo_stack.push(current);
        if undo_stack.len() > 64 {
            let excess = undo_stack.len().saturating_sub(64);
            let _ = undo_stack.drain(0..excess);
        }
        let len = next.len();
        self.buffers.insert(target, next);
        self.carets.insert(target, len);
        self.select_all_active.insert(target, false);
        true
    }

    pub fn move_left(&mut self, target: InputTarget) {
        let next = if self.is_selected_all(target) {
            0
        } else {
            let cur = self.caret(target);
            prev_char_boundary(self.get(target), cur)
        };
        self.carets.insert(target, next);
        self.select_all_active.insert(target, false);
    }

    pub fn move_right(&mut self, target: InputTarget) {
        let next = if self.is_selected_all(target) {
            self.get(target).len()
        } else {
            let cur = self.caret(target);
            next_char_boundary(self.get(target), cur)
        };
        self.carets.insert(target, next);
        self.select_all_active.insert(target, false);
    }

    pub fn move_home(&mut self, target: InputTarget, multiline: bool) {
        let next = if multiline {
            let s = self.get(target);
            let cur = self.caret(target);
            s.get(..cur)
                .and_then(|prefix| prefix.rfind('\n'))
                .map_or(0, |nl| nl.saturating_add(1))
        } else {
            0
        };
        self.carets.insert(target, next);
        self.select_all_active.insert(target, false);
    }

    pub fn move_end(&mut self, target: InputTarget, multiline: bool) {
        let s = self.get(target);
        let next = if multiline {
            let cur = self.caret(target);
            s.get(cur..)
                .and_then(|suffix| suffix.find('\n'))
                .map_or(s.len(), |rel| cur.saturating_add(rel))
        } else {
            s.len()
        };
        self.carets.insert(target, next);
        self.select_all_active.insert(target, false);
    }

    /// Moves the caret one line up inside a multiline buffer. Returns `false` if already on line 0.
    pub fn move_up(&mut self, target: InputTarget) -> bool {
        let s = self.get(target);
        let cur = self.caret(target);
        let Some(prefix) = s.get(..cur) else {
            return false;
        };
        let Some(cur_line_nl) = prefix.rfind('\n') else {
            return false;
        };
        let col_chars = prefix
            .get(cur_line_nl.saturating_add(1)..)
            .map_or(0, |seg| seg.chars().count());
        let prev_line_start = prefix
            .get(..cur_line_nl)
            .and_then(|before| before.rfind('\n'))
            .map_or(0, |nl| nl.saturating_add(1));
        let prev_line = s.get(prev_line_start..cur_line_nl).unwrap_or("");
        let target_offset = prev_line
            .char_indices()
            .nth(col_chars)
            .map_or(prev_line.len(), |(byte_i, _)| byte_i);
        self.carets
            .insert(target, prev_line_start.saturating_add(target_offset));
        self.select_all_active.insert(target, false);
        true
    }

    /// Moves the caret one line down inside a multiline buffer. Returns `false` if already on last line.
    pub fn move_down(&mut self, target: InputTarget) -> bool {
        let s = self.get(target);
        let cur = self.caret(target);
        let Some(suffix) = s.get(cur..) else {
            return false;
        };
        let Some(rel_nl) = suffix.find('\n') else {
            return false;
        };
        let cur_line_start = s
            .get(..cur)
            .and_then(|p| p.rfind('\n'))
            .map_or(0, |nl| nl.saturating_add(1));
        let col_chars = s
            .get(cur_line_start..cur)
            .map_or(0, |seg| seg.chars().count());
        let next_line_start = cur.saturating_add(rel_nl).saturating_add(1);
        let next_line_end = s
            .get(next_line_start..)
            .and_then(|rest| rest.find('\n'))
            .map_or(s.len(), |rel| next_line_start.saturating_add(rel));
        let next_line = s.get(next_line_start..next_line_end).unwrap_or("");
        let target_offset = next_line
            .char_indices()
            .nth(col_chars)
            .map_or(next_line.len(), |(byte_i, _)| byte_i);
        self.carets
            .insert(target, next_line_start.saturating_add(target_offset));
        self.select_all_active.insert(target, false);
        true
    }

    pub fn record_prompt_history(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.prompt_history.last().map(String::as_str) != Some(trimmed) {
            self.prompt_history.push(trimmed.to_owned());
            if self.prompt_history.len() > 64 {
                let excess = self.prompt_history.len().saturating_sub(64);
                let _ = self.prompt_history.drain(0..excess);
            }
        }
        self.prompt_history_idx = None;
        self.prompt_draft_before_history.clear();
    }

    pub fn history_prev(&mut self) -> bool {
        if self.prompt_history.is_empty() {
            return false;
        }
        let next_idx = match self.prompt_history_idx {
            None => {
                self.prompt_draft_before_history = self.get(InputTarget::QuantPrompt).to_owned();
                self.prompt_history.len().saturating_sub(1)
            }
            Some(0) => 0,
            Some(i) => i.saturating_sub(1),
        };
        if let Some(entry) = self.prompt_history.get(next_idx).cloned() {
            self.prompt_history_idx = Some(next_idx);
            self.set(InputTarget::QuantPrompt, entry);
            return true;
        }
        false
    }

    pub fn history_next(&mut self) -> bool {
        let Some(cur_idx) = self.prompt_history_idx else {
            return false;
        };
        if cur_idx.saturating_add(1) < self.prompt_history.len() {
            let next_idx = cur_idx.saturating_add(1);
            if let Some(entry) = self.prompt_history.get(next_idx).cloned() {
                self.prompt_history_idx = Some(next_idx);
                self.set(InputTarget::QuantPrompt, entry);
                return true;
            }
        } else {
            self.prompt_history_idx = None;
            let draft = self.prompt_draft_before_history.clone();
            self.set(InputTarget::QuantPrompt, draft);
            return true;
        }
        false
    }
}

/// Alert condition choices in the Alerts panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertConditionKind {
    CrossingUp,
    CrossingDown,
    PriceAbove,
    PriceBelow,
}

impl AlertConditionKind {
    pub const ALL: [Self; 4] = [
        Self::CrossingUp,
        Self::CrossingDown,
        Self::PriceAbove,
        Self::PriceBelow,
    ];

    pub const fn as_payload_str(self) -> &'static str {
        match self {
            Self::CrossingUp => "crossing-up",
            Self::CrossingDown => "crossing-down",
            Self::PriceAbove => "price-above",
            Self::PriceBelow => "price-below",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::CrossingUp => "Crossing Up",
            Self::CrossingDown => "Crossing Down",
            Self::PriceAbove => "Price Above",
            Self::PriceBelow => "Price Below",
        }
    }
}

/// Ticket state for the right-dock Order Panel.
#[derive(Debug, Clone)]
pub struct OrderTicketState {
    pub kind: OrderKind,
    pub side_buy: bool,
    pub stop_limit_mode: bool,
    pub trailing_stop_mode: bool,
    pub tif: String,
    pub reduce_only: bool,
    pub post_only: bool,
}

impl Default for OrderTicketState {
    fn default() -> Self {
        Self {
            kind: OrderKind::Market,
            side_buy: true,
            stop_limit_mode: false,
            trailing_stop_mode: false,
            tif: "GTC".to_owned(),
            reduce_only: false,
            post_only: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CalendarImpactFilter, InputStore, InputTarget, ScreenerAssetFilter, SymbolClassTab,
    };

    #[test]
    fn multi_market_filter_tabs_and_calendar_impacts_map_cleanly() {
        assert_eq!(SymbolClassTab::from_asset_class_str("Crypto"), SymbolClassTab::Crypto);
        assert_eq!(SymbolClassTab::from_asset_class_str("Stocks"), SymbolClassTab::Stocks);
        assert_eq!(SymbolClassTab::from_asset_class_str("ETFs"), SymbolClassTab::Etfs);
        assert_eq!(SymbolClassTab::from_asset_class_str("Forex"), SymbolClassTab::Forex);
        assert_eq!(SymbolClassTab::from_asset_class_str("Indices"), SymbolClassTab::Indices);
        assert_eq!(SymbolClassTab::from_asset_class_str("Commodities"), SymbolClassTab::Commodities);
        assert_eq!(SymbolClassTab::from_asset_class_str("Bonds"), SymbolClassTab::Bonds);
        assert_eq!(SymbolClassTab::Bonds.api_filter(), Some("Bonds"));
        assert_eq!(SymbolClassTab::All.api_filter(), None);

        assert!(ScreenerAssetFilter::Stocks.matches_asset_class("Stocks"));
        assert!(ScreenerAssetFilter::Stocks.matches_asset_class("ETFs"));
        assert!(!ScreenerAssetFilter::Stocks.matches_asset_class("Crypto"));
        assert!(ScreenerAssetFilter::Bonds.matches_asset_class("Bonds"));
        assert!(ScreenerAssetFilter::Indices.matches_asset_class("Indices"));

        assert!(CalendarImpactFilter::High.matches_impact("High"));
        assert!(!CalendarImpactFilter::High.matches_impact("Low"));
        assert!(CalendarImpactFilter::Medium.matches_impact("Medium"));
        assert!(CalendarImpactFilter::All.matches_impact("Low"));
    }

    #[test]
    fn caret_multiline_navigation_insert_delete_and_undo_work() {
        let mut store = InputStore::default();
        store.insert_at_caret(InputTarget::QuantPrompt, "hello world");
        assert_eq!(store.get(InputTarget::QuantPrompt), "hello world");
        assert_eq!(store.caret(InputTarget::QuantPrompt), 11);

        // Move left 5 chars and insert middle text
        for _ in 0..5 {
            store.move_left(InputTarget::QuantPrompt);
        }
        store.insert_at_caret(InputTarget::QuantPrompt, "rust ");
        assert_eq!(store.get(InputTarget::QuantPrompt), "hello rust world");

        // Undo restores prior text cleanly
        assert!(store.undo(InputTarget::QuantPrompt));
        assert_eq!(store.get(InputTarget::QuantPrompt), "hello world");

        // Multiline up/down navigation
        store.set(InputTarget::PineEditor, "line1\nline2\nline3");
        assert_eq!(store.caret(InputTarget::PineEditor), 17);
        assert!(store.move_up(InputTarget::PineEditor));
        assert_eq!(store.caret(InputTarget::PineEditor), 11);
        assert!(store.move_up(InputTarget::PineEditor));
        assert_eq!(store.caret(InputTarget::PineEditor), 5);
        assert!(!store.move_up(InputTarget::PineEditor));
        assert!(store.move_down(InputTarget::PineEditor));
        assert_eq!(store.caret(InputTarget::PineEditor), 11);

        // Select-all + type overwrites cleanly
        store.select_all(InputTarget::QuantPrompt);
        assert!(store.is_selected_all(InputTarget::QuantPrompt));
        store.insert_at_caret(InputTarget::QuantPrompt, "fresh");
        assert_eq!(store.get(InputTarget::QuantPrompt), "fresh");
    }

    #[test]
    fn prompt_history_navigates_and_restores_draft() {
        let mut store = InputStore::default();
        store.record_prompt_history("analyze BTC 15m");
        store.record_prompt_history("/swarm NVDA");
        store.set(InputTarget::QuantPrompt, "draft in progress");

        assert!(store.history_prev());
        assert_eq!(store.get(InputTarget::QuantPrompt), "/swarm NVDA");
        assert!(store.history_prev());
        assert_eq!(store.get(InputTarget::QuantPrompt), "analyze BTC 15m");
        assert!(store.history_next());
        assert_eq!(store.get(InputTarget::QuantPrompt), "/swarm NVDA");
        assert!(store.history_next());
        assert_eq!(store.get(InputTarget::QuantPrompt), "draft in progress");
    }

    #[test]
    fn strategy_tester_tabs_include_live_scorecard() {
        use super::StrategyTesterTab;
        assert_eq!(StrategyTesterTab::ALL.len(), 4);
        assert_eq!(StrategyTesterTab::LiveScorecard.label(), "Live Scorecard");
        assert!(StrategyTesterTab::ALL.contains(&StrategyTesterTab::LiveScorecard));
    }
}
