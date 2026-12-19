//! Shared T3 Code & TradingAgents data contracts for dynamic provider capabilities,
//! per-instance settings, structured expandable tool traces, and chart snapshot artifacts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Tool category shown as an icon + quiet badge in T3 Code's expandable tool timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ToolCategory {
    #[default]
    MarketData,
    Compute,
    Charting,
    Indicator,
    PineScript,
    Alert,
    Execution,
    Agent,
    Control,
    Snapshot,
}

impl ToolCategory {
    pub const fn label(self) -> &'static str {
        match self {
            Self::MarketData => "Market",
            Self::Compute => "Compute",
            Self::Charting => "Chart",
            Self::Indicator => "Indicator",
            Self::PineScript => "Pine v6",
            Self::Alert => "Alert",
            Self::Execution => "Router",
            Self::Agent => "Agent",
            Self::Control => "Control",
            Self::Snapshot => "Snapshot",
        }
    }
}

/// Compact key-value metric chip rendered inline on a T3 tool-call card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolMetricBadge {
    pub label: String,
    pub value: String,
    /// Visual tone: `"neutral"` | `"positive"` | `"negative"` | `"warn"` | `"accent"`
    #[serde(default)]
    pub tone: String,
}

impl ToolMetricBadge {
    pub fn new(label: impl Into<String>, value: impl Into<String>, tone: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            tone: tone.into(),
        }
    }
}

/// Tabular preview inside an expanded tool-call card (matching TradingAgents `Preview`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPreviewTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Column indices right-aligned for numbers.
    #[serde(default)]
    pub right_align_cols: Vec<usize>,
    #[serde(default)]
    pub more_rows: Option<usize>,
}

/// Chart snapshot artifact captured when AI agents analyze the market or mark chart levels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartSnapshotArtifact {
    pub path: String,
    pub symbol: String,
    pub timeframe: String,
    pub width: u32,
    pub height: u32,
    pub visible_bars: usize,
    pub drawings_count: usize,
    pub indicators_count: usize,
    pub fnv1a_checksum: String,
    pub price_min: f64,
    pub price_max: f64,
    pub last_close: f64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub rendered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base64_png: Option<String>,
}

/// Environment variable configured per provider instance in T3 Provider Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderEnvVar {
    pub key: String,
    pub value: String,
    #[serde(default = "default_sensitive_true")]
    pub sensitive: bool,
}

fn default_sensitive_true() -> bool {
    true
}

/// Single option choice inside a T3 `ProviderOptionDescriptor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderOptionChoice {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub is_default: bool,
}

/// Capability-driven model option descriptor mirroring T3 Code's `ProviderOptionDescriptor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderOptionDescriptor {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    /// `"select"` or `"boolean"`
    pub kind: String,
    #[serde(default)]
    pub options: Vec<ProviderOptionChoice>,
    #[serde(default)]
    pub current_value: Option<String>,
    /// `"reasoning"` | `"mode"` | `None`
    #[serde(default)]
    pub role: Option<String>,
}

/// Structured multi-stage committee step emitted by `TradingAgents`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitteeStageTrace {
    pub stage_index: u8,
    pub stage_name: String,
    pub agent_role: String,
    pub status: String,
    pub evidence_ids: Vec<String>,
    pub summary: String,
    #[serde(default)]
    pub key_metrics: Vec<ToolMetricBadge>,
    #[serde(default)]
    pub output_json: Value,
}

/// One clickable `A` / `B` / `C` / `D` choice inside an interactive agent quiz card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatQuizOption {
    /// Short key badge (`"A"`, `"B"`, `"C"`, `"D"`).
    pub key: String,
    /// Concise action title shown in bold.
    pub label: String,
    /// Brief 1-line preview of what the agent will do.
    #[serde(default)]
    pub description: String,
    /// Concrete prompt automatically executed when the user clicks or types this option.
    pub action_prompt: String,
    /// Highlights this option as the AI's primary recommended decision (`AI Pick`).
    #[serde(default)]
    pub recommended: bool,
}

/// Calibrated empirical edge, regime, MTF alignment, and scaled-exit geometry attached to
/// AI Pick quiz cards (`ChatQuiz`) and Workflows Inbox cards (`WorkflowQuestion`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct QuantDecisionMeta {
    #[serde(default)]
    pub p_tp_pct: Option<f64>,
    #[serde(default)]
    pub p_tp_lower_90_pct: Option<f64>,
    #[serde(default)]
    pub effective_n: Option<f64>,
    #[serde(default)]
    pub ev_r: Option<f64>,
    #[serde(default)]
    pub ev_r_lower_90: Option<f64>,
    #[serde(default)]
    pub wfe_pct: Option<f64>,
    #[serde(default)]
    pub dsr: Option<f64>,
    #[serde(default)]
    pub regime: String,
    #[serde(default)]
    pub htf_alignment: String,
    /// `"PULLBACK_LIMIT"` | `"STOP_LIMIT"` | `"MARKET"` | `"WAIT"`
    #[serde(default)]
    pub entry_kind: String,
    #[serde(default)]
    pub entry_price: Option<f64>,
    #[serde(default)]
    pub stop_loss: Option<f64>,
    #[serde(default)]
    pub tp1_price: Option<f64>,
    #[serde(default)]
    pub be_ratchet_price: Option<f64>,
    #[serde(default)]
    pub tp2_price: Option<f64>,
    #[serde(default)]
    pub r_multiple: Option<f64>,
    #[serde(default)]
    pub max_hold_bars: Option<usize>,
    #[serde(default)]
    pub calendar_blackout: Option<String>,
    #[serde(default)]
    pub abstention_reasons: Vec<String>,
    #[serde(default)]
    pub gate_passed: bool,
    #[serde(default)]
    pub is_synthetic: bool,
}

/// Interactive `A / B / C / D` quick-choice quiz card rendered inside a chat turn when
/// intent is ambiguous or to offer one-click Buy / Sell / Alert next steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatQuiz {
    pub question: String,
    pub options: Vec<ChatQuizOption>,
    /// Key selected by the user (`"A"`..`"D"`), if already answered.
    #[serde(default)]
    pub selected_key: Option<String>,
    /// Optional calibrated walk-forward probability, regime, MTF & scaled-exit metadata.
    #[serde(default)]
    pub quant_meta: Option<QuantDecisionMeta>,
}
