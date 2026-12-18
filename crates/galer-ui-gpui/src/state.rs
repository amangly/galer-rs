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
}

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
    Stocks,
    Etfs,
    Crypto,
    Memecoins,
    Indices,
    Futures,
    Forex,
    Commodities,
    Economy,
}

impl SymbolClassTab {
    pub const ALL: [Self; 10] = [
        Self::All,
        Self::Stocks,
        Self::Etfs,
        Self::Crypto,
        Self::Memecoins,
        Self::Indices,
        Self::Futures,
        Self::Forex,
        Self::Commodities,
        Self::Economy,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Stocks => "Stocks",
            Self::Etfs => "ETFs",
            Self::Crypto => "Crypto",
            Self::Memecoins => "Memecoins",
            Self::Indices => "Indices",
            Self::Futures => "Futures",
            Self::Forex => "Forex",
            Self::Commodities => "Commodities",
            Self::Economy => "Economy",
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

/// Holds live text buffers for all editable GPUI inputs across panels & modals.
#[derive(Debug, Clone)]
pub struct InputStore {
    pub buffers: BTreeMap<InputTarget, String>,
}

impl Default for InputStore {
    fn default() -> Self {
        let mut buffers = BTreeMap::new();
        buffers.insert(InputTarget::OrderQty, "0.50".to_owned());
        buffers.insert(InputTarget::OrderLimitPrice, "".to_owned());
        buffers.insert(InputTarget::OrderStopLoss, "".to_owned());
        buffers.insert(InputTarget::OrderTakeProfit, "".to_owned());
        buffers.insert(InputTarget::AlertPrice, "".to_owned());
        buffers.insert(InputTarget::AlertMessage, "Price alert triggered".to_owned());
        buffers.insert(InputTarget::JournalNote, "".to_owned());
        buffers.insert(InputTarget::TemplateName, "My Setup".to_owned());
        buffers.insert(InputTarget::WorkspaceName, "Quant Desk".to_owned());
        Self { buffers }
    }
}

impl InputStore {
    pub fn get(&self, target: InputTarget) -> &str {
        self.buffers.get(&target).map_or("", String::as_str)
    }

    pub fn set(&mut self, target: InputTarget, value: impl Into<String>) {
        self.buffers.insert(target, value.into());
    }

    pub fn push_str(&mut self, target: InputTarget, s: &str) {
        self.buffers.entry(target).or_default().push_str(s);
    }

    pub fn pop_char(&mut self, target: InputTarget) {
        if let Some(buf) = self.buffers.get_mut(&target) {
            let _ = buf.pop();
        }
    }

    pub fn clear(&mut self, target: InputTarget) {
        self.buffers.insert(target, String::new());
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
}

impl Default for OrderTicketState {
    fn default() -> Self {
        Self {
            kind: OrderKind::Market,
            side_buy: true,
        }
    }
}
