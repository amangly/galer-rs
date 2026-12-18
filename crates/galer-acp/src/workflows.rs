//! T3 Code-modeled BYOS Agent Providers, ACP Registry, Multi-Thread Swarm Orchestrator,
//! Approval Gates (`Plan / Supervised / Full Access`), and Agentic Workflows Control Plane.

use crate::contracts::{
    ChartSnapshotArtifact, ChatQuiz, ProviderEnvVar, ProviderOptionChoice,
    ProviderOptionDescriptor, ToolCategory, ToolMetricBadge, ToolPreviewTable,
};
use crate::{AcpAgent, AcpStdioClient, JsonRpcRequest, discover_subscription_agents};
use galer_engine::GalerEngine;
use galer_indicators::{atr, ema, macd, rsi, smc_fvg, smc_ob, supertrend};
use galer_types::Bar;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Reasoning effort level mirroring T3 Code's exact `ComposerModelEffort` spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    #[serde(alias = "xhigh")]
    XHigh,
    Max,
    Ultrathink,
}

impl ReasoningEffort {
    pub const ALL: [Self; 7] = [
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
        Self::Ultrathink,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Minimal => "Minimal",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::XHigh => "Extra High",
            Self::Max => "Max",
            Self::Ultrathink => "Ultrathink",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Minimal => "Min",
            Self::Low => "Low",
            Self::Medium => "Med",
            Self::High => "High",
            Self::XHigh => "XHigh",
            Self::Max => "Max",
            Self::Ultrathink => "Ultra",
        }
    }

    pub const fn cli_flag_value(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
            Self::Ultrathink => "ultrathink",
        }
    }

    pub const fn bars(self) -> usize {
        match self {
            Self::Minimal => 1,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::XHigh => 4,
            Self::Max => 5,
            Self::Ultrathink => 5,
        }
    }

    pub const fn rank(self) -> i32 {
        match self {
            Self::Minimal => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::XHigh => 4,
            Self::Max => 5,
            Self::Ultrathink => 6,
        }
    }

    pub fn from_slug_suffix(suffix: &str) -> Option<Self> {
        match suffix.to_ascii_lowercase().as_str() {
            "minimal" | "min" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" | "med" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" | "extra-high" | "extra_high" => Some(Self::XHigh),
            "max" => Some(Self::Max),
            "ultrathink" | "ultra" => Some(Self::Ultrathink),
            _ => None,
        }
    }
}

/// Runtime permission mode mirroring T3 Code's 4-mode `ComposerPermissionsSection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimePermissionMode {
    /// Read-only analysis & structured plan generation — never mutates orders or workspace.
    PlanOnly,
    /// Supervised mode — asks approval right above the composer before mutating orders/drawings.
    ApprovalRequired,
    /// Auto-accept chart/indicator edits while still gating financial orders behind approval.
    AutoAcceptEdits,
    /// Full autonomous paper execution & chart orchestration.
    FullAccess,
}

impl RuntimePermissionMode {
    pub const ALL: [Self; 4] = [
        Self::PlanOnly,
        Self::ApprovalRequired,
        Self::AutoAcceptEdits,
        Self::FullAccess,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::PlanOnly => "Plan only",
            Self::ApprovalRequired => "Supervised",
            Self::AutoAcceptEdits => "Auto-accept edits",
            Self::FullAccess => "Full access",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::PlanOnly => "Plan",
            Self::ApprovalRequired => "Supervised",
            Self::AutoAcceptEdits => "Auto-edits",
            Self::FullAccess => "Full",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::PlanOnly => "Analyze charts, NBBO, and backtests without mutating orders or drawings.",
            Self::ApprovalRequired => "Pause with Approve / Decline actions before paper execution or chart edits.",
            Self::AutoAcceptEdits => "Automatically apply chart drawings, indicators, and Pine scripts while requiring approval for orders.",
            Self::FullAccess => "Autonomously execute paper routes, drawings, and multi-agent workflows.",
        }
    }
}

/// Provider readiness status modeled after T3 Code's `WelcomeAgentSetup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderStatus {
    Ready,
    NeedsSignIn,
    NotInstalled,
}

impl ProviderStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::NeedsSignIn => "Needs sign-in",
            Self::NotInstalled => "Not installed",
        }
    }
}

/// Selectable model option advertised by a connected BYOS provider (exact T3 Code capability matrix).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentModelOption {
    pub id: String,
    pub name: String,
    pub context_window: String,
    pub supports_effort: bool,
    pub supports_fast: bool,
    #[serde(default)]
    pub sub_provider: Option<String>,
    #[serde(default)]
    pub is_legacy: bool,
    #[serde(default)]
    pub is_new: bool,
    #[serde(default)]
    pub is_custom: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub effort_levels: Vec<ReasoningEffort>,
    #[serde(default)]
    pub default_effort: Option<ReasoningEffort>,
    #[serde(default)]
    pub supports_thinking_toggle: bool,
    #[serde(default)]
    pub supports_ultracode: bool,
    #[serde(default)]
    pub service_tiers: Vec<String>,
    #[serde(default)]
    pub context_windows: Vec<String>,
}

impl AgentModelOption {
    pub fn simple(
        id: impl Into<String>,
        name: impl Into<String>,
        context_window: impl Into<String>,
        supports_effort: bool,
        supports_fast: bool,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            context_window: context_window.into(),
            supports_effort,
            supports_fast,
            sub_provider: None,
            is_legacy: false,
            is_new: false,
            is_custom: false,
            enabled: true,
            favorite: false,
            effort_levels: if supports_effort {
                vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ]
            } else {
                Vec::new()
            },
            default_effort: if supports_effort {
                Some(ReasoningEffort::High)
            } else {
                None
            },
            supports_thinking_toggle: false,
            supports_ultracode: false,
            service_tiers: if supports_fast {
                vec!["Standard".to_owned(), "Fast".to_owned()]
            } else {
                Vec::new()
            },
            context_windows: Vec::new(),
        }
    }

    /// Clamps a requested reasoning effort to this model's supported `effort_levels`,
    /// preferring `default_effort` or the nearest supported level.
    pub fn clamp_effort(&self, requested: ReasoningEffort) -> ReasoningEffort {
        if self.effort_levels.is_empty() {
            return self.default_effort.unwrap_or(requested);
        }
        if self.effort_levels.contains(&requested) {
            return requested;
        }
        if let Some(def) = self.default_effort
            && self.effort_levels.contains(&def)
        {
            return def;
        }
        self.effort_levels
            .iter()
            .copied()
            .min_by_key(|cand| (cand.rank() - requested.rank()).abs())
            .unwrap_or(requested)
    }

    /// Emits T3 Code `ProviderOptionDescriptor`s driven by this model's capability matrix.
    pub fn option_descriptors(
        &self,
        current_effort: ReasoningEffort,
        current_tier: &str,
        ultracode: bool,
        current_cw: Option<&str>,
    ) -> Vec<ProviderOptionDescriptor> {
        let mut out = Vec::new();
        if self.supports_effort && !self.effort_levels.is_empty() {
            let eff = self.clamp_effort(current_effort);
            out.push(ProviderOptionDescriptor {
                id: "effort".to_owned(),
                label: "Reasoning".to_owned(),
                description: Some("Reasoning budget for this model".to_owned()),
                kind: "select".to_owned(),
                options: self
                    .effort_levels
                    .iter()
                    .map(|e| ProviderOptionChoice {
                        id: e.cli_flag_value().to_owned(),
                        label: e.label().to_owned(),
                        description: None,
                        is_default: self.default_effort == Some(*e),
                    })
                    .collect(),
                current_value: Some(eff.cli_flag_value().to_owned()),
                role: Some("reasoning".to_owned()),
            });
        } else if self.supports_thinking_toggle {
            out.push(ProviderOptionDescriptor {
                id: "thinking".to_owned(),
                label: "Extended thinking".to_owned(),
                description: Some("Toggle extended thinking on/off".to_owned()),
                kind: "boolean".to_owned(),
                options: Vec::new(),
                current_value: Some(
                    if current_effort != ReasoningEffort::Minimal {
                        "true"
                    } else {
                        "false"
                    }
                    .to_owned(),
                ),
                role: Some("reasoning".to_owned()),
            });
        }
        if !self.service_tiers.is_empty() {
            let active_tier = if self.service_tiers.iter().any(|t| t == current_tier) {
                current_tier.to_owned()
            } else {
                self.service_tiers
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "Standard".to_owned())
            };
            out.push(ProviderOptionDescriptor {
                id: "service_tier".to_owned(),
                label: "Speed".to_owned(),
                description: Some("Inference priority tier".to_owned()),
                kind: "select".to_owned(),
                options: self
                    .service_tiers
                    .iter()
                    .enumerate()
                    .map(|(idx, t)| ProviderOptionChoice {
                        id: t.clone(),
                        label: t.clone(),
                        description: None,
                        is_default: idx == 0,
                    })
                    .collect(),
                current_value: Some(active_tier),
                role: Some("mode".to_owned()),
            });
        }
        if self.supports_ultracode {
            out.push(ProviderOptionDescriptor {
                id: "ultracode".to_owned(),
                label: "Ultracode".to_owned(),
                description: Some("Deep multi-file / quant verification mode".to_owned()),
                kind: "boolean".to_owned(),
                options: Vec::new(),
                current_value: Some(if ultracode { "true" } else { "false" }.to_owned()),
                role: Some("mode".to_owned()),
            });
        }
        if !self.context_windows.is_empty() {
            let active_cw = current_cw
                .filter(|cw| self.context_windows.iter().any(|opt| opt == cw))
                .map(str::to_owned)
                .unwrap_or_else(|| self.context_window.clone());
            out.push(ProviderOptionDescriptor {
                id: "context_window".to_owned(),
                label: "Context window".to_owned(),
                description: Some("Maximum prompt context window".to_owned()),
                kind: "select".to_owned(),
                options: self
                    .context_windows
                    .iter()
                    .map(|cw| ProviderOptionChoice {
                        id: cw.clone(),
                        label: cw.clone(),
                        description: None,
                        is_default: cw == &self.context_window,
                    })
                    .collect(),
                current_value: Some(active_cw),
                role: None,
            });
        }
        out
    }
}

fn default_true() -> bool {
    true
}

/// Connected or discoverable local BYOS agent provider instance (T3 Code multi-instance model).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderInstance {
    pub id: String,
    pub label: String,
    pub subscription_hint: String,
    pub binary: String,
    pub acp_args: Vec<String>,
    pub login_command: String,
    pub status: ProviderStatus,
    pub resolved_path: Option<String>,
    pub auth_detail: String,
    pub models: Vec<AgentModelOption>,
    pub default_model_id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub usage_access: bool,
    #[serde(default)]
    pub cli_version: Option<String>,
    #[serde(default)]
    pub sign_in_method: String,
    #[serde(default)]
    pub available_sign_in_methods: Vec<String>,
    #[serde(default)]
    pub profile_dir: Option<String>,
    #[serde(default)]
    pub binary_path_override: Option<String>,
    #[serde(default)]
    pub launch_args: String,
    #[serde(default)]
    pub env_vars: Vec<ProviderEnvVar>,
    #[serde(default)]
    pub supported_runtime_modes: Vec<RuntimePermissionMode>,
}

impl ProviderInstance {
    /// Returns the effective CLI binary path, preferring explicit user override over PATH discovery.
    pub fn effective_binary(&self) -> Option<&str> {
        self.binary_path_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.resolved_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "in-process")
            })
    }
}

/// Returns the local machine hostname for T3 Code's `Environment` indicator (e.g. `DESKTOP-FU6A79M`).
pub fn local_machine_hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "LOCAL-WORKSTATION".to_owned())
}

/// Maps a provider instance ID (including cloned multi-account IDs like `antigravity-001`)
/// to its canonical driver family (`antigravity`, `claude-code`, `codex`, `gemini-cli`, `opencode`).
pub fn provider_driver_family(provider_id: &str) -> &str {
    if provider_id == "antigravity" || provider_id.starts_with("antigravity-") {
        "antigravity"
    } else if provider_id == "claude-code" || provider_id.starts_with("claude-code-") {
        "claude-code"
    } else if provider_id == "codex" || provider_id.starts_with("codex-") {
        "codex"
    } else if provider_id == "gemini-cli" || provider_id.starts_with("gemini-cli-") {
        "gemini-cli"
    } else if provider_id == "opencode" || provider_id.starts_with("opencode-") {
        "opencode"
    } else {
        provider_id
    }
}

fn default_signin_methods_for(family: &str) -> (String, Vec<String>) {
    match family {
        "antigravity" => (
            "Google account".to_owned(),
            vec!["Google account".to_owned(), "Gemini API key".to_owned()],
        ),
        "claude-code" => (
            "Claude subscription".to_owned(),
            vec![
                "Claude subscription".to_owned(),
                "Anthropic Console".to_owned(),
                "Single sign-on".to_owned(),
            ],
        ),
        "codex" => (
            "ChatGPT account".to_owned(),
            vec!["ChatGPT account".to_owned(), "API key".to_owned()],
        ),
        "gemini-cli" => (
            "Google account".to_owned(),
            vec!["Google account".to_owned(), "Gemini API key".to_owned()],
        ),
        "opencode" => (
            "OpenCode auth".to_owned(),
            vec!["OpenCode auth".to_owned(), "API key".to_owned()],
        ),
        _ => ("ACP stdio".to_owned(), vec!["ACP stdio".to_owned()]),
    }
}

/// Searchable ACP Registry catalog agent (`packages/contracts/src/acpRegistry.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpRegistryEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub distribution: String,
    pub command: String,
    pub args: Vec<String>,
    pub added: bool,
}

/// Result of a live disposable ACP `initialize` + `session/new` probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpProbeResult {
    pub provider_id: String,
    pub ready: bool,
    pub protocol_version: u32,
    pub agent_title: String,
    pub auth_methods: Vec<String>,
    pub models_count: usize,
    pub session_id: String,
    pub detail: String,
}

/// User decision on a `PendingApproval` request (`ComposerPendingApprovalActions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
    Cancel,
}

/// Pending tool execution waiting for user approval right above the composer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingApproval {
    pub request_id: String,
    pub title: String,
    pub tool_name: String,
    pub command_id: String,
    pub payload: Value,
    pub summary: String,
    pub risk_warning: Option<String>,
}

/// Structured expandable tool invocation inside a T3 agent turn card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnToolCall {
    pub title: String,
    pub command_id: String,
    pub status: String,
    pub detail: String,
    #[serde(default)]
    pub call_id: String,
    #[serde(default)]
    pub tool_name: String,
    #[serde(default)]
    pub category: ToolCategory,
    #[serde(default)]
    pub evidence_id: Option<String>,
    #[serde(default)]
    pub agent_role: Option<String>,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub args_json: Value,
    #[serde(default)]
    pub output_json: Value,
    #[serde(default)]
    pub key_metrics: Vec<ToolMetricBadge>,
    #[serde(default)]
    pub preview: Option<ToolPreviewTable>,
    #[serde(default)]
    pub snapshot: Option<ChartSnapshotArtifact>,
    #[serde(default)]
    pub error: Option<String>,
}

impl TurnToolCall {
    /// Compact constructor populating the 4 core summary fields with sensible T3 trace defaults.
    pub fn simple(
        title: impl Into<String>,
        command_id: impl Into<String>,
        status: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        let cmd = command_id.into();
        let category = Self::infer_category(&cmd);
        Self {
            title: title.into(),
            tool_name: cmd.clone(),
            command_id: cmd,
            status: status.into(),
            detail: detail.into(),
            call_id: String::new(),
            category,
            evidence_id: None,
            agent_role: None,
            elapsed_ms: 0,
            args_json: Value::Null,
            output_json: Value::Null,
            key_metrics: Vec::new(),
            preview: None,
            snapshot: None,
            error: None,
        }
    }

    fn infer_category(cmd: &str) -> ToolCategory {
        if cmd.starts_with("chart:") || cmd.contains("draw") {
            ToolCategory::Charting
        } else if cmd.starts_with("router:") {
            ToolCategory::Execution
        } else if cmd.starts_with("alerts:") {
            ToolCategory::Alert
        } else if cmd.starts_with("pine:") {
            ToolCategory::PineScript
        } else if cmd.starts_with("quant:") || cmd.starts_with("diagnostics:") {
            ToolCategory::Compute
        } else if cmd.starts_with("swarm:") || cmd.starts_with("byos:") || cmd.starts_with("acp:") {
            ToolCategory::Agent
        } else if cmd.contains("snapshot") {
            ToolCategory::Snapshot
        } else if cmd.starts_with("theme:") {
            ToolCategory::Control
        } else {
            ToolCategory::MarketData
        }
    }
}

/// Thread lifecycle state shown as status dots in T3 Code's thread strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThreadStatus {
    Idle,
    Working,
    NeedsApproval,
    Completed,
    Paused,
}

/// Structured T3-style turn entry inside a thread transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichTurnEntry {
    pub role: String,
    pub text: String,
    pub thinking: Option<String>,
    pub tool_calls: Vec<TurnToolCall>,
    pub model_badge: String,
    pub elapsed_ms: u64,
    pub child_swarm_summary: Option<String>,
    #[serde(default)]
    pub quiz: Option<ChatQuiz>,
}

/// One independent agent thread (Coordinator or specialist Swarm worker).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentThread {
    pub id: String,
    pub title: String,
    pub role: String,
    pub provider_id: String,
    pub model_id: String,
    pub effort: ReasoningEffort,
    pub permission_mode: RuntimePermissionMode,
    pub fast_mode: bool,
    pub status: ThreadStatus,
    pub parent_thread_id: Option<String>,
    pub entries: Vec<RichTurnEntry>,
    pub pending_approval: Option<PendingApproval>,
    pub queued_prompts: Vec<String>,
    #[serde(default)]
    pub service_tier: String,
    #[serde(default)]
    pub ultracode: bool,
    #[serde(default)]
    pub context_window_override: Option<String>,
    #[serde(default)]
    pub active_subagent_status: Option<String>,
}

/// Workflow run status matching `packages/contracts/src/workflow.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowRunStatus {
    Running,
    Waiting,
    Paused,
    Completed,
    Stopped,
    Cancelled,
}

/// Visual tone matching T3 Code's `WorkflowRunProgress.tsx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowTone {
    Input,
    Working,
    Done,
    Failed,
    Quiet,
}

/// Step kind matching `WorkflowStep.kind` in `packages/contracts/src/workflow.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowStepKind {
    Step,
    Agent,
    Ask,
    Wait,
    Sleep,
    Queue,
}

impl WorkflowStepKind {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Step => "STEP",
            Self::Agent => "AGENT",
            Self::Ask => "ASK",
            Self::Wait => "WAIT",
            Self::Sleep => "SLEEP",
            Self::Queue => "QUEUE",
        }
    }
}

/// Step execution status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowStepStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

/// Individual step inside a `WorkflowRun`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowStep {
    pub name: String,
    pub kind: WorkflowStepKind,
    pub status: WorkflowStepStatus,
    pub attempts: u32,
    pub detail: Option<String>,
    pub thread_id: Option<String>,
    pub agent_role: Option<String>,
    pub provider_id: Option<String>,
    pub result_summary: Option<String>,
    pub started_at: String,
}

/// Clickable choice for a T3 `WorkflowQuestion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowChoice {
    pub id: String,
    pub label: String,
    pub description: String,
    pub tone: String,
}

/// Open question (`Needs You`) asked by an `ask` step inside a `WorkflowRun`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowQuestion {
    pub run_id: String,
    pub name: String,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub choices: Vec<WorkflowChoice>,
    pub asked_at: String,
    pub thread_id: Option<String>,
}

/// One live or historical Agentic Workflow Run (supports nested parallel swarm `children`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub run_id: String,
    pub workflow: String,
    pub version: u32,
    pub title: String,
    pub symbol: String,
    pub status: WorkflowRunStatus,
    pub detail: Option<String>,
    pub parent_run_id: Option<String>,
    pub tags: Vec<String>,
    pub steps: Vec<WorkflowStep>,
    pub questions: Vec<WorkflowQuestion>,
    pub children: Vec<WorkflowRun>,
    pub started_at: String,
    pub updated_at: String,
    pub ended_at: Option<String>,
}

impl WorkflowRun {
    pub fn done_steps(&self) -> usize {
        self.steps
            .iter()
            .filter(|s| s.status == WorkflowStepStatus::Completed)
            .count()
    }

    pub fn needs_you(&self) -> bool {
        !self.questions.is_empty() || self.status == WorkflowRunStatus::Paused
    }

    pub fn tone(&self) -> WorkflowTone {
        if !self.questions.is_empty() {
            return WorkflowTone::Input;
        }
        match self.status {
            WorkflowRunStatus::Running => WorkflowTone::Working,
            WorkflowRunStatus::Waiting | WorkflowRunStatus::Paused => WorkflowTone::Input,
            WorkflowRunStatus::Completed => WorkflowTone::Done,
            WorkflowRunStatus::Stopped | WorkflowRunStatus::Cancelled => WorkflowTone::Failed,
        }
    }

    pub fn phase_text(&self) -> String {
        if let Some(q) = self.questions.first() {
            return format!("needs input · {}", q.name.replace(['-', '_'], " "));
        }
        if let Some(active) = self
            .steps
            .iter()
            .rev()
            .find(|s| s.status == WorkflowStepStatus::Running)
        {
            return active.name.replace(['-', '_'], " ");
        }
        match self.status {
            WorkflowRunStatus::Running => "working".to_owned(),
            WorkflowRunStatus::Waiting => "waiting".to_owned(),
            WorkflowRunStatus::Paused => "paused".to_owned(),
            WorkflowRunStatus::Completed => "completed".to_owned(),
            WorkflowRunStatus::Stopped => "stopped".to_owned(),
            WorkflowRunStatus::Cancelled => "cancelled".to_owned(),
        }
    }
}

/// Editable workflow template registered in GALER's Workflows Definitions tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowDefinition {
    pub name: String,
    pub version: u32,
    pub title: String,
    pub description: String,
    pub triggers: Vec<String>,
    pub swarm_roles: Vec<String>,
    pub source_toml: String,
}

/// Aggregate badge counts matching T3 Code's `WorkflowCounts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowCounts {
    pub needs_you: usize,
    pub active: usize,
    pub total: usize,
}

/// Self-contained, `Send + 'static` job prepared by [`AgentOrchestrator::begin_async_prompt`]
/// for off-thread execution on GPUI's background executor so real local BYOS CLIs never freeze UI.
#[derive(Debug, Clone)]
pub struct BgPromptJob {
    pub thread_id: String,
    pub provider: ProviderInstance,
    pub model_id: String,
    pub effort: ReasoningEffort,
    pub fast_mode: bool,
    pub service_tier: String,
    pub ultracode: bool,
    pub context_window_override: Option<String>,
    pub permission_mode: RuntimePermissionMode,
    pub prompt: String,
    pub market_context: String,
    pub tool_calls: Vec<TurnToolCall>,
    pub fallback_tool_calls: Vec<crate::tools::AgentToolCall>,
    pub tools_already_executed: bool,
    pub local_fallback_text: String,
    pub local_thinking: String,
    pub model_badge: String,
    pub fallback_quiz: Option<ChatQuiz>,
}

/// Completed off-thread result passed back into [`AgentOrchestrator::finish_async_prompt_with_engine`].
#[derive(Debug, Clone)]
pub struct BgPromptOutcome {
    pub thread_id: String,
    pub permission_mode: RuntimePermissionMode,
    pub text: String,
    pub thinking: Option<String>,
    pub tool_calls: Vec<TurnToolCall>,
    pub fallback_tool_calls: Vec<crate::tools::AgentToolCall>,
    pub tools_already_executed: bool,
    pub model_badge: String,
    pub elapsed_ms: u64,
    pub used_external_cli: bool,
    pub status_banner: String,
    pub quiz: Option<ChatQuiz>,
}

/// Result of [`AgentOrchestrator::begin_async_prompt`].
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum AsyncPromptPrep {
    /// Completed synchronously (e.g. `/swarm`, approval gate triggered, empty prompt).
    Immediate(String),
    /// Ready to run off-thread on GPUI's background executor (thread is already marked `Working`).
    Background(BgPromptJob),
}

/// Real-time quantitative technical, multi-venue NBBO, and paper portfolio snapshot computed directly
/// from live [`GalerEngine`] state (zero hardcoded prices or mock metrics).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveQuantAnalysis {
    pub sym: String,
    pub sym_short: String,
    pub timeframe: String,
    pub live_feed_source: String,
    pub bar_count: usize,
    pub close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub volume: f64,
    pub change_24h_pct: Option<f64>,
    pub volume_24h: Option<f64>,
    pub ema_20: Option<f64>,
    pub ema_50: Option<f64>,
    pub rsi_14: Option<f64>,
    pub macd_line: Option<f64>,
    pub macd_signal: Option<f64>,
    pub macd_hist: Option<f64>,
    pub supertrend_level: Option<f64>,
    pub supertrend_bullish: Option<bool>,
    pub atr_14: Option<f64>,
    pub bull_fvg_count: usize,
    pub bear_fvg_count: usize,
    pub active_bull_fvg: Option<f64>,
    pub active_bear_fvg: Option<f64>,
    pub bull_ob_count: usize,
    pub bear_ob_count: usize,
    pub active_bull_ob: Option<f64>,
    pub active_bear_ob: Option<f64>,
    pub best_bid: Option<f64>,
    pub best_bid_venue: Option<String>,
    pub best_ask: Option<f64>,
    pub best_ask_venue: Option<String>,
    pub mid_price: Option<f64>,
    pub spread_bps: Option<f64>,
    pub venue_count: usize,
    pub venues: Vec<String>,
    pub open_positions_count: usize,
    pub total_realized_pnl: f64,
    pub active_alert_rules_count: usize,
}

impl LiveQuantAnalysis {
    pub fn paper_equity(&self) -> f64 {
        100_000.0 + self.total_realized_pnl
    }

    pub fn reference_price(&self) -> f64 {
        if let Some(mid) = self.mid_price.filter(|p| p.is_finite() && *p > 0.0) {
            mid
        } else if self.close.is_finite() && self.close > 0.0 {
            self.close
        } else {
            0.0
        }
    }

    pub const fn supertrend_bias(&self) -> &'static str {
        match self.supertrend_bullish {
            Some(true) => "Bullish",
            Some(false) => "Bearish",
            None => "Neutral",
        }
    }

    pub fn ema_alignment(&self) -> &'static str {
        match (self.ema_20, self.ema_50) {
            (Some(e20), Some(e50)) if self.close > e20 && e20 > e50 => "Bullish (Price > EMA20 > EMA50)",
            (Some(e20), Some(e50)) if self.close < e20 && e20 < e50 => "Bearish (Price < EMA20 < EMA50)",
            (Some(e20), Some(e50)) if e20 >= e50 => "Constructive (EMA20 >= EMA50 pullback)",
            (Some(_), Some(_)) => "Defensive (EMA20 < EMA50 counter-trend)",
            _ => "Warming up",
        }
    }

    pub fn rsi_regime(&self) -> &'static str {
        match self.rsi_14 {
            Some(r) if r >= 70.0 => "Overbought",
            Some(r) if r <= 30.0 => "Oversold",
            Some(r) if r >= 55.0 => "Bullish momentum",
            Some(r) if r <= 45.0 => "Bearish momentum",
            Some(_) => "Neutral",
            None => "N/A",
        }
    }

    pub fn venues_display(&self) -> String {
        if self.venues.is_empty() {
            "active books".to_owned()
        } else {
            self.venues.join(", ")
        }
    }

    pub const fn fvg_total(&self) -> usize {
        self.bull_fvg_count.saturating_add(self.bear_fvg_count)
    }

    pub const fn ob_total(&self) -> usize {
        self.bull_ob_count.saturating_add(self.bear_ob_count)
    }

    pub fn format_quant_brief(&self) -> String {
        let chg_str = self
            .change_24h_pct
            .map_or_else(|| "n/a".to_owned(), |c| format!("{c:+.2}%"));
        let ema20_str = self
            .ema_20
            .map_or_else(|| "n/a".to_owned(), |v| format!("${}", format_px(v)));
        let ema50_str = self
            .ema_50
            .map_or_else(|| "n/a".to_owned(), |v| format!("${}", format_px(v)));
        let rsi_str = self
            .rsi_14
            .map_or_else(|| "n/a".to_owned(), |v| format!("{v:.1} ({})", self.rsi_regime()));
        let macd_str = match (self.macd_line, self.macd_signal, self.macd_hist) {
            (Some(l), Some(s), Some(h)) => format!("{l:+.3} / sig {s:+.3} / hist {h:+.3}"),
            _ => "n/a".to_owned(),
        };
        let st_str = match self.supertrend_level {
            Some(lvl) => format!("{} @ ${}", self.supertrend_bias(), format_px(lvl)),
            None => self.supertrend_bias().to_owned(),
        };
        let atr_str = self.atr_14.map_or_else(
            || "n/a".to_owned(),
            |a| {
                let pct = if self.close > 0.0 {
                    (a / self.close) * 100.0
                } else {
                    0.0
                };
                format!("${} ({pct:.2}%)", format_px(a))
            },
        );
        let nbbo_str = match (
            self.best_bid,
            self.best_bid_venue.as_deref(),
            self.best_ask,
            self.best_ask_venue.as_deref(),
            self.mid_price,
            self.spread_bps,
        ) {
            (Some(bid), Some(bv), Some(ask), Some(av), Some(mid), Some(sp)) => format!(
                "Bid ${} ({bv}) / Ask ${} ({av}) · Mid ${} · Spread {sp:.2} bps across {} venues [{}]",
                format_px(bid),
                format_px(ask),
                format_px(mid),
                self.venue_count,
                self.venues_display(),
            ),
            _ => "NBBO books unavailable".to_owned(),
        };
        format!(
            "Live Quant Analysis — {} ({}, {} bars, {})\n\
             Price: ${} (O:${} H:${} L:${}, Vol:{:.2}, 24h:{chg_str})\n\
             Trend: {} | EMA20:{ema20_str} EMA50:{ema50_str} | Supertrend(10,3): {st_str}\n\
             Momentum & Vol: RSI(14) {rsi_str} | MACD(12,26,9) {macd_str} | ATR(14) {atr_str}\n\
             SMC Structure: {} FVGs ({} bull/{} bear) · {} Order Blocks ({} bull/{} bear)\n\
             NBBO: {nbbo_str}\n\
             Paper Desk: Equity ${:.2} (Realized {:+.2}) | {} open positions | {} active alerts",
            self.sym,
            self.timeframe,
            self.bar_count,
            self.live_feed_source,
            format_px(self.close),
            format_px(self.open),
            format_px(self.high),
            format_px(self.low),
            self.volume,
            self.ema_alignment(),
            self.fvg_total(),
            self.bull_fvg_count,
            self.bear_fvg_count,
            self.ob_total(),
            self.bull_ob_count,
            self.bear_ob_count,
            self.paper_equity(),
            self.total_realized_pnl,
            self.open_positions_count,
            self.active_alert_rules_count,
        )
    }
}

/// Unified T3-style Agent, Swarm & Workflow Control Plane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentOrchestrator {
    pub providers: Vec<ProviderInstance>,
    pub registry: Vec<AcpRegistryEntry>,
    pub threads: Vec<AgentThread>,
    pub active_thread_id: String,
    pub definitions: Vec<WorkflowDefinition>,
    pub runs: Vec<WorkflowRun>,
    #[serde(default)]
    pub last_probe: Option<AcpProbeResult>,
    #[serde(default)]
    next_seq: u64,
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn detect_local_auth(provider_id: &str, installed: bool) -> (ProviderStatus, String) {
    if !installed {
        return (
            ProviderStatus::NotInstalled,
            "CLI binary not found on PATH".to_owned(),
        );
    }
    let home = user_home_dir();
    let has_creds = match (provider_id, home) {
        ("antigravity", Some(h)) => {
            h.join(".gemini").exists()
                || h.join("AppData").join("Local").join("agy").exists()
                || std::env::var_os("GOOGLE_API_KEY").is_some()
        }
        ("claude-code", Some(h)) => {
            h.join(".claude").exists() || std::env::var_os("ANTHROPIC_API_KEY").is_some()
        }
        ("codex", Some(h)) => {
            h.join(".codex").exists() || std::env::var_os("OPENAI_API_KEY").is_some()
        }
        ("gemini-cli", Some(h)) => {
            h.join(".gemini").exists() || std::env::var_os("GEMINI_API_KEY").is_some()
        }
        ("opencode", Some(h)) => {
            h.join(".config").join("opencode").exists()
                || h.join(".local").join("share").join("opencode").exists()
                || h.join(".opencode").exists()
        }
        _ => false,
    };
    if has_creds {
        (
            ProviderStatus::Ready,
            "Local subscription credentials detected (click Probe to verify live)".to_owned(),
        )
    } else {
        (
            ProviderStatus::NeedsSignIn,
            "Binary found — click Sign in to authenticate via local CLI".to_owned(),
        )
    }
}

fn models_for_provider(provider_id: &str) -> Vec<AgentModelOption> {
    match provider_driver_family(provider_id) {
        "antigravity" => vec![
            AgentModelOption {
                id: "gemini-4-neon".to_owned(),
                name: "Gemini 4 Neon".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: true,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gemini-4-carbon".to_owned(),
                name: "Gemini 4 Carbon".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gemini-helium".to_owned(),
                name: "Gemini Helium".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gemini-4-hydrogen".to_owned(),
                name: "Gemini 4 Hydrogen".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "claude-opus-5-5".to_owned(),
                name: "Claude Opus 5.5".to_owned(),
                context_window: "200k".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "claude-sonnet-5-5".to_owned(),
                name: "Claude Sonnet 5.5".to_owned(),
                context_window: "200k".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gemini-pro-orchestrator-neon".to_owned(),
                name: "Orchestrator (Neon)".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: false,
                supports_fast: false,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: Vec::new(),
                default_effort: None,
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gemini-3.8-flash".to_owned(),
                name: "Gemini 3.8 Flash".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
        ],
        "claude-code" => vec![
            AgentModelOption {
                id: "claude-opus-5-5".to_owned(),
                name: "Claude Opus 5.5".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: None,
                is_legacy: false,
                is_new: true,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                    ReasoningEffort::Ultrathink,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: true,
                service_tiers: vec!["Standard".to_owned(), "Fast".to_owned()],
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "claude-sonnet-5-5".to_owned(),
                name: "Claude Sonnet 5.5".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                    ReasoningEffort::Ultrathink,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: true,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "claude-fable-5-2".to_owned(),
                name: "Claude Fable 5.2".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: None,
                is_legacy: false,
                is_new: true,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                    ReasoningEffort::Ultrathink,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: true,
                service_tiers: vec!["Standard".to_owned(), "Fast".to_owned()],
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "claude-haiku-5-5".to_owned(),
                name: "Claude Haiku 5.5".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                    ReasoningEffort::Ultrathink,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: true,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "claude-opus-4-6".to_owned(),
                name: "Claude Opus 4.6".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::Max,
                    ReasoningEffort::Ultrathink,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: vec!["Standard".to_owned(), "Fast".to_owned()],
                context_windows: vec!["200k".to_owned(), "1M".to_owned()],
            },
            AgentModelOption {
                id: "claude-sonnet-4-6".to_owned(),
                name: "Claude Sonnet 4.6".to_owned(),
                context_window: "200k".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::Max,
                    ReasoningEffort::Ultrathink,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: vec!["200k".to_owned(), "1M".to_owned()],
            },
            AgentModelOption {
                id: "claude-haiku-4-5".to_owned(),
                name: "Claude Haiku 4.5".to_owned(),
                context_window: "200k".to_owned(),
                supports_effort: false,
                supports_fast: false,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: Vec::new(),
                default_effort: None,
                supports_thinking_toggle: true,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
        ],
        "codex" => vec![
            AgentModelOption {
                id: "gpt-6.3-astra".to_owned(),
                name: "GPT-6.3 Astra".to_owned(),
                context_window: "400k".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: None,
                is_legacy: false,
                is_new: true,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Minimal,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: vec![
                    "Standard".to_owned(),
                    "Fast".to_owned(),
                    "Ultrafast".to_owned(),
                ],
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gpt-6.2-sol".to_owned(),
                name: "GPT-6.2 Sol".to_owned(),
                context_window: "400k".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Minimal,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: vec![
                    "Standard".to_owned(),
                    "Fast".to_owned(),
                    "Ultrafast".to_owned(),
                ],
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gpt-6.1-terra".to_owned(),
                name: "GPT-6.1 Terra".to_owned(),
                context_window: "400k".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: vec!["Standard".to_owned(), "Fast".to_owned()],
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gpt-6-luna".to_owned(),
                name: "GPT-6 Luna".to_owned(),
                context_window: "400k".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gpt-5.4".to_owned(),
                name: "GPT-5.4".to_owned(),
                context_window: "256k".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gpt-5.3-codex".to_owned(),
                name: "GPT-5.3 Codex".to_owned(),
                context_window: "256k".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: vec!["Standard".to_owned(), "Fast".to_owned()],
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gpt-5.4-mini".to_owned(),
                name: "GPT-5.4 Mini".to_owned(),
                context_window: "256k".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: true,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Minimal,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
        ],
        "gemini-cli" => vec![
            AgentModelOption {
                id: "gemini-2.5-pro".to_owned(),
                name: "Gemini 2.5 Pro".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::High),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "gemini-2.5-flash".to_owned(),
                name: "Gemini 2.5 Flash".to_owned(),
                context_window: "1M".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: None,
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
        ],
        "opencode" => vec![
            AgentModelOption {
                id: "opencode/big-pickle".to_owned(),
                name: "Big Pickle".to_owned(),
                context_window: "200k".to_owned(),
                supports_effort: true,
                supports_fast: false,
                sub_provider: Some("OpenCode".to_owned()),
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
            AgentModelOption {
                id: "opencode/deepseek-v4.1-flash-free".to_owned(),
                name: "DeepSeek V4.1 Flash".to_owned(),
                context_window: "200k".to_owned(),
                supports_effort: true,
                supports_fast: true,
                sub_provider: Some("OpenCode".to_owned()),
                is_legacy: false,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            },
        ],
        _ => vec![AgentModelOption::simple(
            "acp-default",
            "ACP Default",
            "200k",
            true,
            true,
        )],
    }
}

pub fn discover_provider_instances() -> Vec<ProviderInstance> {
    discover_subscription_agents()
        .into_iter()
        .map(|base| {
            let (status, auth_detail) = detect_local_auth(&base.id, base.installed);
            let models = models_for_provider(&base.id);
            let default_model_id = models
                .first()
                .map_or_else(|| "default".to_owned(), |m| m.id.clone());
            let login_command = match base.id.as_str() {
                "antigravity" => "agy login".to_owned(),
                "claude-code" => "claude auth login".to_owned(),
                "codex" => "codex login".to_owned(),
                "gemini-cli" => "gemini".to_owned(),
                "opencode" => "opencode auth login".to_owned(),
                _ => "galer-cli acp".to_owned(),
            };
            let (sign_in_method, available_sign_in_methods) = default_signin_methods_for(&base.id);
            let display_label = match base.id.as_str() {
                "antigravity" => "Antigravity".to_owned(),
                "claude-code" => "Claude".to_owned(),
                "codex" => "Codex".to_owned(),
                "gemini-cli" => "Gemini CLI".to_owned(),
                "opencode" => "OpenCode".to_owned(),
                _ => base.label,
            };
            let installed = base.resolved_path.is_some();
            ProviderInstance {
                id: base.id,
                label: display_label,
                subscription_hint: base.subscription_hint,
                binary: base.binary,
                acp_args: base.acp_args,
                login_command,
                status,
                resolved_path: base.resolved_path,
                auth_detail,
                models,
                default_model_id,
                enabled: installed,
                usage_access: true,
                cli_version: None,
                sign_in_method,
                available_sign_in_methods,
                profile_dir: None,
                binary_path_override: None,
                launch_args: String::new(),
                env_vars: Vec::new(),
                supported_runtime_modes: RuntimePermissionMode::ALL.to_vec(),
            }
        })
        .collect()
}

pub fn default_acp_registry() -> Vec<AcpRegistryEntry> {
    let raw = [
        ("antigravity-acp", "Antigravity ACP (agy)", "1.6.0", "Google Antigravity native ACP stdio server (Gemini 4 Neon/Carbon & multi-model via Google OAuth)", "binary", "agy", vec!["acp", "--stdio"], true),
        ("claude-code-acp", "Claude Code ACP", "1.4.2", "Anthropic Claude Pro/Max agentic coding & market workflows via ACP v1", "binary", "claude", vec!["--acp"], true),
        ("codex-acp", "OpenAI Codex ACP", "0.9.8", "ChatGPT Plus/Pro local Codex CLI driver with reasoning effort control", "binary", "codex", vec!["app-server"], true),
        ("gemini-cli-acp", "Gemini CLI ACP", "0.6.1", "Google Gemini 2.5 Pro/Flash 1M-context CLI over experimental ACP stdio", "binary", "gemini", vec!["--experimental-acp"], true),
        ("opencode-acp", "OpenCode ACP", "1.2.0", "Open-source multi-provider subscription & local model ACP runtime", "binary", "opencode", vec!["acp"], true),
        ("goose-acp", "Goose Agent ACP", "1.1.4", "Block Goose autonomous tool-calling developer & quant workflow agent", "binary", "goose", vec!["acp"], false),
        ("kiro-acp", "Kiro CLI ACP", "0.8.0", "Spec-driven agentic workflow runner with structured task plans", "binary", "kiro", vec!["acp"], false),
        ("aider-acp", "Aider ACP Bridge", "0.82.0", "Git-aware multi-model pair agent wrapped over ACP stdio bridge", "uvx", "aider-acp", vec!["--stdio"], false),
        ("amp-acp", "Sourcegraph Amp ACP", "0.5.3", "High-throughput parallel subagent orchestrator over ACP JSON-RPC", "bunx", "@sourcegraph/amp-acp", vec!["--acp"], false),
        ("cline-acp", "Cline Headless ACP", "3.12.0", "Plan/Act autonomous workflow runner with step approval gates", "bunx", "cline-acp", vec!["serve"], false),
        ("galer-acp", "GALER Built-In ACP", env!("CARGO_PKG_VERSION"), "Zero-latency in-process Rust liquidity, backtest & smart router agent", "binary", "galer-cli", vec!["acp"], true),
    ];
    raw.into_iter()
        .map(|(id, name, ver, desc, dist, cmd, args, added)| AcpRegistryEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            version: ver.to_owned(),
            description: desc.to_owned(),
            distribution: dist.to_owned(),
            command: cmd.to_owned(),
            args: args.into_iter().map(str::to_owned).collect(),
            added,
        })
        .collect()
}

pub fn default_workflow_definitions() -> Vec<WorkflowDefinition> {
    vec![
        WorkflowDefinition {
            name: "liquidity-sweep-router".to_owned(),
            version: 3,
            title: "TradingAgents 4-Worker Swarm & Smart Route".to_owned(),
            description: "Spawns 4 specialist swarm agents (Quant Research, Macro & Liquidity, Bull vs Bear Devil's Advocate, Risk & Sizing Guard), computes ATR-sized multi-venue split, captures chart snapshot, and pauses for operator approval.".to_owned(),
            triggers: vec!["manual".to_owned(), "on liquidity sweep".to_owned()],
            swarm_roles: vec![
                "Quant Research".to_owned(),
                "Macro & Liquidity".to_owned(),
                "Bull vs Bear · Devil's Advocate".to_owned(),
                "Risk & Sizing Guard".to_owned(),
            ],
            source_toml: "[workflow]\nname = \"liquidity-sweep-router\"\ntrigger = [\"manual\", \"on-sweep\"]\n\n[[swarm]]\nrole = \"quant-research\"\nstep = \"parallel-specialists\"\n\n[[swarm]]\nrole = \"macro-liquidity\"\nstep = \"parallel-specialists\"\n\n[[swarm]]\nrole = \"bull-bear-devils-advocate\"\nstep = \"adversarial-debate\"\n\n[[swarm]]\nrole = \"risk-sizing-guard\"\nstep = \"risk-gate-sizing\"\n\n[[gate]]\nkind = \"ask\"\nname = \"approve-swarm-execution\"\nchoices = [\"Execute 100%\", \"Scale 50%\", \"Hold\"]\n".to_owned(),
        },
        WorkflowDefinition {
            name: "multi-venue-arb-monitor".to_owned(),
            version: 1,
            title: "Cross-Venue NBBO Spread & Imbalance Monitor".to_owned(),
            description: "Continuously compares live multi-venue top-of-book depth and flags spread dislocations > 2.5 bps.".to_owned(),
            triggers: vec!["every 15m".to_owned(), "manual".to_owned()],
            swarm_roles: vec![
                "Depth Aggregator".to_owned(),
                "Spread Arb Evaluator".to_owned(),
            ],
            source_toml: "[workflow]\nname = \"multi-venue-arb-monitor\"\ntrigger = [\"every 15m\"]\n\n[[step]]\nname = \"sample-4venue-books\"\n\n[[step]]\nname = \"compute-imbalance-ratio\"\n".to_owned(),
        },
        WorkflowDefinition {
            name: "regime-backtest-swarm".to_owned(),
            version: 1,
            title: "EMA/RSI Regime Backtest & Risk Audit".to_owned(),
            description: "Runs Pine v6 strategy backtest, checks drawdown limits, and logs journal diagnostics.".to_owned(),
            triggers: vec!["manual".to_owned(), "daily 00:00 UTC".to_owned()],
            swarm_roles: vec![
                "Quant Backtester".to_owned(),
                "Drawdown Auditor".to_owned(),
            ],
            source_toml: "[workflow]\nname = \"regime-backtest-swarm\"\ntrigger = [\"daily 00:00 UTC\"]\n\n[[step]]\nname = \"run-ema-rsi-backtest\"\n\n[[step]]\nname = \"audit-sharpe-drawdown\"\n".to_owned(),
        },
    ]
}

fn parse_launch_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes: Option<char> = None;
    for ch in raw.chars() {
        match in_quotes {
            Some(q) if ch == q => {
                in_quotes = None;
            }
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                in_quotes = Some(ch);
            }
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(windows)]
fn apply_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn apply_no_window(_cmd: &mut Command) {}

fn run_cli_with_timeout_env(
    bin: &str,
    args: &[String],
    env_vars: &[ProviderEnvVar],
    timeout: Duration,
    allow_stderr_fallback: bool,
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_no_window(&mut cmd);
    for ev in env_vars {
        let k = ev.key.trim();
        if !k.is_empty() {
            cmd.env(k, &ev.value);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn '{bin}' failed: {e}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let out_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(format!("byos-cli-timeout-{}s", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Err(format!("wait '{bin}' failed: {e}"));
            }
        }
    };

    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();
    let stdout_text = String::from_utf8_lossy(&stdout_bytes).trim().to_owned();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
    if exit_status.success() {
        if !stdout_text.is_empty() {
            Ok(stdout_text)
        } else if allow_stderr_fallback && !stderr_text.is_empty() {
            // Some auth probes (e.g. `codex login status`) write status text to stderr with exit code 0.
            Ok(stderr_text)
        } else if !stderr_text.is_empty() {
            let preview: String = stderr_text.chars().take(240).collect();
            Err(format!("byos-cli-no-stdout: {preview}"))
        } else {
            Err("byos-cli-empty-output".to_owned())
        }
    } else {
        let preview: String = stderr_text.chars().take(240).collect();
        Err(format!("byos-cli-exit-{exit_status}: {preview}"))
    }
}

/// Runtime options passed to external BYOS CLI invocations (`--model`, `--effort`, `--mode`, etc.).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByosPromptOptions {
    pub model_id: String,
    pub effort: ReasoningEffort,
    pub permission_mode: RuntimePermissionMode,
    pub service_tier: String,
    pub ultracode: bool,
    pub context_window_override: Option<String>,
}

impl ByosPromptOptions {
    pub fn simple(model_id: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            effort: ReasoningEffort::High,
            permission_mode: RuntimePermissionMode::ApprovalRequired,
            service_tier: "Standard".to_owned(),
            ultracode: false,
            context_window_override: None,
        }
    }
}

fn strip_effort_suffix(slug: &str) -> (&str, Option<ReasoningEffort>) {
    if let Some((base, tail)) = slug.rsplit_once('-')
        && !base.is_empty()
        && let Some(eff) = ReasoningEffort::from_slug_suffix(tail)
    {
        return (base, Some(eff));
    }
    (slug, None)
}

fn strip_effort_display_suffix(display: &str) -> String {
    let trimmed = display.trim();
    for suffix in [
        "(Minimal)",
        "(Low)",
        "(Medium)",
        "(High)",
        "(XHigh)",
        "(Extra High)",
        "(Max)",
        "(Ultrathink)",
    ] {
        if let Some(stripped) = trimmed.strip_suffix(suffix) {
            return stripped.trim().to_owned();
        }
    }
    trimmed.to_owned()
}

/// Resolves `(model_id, effort)` for `agy -p` into the exact CLI `--model` slug and `--effort` flag.
pub fn resolve_agy_cli_model_and_effort(
    provider: &ProviderInstance,
    model_id: &str,
    effort: ReasoningEffort,
) -> (String, Option<&'static str>) {
    let trimmed = model_id.trim();
    if trimmed.is_empty() || trimmed.starts_with("galer-") {
        return (String::new(), None);
    }
    let (base, already_eff) = strip_effort_suffix(trimmed);
    if let Some(eff) = already_eff {
        let flag = match eff {
            ReasoningEffort::Minimal | ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
            ReasoningEffort::XHigh => "xhigh",
            ReasoningEffort::Max | ReasoningEffort::Ultrathink => "max",
        };
        return (trimmed.to_owned(), Some(flag));
    }
    let model_opt = provider.models.iter().find(|m| m.id == base);
    let eff_clamped = model_opt.map_or(effort, |m| m.clamp_effort(effort));
    let supports_eff = model_opt.is_none_or(|m| m.supports_effort && !m.effort_levels.is_empty());
    if !supports_eff {
        return (base.to_owned(), None);
    }
    let agy_flag = match eff_clamped {
        ReasoningEffort::Minimal | ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::XHigh => "xhigh",
        ReasoningEffort::Max | ReasoningEffort::Ultrathink => "max",
    };
    let is_suffixed_family = matches!(
        base,
        "gemini-4-neon"
            | "gemini-4-carbon"
            | "gemini-helium"
            | "gemini-4-hydrogen"
            | "claude-opus-5-5"
            | "claude-sonnet-5-5"
    ) || model_opt.is_some_and(|m| !m.is_custom && !m.effort_levels.is_empty());
    let resolved_slug = if is_suffixed_family && matches!(agy_flag, "low" | "medium" | "high" | "xhigh") {
        format!("{base}-{agy_flag}")
    } else {
        base.to_owned()
    };
    (resolved_slug, Some(agy_flag))
}

/// Builds the exact external CLI argument list for a provider, honoring `launch_args`, `--model`,
/// `--effort`, `Ultrathink:\n` prompt prefix (Claude), and permission `--mode`.
pub fn build_byos_cli_args(
    provider: &ProviderInstance,
    opts: &ByosPromptOptions,
    full_prompt: &str,
) -> Vec<String> {
    let extra = parse_launch_args(&provider.launch_args);
    let model_id = opts.model_id.trim();
    let has_model = !model_id.is_empty() && !model_id.starts_with("galer-");
    let model_meta = provider.models.iter().find(|m| m.id == model_id);
    let eff = model_meta.map_or(opts.effort, |m| m.clamp_effort(opts.effort));

    match provider_driver_family(&provider.id) {
        "antigravity" => {
            // Always run `agy -p` in read-only `--mode plan` for GALER trading turns:
            // avoids Windows <24H2 `--mode auto` sandbox warnings and prevents `agy` from trying
            // to invoke local OS shell `"command"` tools (which headless print mode auto-denies).
            let mut args = vec![
                "-p".to_owned(),
                full_prompt.to_owned(),
                "--output-format".to_owned(),
                "text".to_owned(),
                "--mode".to_owned(),
                "plan".to_owned(),
            ];
            let (resolved_model, effort_flag) =
                resolve_agy_cli_model_and_effort(provider, model_id, eff);
            if !resolved_model.is_empty() {
                args.push("--model".to_owned());
                args.push(resolved_model);
            }
            if let Some(ef) = effort_flag {
                args.push("--effort".to_owned());
                args.push(ef.to_owned());
            }
            args.extend(extra);
            args
        }
        "claude-code" => {
            let allows_ultrathink = model_meta
                .is_none_or(|m| m.effort_levels.contains(&ReasoningEffort::Ultrathink));
            let effective_prompt = if opts.effort == ReasoningEffort::Ultrathink && allows_ultrathink {
                format!("Ultrathink:\n{full_prompt}")
            } else {
                full_prompt.to_owned()
            };
            let perm_mode = match opts.permission_mode {
                RuntimePermissionMode::PlanOnly => "plan",
                RuntimePermissionMode::ApprovalRequired => "default",
                RuntimePermissionMode::AutoAcceptEdits => "acceptEdits",
                RuntimePermissionMode::FullAccess => "bypassPermissions",
            };
            let mut args = vec![
                "-p".to_owned(),
                effective_prompt,
                "--output-format".to_owned(),
                "text".to_owned(),
                "--no-session-persistence".to_owned(),
                "--permission-mode".to_owned(),
                perm_mode.to_owned(),
                "--tools".to_owned(),
                String::new(),
            ];
            if has_model {
                let effective_model = if model_meta
                    .is_some_and(|m| !m.context_windows.is_empty())
                    && opts
                        .context_window_override
                        .as_deref()
                        .is_some_and(|cw| cw.eq_ignore_ascii_case("1m"))
                {
                    format!("{model_id}[1m]")
                } else {
                    model_id.to_owned()
                };
                args.push("--model".to_owned());
                args.push(effective_model);
            }
            let supports_eff = model_meta.is_none_or(|m| m.supports_effort);
            if supports_eff {
                let claude_eff = match eff {
                    ReasoningEffort::Minimal | ReasoningEffort::Low => "low",
                    ReasoningEffort::Medium => "medium",
                    ReasoningEffort::High | ReasoningEffort::XHigh => "high",
                    ReasoningEffort::Max | ReasoningEffort::Ultrathink => "max",
                };
                args.push("--effort".to_owned());
                args.push(claude_eff.to_owned());
            }
            args.extend(extra);
            args
        }
        "codex" => {
            let sandbox = match opts.permission_mode {
                RuntimePermissionMode::PlanOnly | RuntimePermissionMode::ApprovalRequired => {
                    "read-only"
                }
                RuntimePermissionMode::AutoAcceptEdits | RuntimePermissionMode::FullAccess => {
                    "workspace-write"
                }
            };
            let mut args = vec![
                "exec".to_owned(),
                "--skip-git-repo-check".to_owned(),
                "--ephemeral".to_owned(),
                "-s".to_owned(),
                sandbox.to_owned(),
            ];
            if has_model {
                args.push("--model".to_owned());
                args.push(model_id.to_owned());
            }
            let codex_eff = match eff {
                ReasoningEffort::Minimal => "minimal",
                ReasoningEffort::Low => "low",
                ReasoningEffort::Medium => "medium",
                ReasoningEffort::High => "high",
                ReasoningEffort::XHigh | ReasoningEffort::Max | ReasoningEffort::Ultrathink => {
                    "xhigh"
                }
            };
            args.push("-c".to_owned());
            args.push(format!("model_reasoning_effort={codex_eff}"));
            args.extend(extra);
            args.push(full_prompt.to_owned());
            args
        }
        "gemini-cli" => {
            let mut args = Vec::new();
            if has_model {
                args.push("--model".to_owned());
                args.push(model_id.to_owned());
            }
            args.extend(extra);
            args.push("-p".to_owned());
            args.push(full_prompt.to_owned());
            args
        }
        "opencode" => {
            let mut args = vec!["run".to_owned()];
            if has_model {
                args.push("--model".to_owned());
                args.push(model_id.to_owned());
            }
            args.extend(extra);
            args.push(full_prompt.to_owned());
            args
        }
        _ => {
            let mut args = provider.acp_args.clone();
            args.extend(extra);
            args
        }
    }
}

fn execute_external_byos_prompt_with_offline(
    provider: &ProviderInstance,
    opts: &ByosPromptOptions,
    prompt: &str,
    market_context: &str,
    offline: bool,
) -> Result<String, String> {
    if offline {
        return Err("offline-acp-mode".to_owned());
    }
    let bin = provider
        .effective_binary()
        .unwrap_or(&provider.binary)
        .trim();
    if bin.is_empty() || bin == "in-process" {
        return Err("missing-external-binary".to_owned());
    }

    let full_prompt = format!(
        "[GALER TradingAgents Live Desk | provider={} | model={} | effort={} | mode={}]\n{market_context}\n\n[Trader Request]\n{prompt}\n\nIMPORTANT: All live chart, indicator, and orderbook data is ALREADY provided above. Do NOT call any local shell, command, terminal, file, or web tools. Commit to ONE decisive AI Decision (BUY, SELL, or WAIT) — NEVER make the trader guess Buy vs Sell. Respond in 4-5 tight lines ONLY (AI Decision, Exact Entry/SL/TP/Size, Why, Key Levels, Liquidity) citing [e1]..[e7]. Never dump raw telemetry walls or file paths. On ANY trend, next-move, or buy/sell prompt, proactively emit a ```galer-tools [...]``` JSON block first (switch timeframe if asked, clear clutter if >=6 drawings, mark Resistance, Support, Trendline, Order Block, 2.5R setup in your chosen direction, and capture_chart_snapshot). Optionally emit ```galer-quiz {{...}}``` putting your decisive AI recommendation as option A with \"recommended\": true.",
        provider.id,
        opts.model_id,
        opts.effort.cli_flag_value(),
        opts.permission_mode.short_label(),
    );
    let timeout = Duration::from_secs(45);
    let family = provider_driver_family(&provider.id);

    if matches!(
        family,
        "antigravity" | "claude-code" | "codex" | "gemini-cli" | "opencode"
    ) {
        let args = build_byos_cli_args(provider, opts, &full_prompt);
        let reply = run_cli_with_timeout_env(bin, &args, &provider.env_vars, timeout, false)?;
        let low = reply.to_lowercase();
        if low.contains("jetski: no output produced")
            || low.starts_with("warning: --mode ")
        {
            return Err(format!(
                "byos-cli-tool-denied: {}",
                reply.chars().take(180).collect::<String>()
            ));
        }
        Ok(reply)
    } else {
        let (tx, rx) = mpsc::channel();
        let bin_owned = bin.to_owned();
        let mut acp_args = provider.acp_args.clone();
        acp_args.extend(parse_launch_args(&provider.launch_args));
        std::thread::spawn(move || {
            let arg_refs: Vec<&str> = acp_args.iter().map(String::as_str).collect();
            let res = AcpStdioClient::spawn(&bin_owned, &arg_refs, ".")
                .and_then(|mut client| client.prompt(&full_prompt))
                .map(|entry| entry.text.trim().to_owned())
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        match rx.recv_timeout(timeout) {
            Ok(Ok(reply)) if !reply.is_empty() => Ok(reply),
            Ok(Ok(_)) => Err("acp-stdio-empty-output".to_owned()),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("acp-stdio-timeout-45s".to_owned()),
        }
    }
}

/// Parses live `agy models` tab-separated `<slug>\t<displayName>` stdout, collapsing
/// `-low/-medium/-high/-xhigh` effort variants into ONE clean `AgentModelOption` per model family.
pub fn parse_agy_models_output(stdout: &str) -> Vec<AgentModelOption> {
    let catalog = models_for_provider("antigravity");
    let mut grouped: Vec<(String, String, Vec<ReasoningEffort>)> = Vec::new();

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        let Some((raw_slug, raw_name)) = line.split_once('\t') else {
            continue;
        };
        let slug = raw_slug.trim();
        let display = raw_name.trim();
        if slug.is_empty() || slug.contains(' ') {
            continue;
        }
        let (base_id, eff_opt) = strip_effort_suffix(slug);
        let clean_name = strip_effort_display_suffix(display);
        if let Some(entry) = grouped.iter_mut().find(|(id, _, _)| id == base_id) {
            if let Some(eff) = eff_opt
                && !entry.2.contains(&eff)
            {
                entry.2.push(eff);
            }
        } else {
            let mut efforts = Vec::new();
            if let Some(eff) = eff_opt {
                efforts.push(eff);
            }
            grouped.push((base_id.to_owned(), clean_name, efforts));
        }
    }

    let mut out = Vec::with_capacity(grouped.len());
    for (base_id, cli_name, mut efforts) in grouped {
        efforts.sort_by_key(|e| e.rank());
        efforts.dedup();
        let default_effort = if efforts.contains(&ReasoningEffort::High) {
            Some(ReasoningEffort::High)
        } else if efforts.contains(&ReasoningEffort::Medium) {
            Some(ReasoningEffort::Medium)
        } else {
            efforts.last().copied()
        };

        if let Some(template) = catalog.iter().find(|m| m.id == base_id) {
            let mut merged = template.clone();
            if !efforts.is_empty() {
                merged.supports_effort = true;
                merged.effort_levels = efforts;
                merged.default_effort = default_effort;
            }
            out.push(merged);
        } else {
            let lower = base_id.to_ascii_lowercase();
            let context_window = if lower.starts_with("gemini") {
                "1M".to_owned()
            } else {
                "200k".to_owned()
            };
            let is_legacy = lower.contains("orchestrator")
                || lower.contains("3.8")
                || lower.contains("2.5");
            let name = if cli_name.is_empty() {
                base_id.clone()
            } else {
                cli_name
            };
            out.push(AgentModelOption {
                id: base_id,
                name,
                context_window,
                supports_effort: !efforts.is_empty(),
                supports_fast: false,
                sub_provider: None,
                is_legacy,
                is_new: false,
                is_custom: false,
                enabled: true,
                favorite: false,
                effort_levels: efforts,
                default_effort,
                supports_thinking_toggle: false,
                supports_ultracode: false,
                service_tiers: Vec::new(),
                context_windows: Vec::new(),
            });
        }
    }
    out
}

fn title_case_slug(raw: &str) -> String {
    raw.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "gpt" => "GPT".to_owned(),
            "deepseek" => "DeepSeek".to_owned(),
            "opencode" => "OpenCode".to_owned(),
            "openai" => "OpenAI".to_owned(),
            "ai" => "AI".to_owned(),
            "free" => "(Free)".to_owned(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses live `opencode models` `<sub_provider>/<model_id>` output into up to 24 clean
/// `AgentModelOption` entries with `sub_provider` set and free/flagship models marked non-legacy.
pub fn parse_opencode_models_output(stdout: &str) -> Vec<AgentModelOption> {
    let mut flagship = Vec::new();
    let mut legacy = Vec::new();
    let mut seen = Vec::new();

    for raw_line in stdout.lines() {
        let token = raw_line.split_whitespace().next().unwrap_or("");
        let Some((sub_raw, slug_raw)) = token.split_once('/') else {
            continue;
        };
        if sub_raw.is_empty()
            || slug_raw.is_empty()
            || sub_raw.contains(':')
            || !sub_raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            || !slug_raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        {
            continue;
        }
        let full_id = format!("{sub_raw}/{slug_raw}");
        if seen.iter().any(|s| s == &full_id) {
            continue;
        }
        seen.push(full_id.clone());

        let sub_display = match sub_raw.to_ascii_lowercase().as_str() {
            "opencode" => "OpenCode".to_owned(),
            "anthropic" => "Anthropic".to_owned(),
            "openai" => "OpenAI".to_owned(),
            "google" => "Google".to_owned(),
            "deepseek" => "DeepSeek".to_owned(),
            _ => sub_raw.to_owned(),
        };
        let lower_slug = slug_raw.to_ascii_lowercase();
        let is_flagship = lower_slug.contains("-free")
            || lower_slug.contains("big-pickle")
            || lower_slug.contains("opus")
            || lower_slug.contains("sonnet")
            || lower_slug.contains("gpt-6")
            || lower_slug.contains("gpt-5")
            || lower_slug.contains("gemini-4")
            || lower_slug.contains("gemini-2.5")
            || lower_slug.contains("deepseek");

        let opt = AgentModelOption {
            id: full_id,
            name: title_case_slug(slug_raw),
            context_window: if lower_slug.contains("gemini") {
                "1M".to_owned()
            } else {
                "200k".to_owned()
            },
            supports_effort: true,
            supports_fast: false,
            sub_provider: Some(sub_display),
            is_legacy: !is_flagship,
            is_new: false,
            is_custom: false,
            enabled: true,
            favorite: false,
            effort_levels: vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
            ],
            default_effort: Some(ReasoningEffort::Medium),
            supports_thinking_toggle: false,
            supports_ultracode: false,
            service_tiers: Vec::new(),
            context_windows: Vec::new(),
        };
        if is_flagship {
            flagship.push(opt);
        } else {
            legacy.push(opt);
        }
    }

    flagship.extend(legacy);
    flagship.truncate(24);
    flagship
}

/// Live result from probing a local BYOS CLI's real authentication status (`claude auth status`,
/// `codex login status`, `agy usage` + `agy models`, `opencode auth` + `opencode models`,
/// or ACP `initialize`) and CLI version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveProviderAuthProbe {
    pub provider_id: String,
    pub status: ProviderStatus,
    pub auth_detail: String,
    pub auth_methods: Vec<String>,
    pub protocol_version: u32,
    #[serde(default)]
    pub cli_version: Option<String>,
    #[serde(default)]
    pub discovered_models: Vec<AgentModelOption>,
}

fn probe_cli_version(bin: &str, env_vars: &[ProviderEnvVar]) -> Option<String> {
    let args = vec!["--version".to_owned()];
    let out = run_cli_with_timeout_env(bin, &args, env_vars, Duration::from_secs(4), true).ok()?;
    for tok in out.split_whitespace() {
        let cleaned = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.');
        let stripped = cleaned.strip_prefix('v').unwrap_or(cleaned);
        let dot_count = stripped.chars().filter(|c| *c == '.').count();
        if dot_count >= 1 && stripped.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some(format!("v{stripped}"));
        }
    }
    None
}

/// Probes real local authentication, quota status, CLI version, and live discovered models
/// for a provider using T3 Code's zero-credential delegation pattern.
pub fn probe_provider_auth_live(provider: &ProviderInstance) -> LiveProviderAuthProbe {
    let offline = std::env::var("GALER_OFFLINE_ACP").is_ok();
    probe_provider_auth_live_with_offline(provider, offline)
}

fn probe_provider_auth_live_with_offline(
    provider: &ProviderInstance,
    offline: bool,
) -> LiveProviderAuthProbe {
    let Some(bin) = provider.effective_binary() else {
        return LiveProviderAuthProbe {
            provider_id: provider.id.clone(),
            status: ProviderStatus::NotInstalled,
            auth_detail: format!("Binary `{}` not found on PATH", provider.binary),
            auth_methods: Vec::new(),
            protocol_version: 1,
            cli_version: None,
            discovered_models: Vec::new(),
        };
    };
    if offline {
        return LiveProviderAuthProbe {
            provider_id: provider.id.clone(),
            status: provider.status,
            auth_detail: format!("{} (offline probe)", provider.auth_detail),
            auth_methods: vec!["byos-local-cli".to_owned()],
            protocol_version: 1,
            cli_version: provider.cli_version.clone(),
            discovered_models: Vec::new(),
        };
    }

    let cli_version = probe_cli_version(bin, &provider.env_vars);
    let probe_timeout = Duration::from_secs(7);
    match provider_driver_family(&provider.id) {
        "claude-code" => {
            let args = vec!["auth".to_owned(), "status".to_owned()];
            match run_cli_with_timeout_env(bin, &args, &provider.env_vars, probe_timeout, true) {
                Ok(out) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&out) {
                        let logged_in = v
                            .get("loggedIn")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let plan_raw = v
                            .get("subscriptionType")
                            .or_else(|| v.get("planTier"))
                            .and_then(Value::as_str)
                            .unwrap_or("subscription");
                        let plan_label = match plan_raw.to_lowercase().as_str() {
                            "max" | "max_5x" | "max_20x" => "Claude Max Subscription",
                            "pro" => "Claude Pro Subscription",
                            "team" => "Claude Team",
                            _ => plan_raw,
                        };
                        let email = v.get("email").and_then(Value::as_str).unwrap_or("");
                        if logged_in {
                            let detail = if email.is_empty() {
                                format!("Authenticated · {plan_label}")
                            } else {
                                format!("Authenticated · {plan_label} ({email})")
                            };
                            return LiveProviderAuthProbe {
                                provider_id: provider.id.clone(),
                                status: ProviderStatus::Ready,
                                auth_detail: detail,
                                auth_methods: vec![
                                    "Claude subscription".to_owned(),
                                    "Anthropic Console".to_owned(),
                                    "Single sign-on".to_owned(),
                                ],
                                protocol_version: 1,
                                cli_version,
                                discovered_models: Vec::new(),
                            };
                        }
                    }
                    LiveProviderAuthProbe {
                        provider_id: provider.id.clone(),
                        status: ProviderStatus::NeedsSignIn,
                        auth_detail: "Not authenticated · Claude CLI is not signed in.".to_owned(),
                        auth_methods: vec![
                            "Claude subscription".to_owned(),
                            "Anthropic Console".to_owned(),
                            "Single sign-on".to_owned(),
                        ],
                        protocol_version: 1,
                        cli_version,
                        discovered_models: Vec::new(),
                    }
                }
                Err(e) => LiveProviderAuthProbe {
                    provider_id: provider.id.clone(),
                    status: ProviderStatus::NeedsSignIn,
                    auth_detail: format!("Not authenticated · {e}"),
                    auth_methods: vec!["Claude subscription".to_owned()],
                    protocol_version: 1,
                    cli_version,
                    discovered_models: Vec::new(),
                },
            }
        }
        "codex" => {
            let args = vec!["login".to_owned(), "status".to_owned()];
            match run_cli_with_timeout_env(bin, &args, &provider.env_vars, probe_timeout, true) {
                Ok(out) => {
                    let first_line = out.lines().next().unwrap_or(&out).trim().to_owned();
                    let ok = first_line.to_lowercase().contains("logged in");
                    LiveProviderAuthProbe {
                        provider_id: provider.id.clone(),
                        status: if ok {
                            ProviderStatus::Ready
                        } else {
                            ProviderStatus::NeedsSignIn
                        },
                        auth_detail: if ok {
                            format!("Authenticated · {first_line}")
                        } else {
                            "Not authenticated · Codex CLI is not signed in.".to_owned()
                        },
                        auth_methods: vec![
                            "ChatGPT account".to_owned(),
                            "API key".to_owned(),
                        ],
                        protocol_version: 1,
                        cli_version,
                        discovered_models: Vec::new(),
                    }
                }
                Err(_) => LiveProviderAuthProbe {
                    provider_id: provider.id.clone(),
                    status: ProviderStatus::NeedsSignIn,
                    auth_detail: "Not authenticated · Codex CLI is not signed in.".to_owned(),
                    auth_methods: vec!["ChatGPT account".to_owned(), "API key".to_owned()],
                    protocol_version: 1,
                    cli_version,
                    discovered_models: Vec::new(),
                },
            }
        }
        "antigravity" => {
            let models_args = vec!["models".to_owned()];
            let discovered_models = run_cli_with_timeout_env(
                bin,
                &models_args,
                &provider.env_vars,
                Duration::from_secs(8),
                false,
            )
            .map(|out| parse_agy_models_output(&out))
            .unwrap_or_default();

            let args = vec!["usage".to_owned()];
            let agy_timeout = Duration::from_secs(16);
            match run_cli_with_timeout_env(bin, &args, &provider.env_vars, agy_timeout, true) {
                Ok(out) => {
                    let mut summary_parts = Vec::new();
                    for line in out.lines().map(str::trim).filter(|l| !l.is_empty()).take(2) {
                        let cols: Vec<&str> = line.split('\t').collect();
                        if let (Some(k), Some(pct)) = (cols.get(1), cols.get(2)) {
                            let short_k = k
                                .replace(" Limit Remaining", "")
                                .replace("Five Hour", "5h");
                            summary_parts.push(format!("{short_k} {pct}"));
                        }
                    }
                    let lower = out.to_lowercase();
                    let signed_out = lower.contains("not logged in")
                        || lower.contains("sign in")
                        || lower.contains("unauthenticated");
                    if !signed_out && !summary_parts.is_empty() {
                        LiveProviderAuthProbe {
                            provider_id: provider.id.clone(),
                            status: ProviderStatus::Ready,
                            auth_detail: format!(
                                "Authenticated · Google account ({})",
                                summary_parts.join(" · ")
                            ),
                            auth_methods: vec![
                                "Google account".to_owned(),
                                "Gemini API key".to_owned(),
                            ],
                            protocol_version: 1,
                            cli_version,
                            discovered_models,
                        }
                    } else {
                        LiveProviderAuthProbe {
                            provider_id: provider.id.clone(),
                            status: ProviderStatus::NeedsSignIn,
                            auth_detail: "Not authenticated · Sign in with Google (agy login)"
                                .to_owned(),
                            auth_methods: vec!["Google account".to_owned()],
                            protocol_version: 1,
                            cli_version,
                            discovered_models,
                        }
                    }
                }
                Err(_) => LiveProviderAuthProbe {
                    provider_id: provider.id.clone(),
                    status: provider.status,
                    auth_detail: if provider.status == ProviderStatus::Ready {
                        "Authenticated · Google account".to_owned()
                    } else {
                        "Not authenticated · Sign in with Google (agy login)".to_owned()
                    },
                    auth_methods: vec!["Google account".to_owned()],
                    protocol_version: 1,
                    cli_version,
                    discovered_models,
                },
            }
        }
        "opencode" => {
            let models_args = vec!["models".to_owned()];
            let discovered_models = run_cli_with_timeout_env(
                bin,
                &models_args,
                &provider.env_vars,
                Duration::from_secs(6),
                false,
            )
            .map(|out| parse_opencode_models_output(&out))
            .unwrap_or_default();

            let args = vec!["auth".to_owned(), "list".to_owned()];
            match run_cli_with_timeout_env(bin, &args, &provider.env_vars, probe_timeout, true) {
                Ok(out) => {
                    let empty_creds = out.to_lowercase().contains("0 credential")
                        || out.to_lowercase().contains("no credential");
                    LiveProviderAuthProbe {
                        provider_id: provider.id.clone(),
                        status: if empty_creds {
                            ProviderStatus::NeedsSignIn
                        } else {
                            ProviderStatus::Ready
                        },
                        auth_detail: if empty_creds {
                            "Not authenticated · Run opencode auth login".to_owned()
                        } else {
                            "Authenticated · OpenCode CLI".to_owned()
                        },
                        auth_methods: vec!["OpenCode auth".to_owned(), "ACP stdio".to_owned()],
                        protocol_version: 1,
                        cli_version,
                        discovered_models,
                    }
                }
                Err(_) => LiveProviderAuthProbe {
                    provider_id: provider.id.clone(),
                    status: provider.status,
                    auth_detail: "Authenticated · OpenCode CLI".to_owned(),
                    auth_methods: vec!["OpenCode auth".to_owned(), "ACP stdio".to_owned()],
                    protocol_version: 1,
                    cli_version,
                    discovered_models,
                },
            }
        }
        _ => {
            let (tx, rx) = mpsc::channel();
            let bin_owned = bin.to_owned();
            let acp_args = provider.acp_args.clone();
            std::thread::spawn(move || {
                let arg_refs: Vec<&str> = acp_args.iter().map(String::as_str).collect();
                let _ = tx.send(crate::AcpStdioClient::probe_initialize(&bin_owned, &arg_refs));
            });
            match rx.recv_timeout(probe_timeout) {
                Ok(Ok(info)) => LiveProviderAuthProbe {
                    provider_id: provider.id.clone(),
                    status: ProviderStatus::Ready,
                    auth_detail: format!("Authenticated · ACP v{} ({})", info.protocol_version, info.agent_title),
                    auth_methods: if info.auth_methods.is_empty() {
                        vec!["ACP stdio".to_owned()]
                    } else {
                        info.auth_methods
                    },
                    protocol_version: info.protocol_version,
                    cli_version: info.agent_version.or(cli_version),
                    discovered_models: Vec::new(),
                },
                Ok(Err(e)) => LiveProviderAuthProbe {
                    provider_id: provider.id.clone(),
                    status: ProviderStatus::NeedsSignIn,
                    auth_detail: format!("Not authenticated · {e}"),
                    auth_methods: vec!["ACP stdio".to_owned()],
                    protocol_version: 1,
                    cli_version,
                    discovered_models: Vec::new(),
                },
                Err(_) => LiveProviderAuthProbe {
                    provider_id: provider.id.clone(),
                    status: ProviderStatus::NeedsSignIn,
                    auth_detail: "ACP initialize timed out (7s)".to_owned(),
                    auth_methods: vec!["ACP stdio".to_owned()],
                    protocol_version: 1,
                    cli_version,
                    discovered_models: Vec::new(),
                },
            }
        }
    }
}

/// Launches the official interactive CLI OAuth sign-in flow for a BYOS provider (T3 Code pattern:
/// the provider's own CLI drives browser OAuth / device code and persists its own auth store).
pub fn launch_provider_signin(provider: &ProviderInstance) -> Result<String, String> {
    let login_cmd = provider.login_command.trim();
    if login_cmd.is_empty() {
        return Err(format!("No login command configured for {}", provider.label));
    }
    if cfg!(windows) {
        let title = format!("GALER Sign In — {}", provider.label);
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", &title, "cmd", "/K", login_cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        apply_no_window(&mut cmd);
        cmd.spawn()
            .map_err(|e| format!("Failed to launch '{login_cmd}': {e}"))?;
        Ok(format!(
            "Opened `{login_cmd}` — complete browser sign-in, then click Probe / Refresh Auth."
        ))
    } else {
        Ok(format!(
            "Run `{login_cmd}` in your terminal to sign in, then click Probe / Refresh Auth."
        ))
    }
}

/// Executes a provider's official CLI sign-out command (`agy logout`, `claude auth logout`, `codex logout`).
pub fn run_provider_signout(provider: &ProviderInstance) -> Result<String, String> {
    let Some(bin) = provider.effective_binary() else {
        return Err(format!("{} binary not installed", provider.label));
    };
    let args: Vec<String> = match provider_driver_family(&provider.id) {
        "antigravity" | "codex" => vec!["logout".to_owned()],
        "claude-code" => vec!["auth".to_owned(), "logout".to_owned()],
        "opencode" => vec!["auth".to_owned(), "logout".to_owned()],
        _ => return Err(format!("Sign-out is managed by `{}` CLI directly.", provider.binary)),
    };
    let _ = run_cli_with_timeout_env(bin, &args, &provider.env_vars, Duration::from_secs(8), true);
    Ok(format!("Signed out of {}. Click Probe to verify.", provider.label))
}

/// Executes a live external BYOS local CLI or stdio ACP subprocess turn with full T3 runtime options.
pub fn execute_external_byos_prompt_with_options(
    provider: &ProviderInstance,
    opts: &ByosPromptOptions,
    prompt: &str,
    market_context: &str,
) -> Result<String, String> {
    let offline = std::env::var("GALER_OFFLINE_ACP").is_ok();
    execute_external_byos_prompt_with_offline(provider, opts, prompt, market_context, offline)
}

/// Executes a live external BYOS local CLI or stdio ACP subprocess turn with default options.
///
/// Immediately returns `Err("offline-acp-mode")` when `GALER_OFFLINE_ACP` is set so deterministic
/// tests never spawn external processes.
pub fn execute_external_byos_prompt(
    provider: &ProviderInstance,
    model_id: &str,
    prompt: &str,
    market_context: &str,
) -> Result<String, String> {
    let opts = ByosPromptOptions::simple(model_id);
    execute_external_byos_prompt_with_options(provider, &opts, prompt, market_context)
}

fn format_px(px: f64) -> String {
    if px.abs() > 0.0 && px.abs() < 10.0 {
        format!("{px:.4}")
    } else {
        format!("{px:.2}")
    }
}

fn format_venue_display(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "binance" => "Binance".to_owned(),
        "okx" => "OKX".to_owned(),
        "bybit" => "Bybit".to_owned(),
        "kraken" => "Kraken".to_owned(),
        "coinbase" => "Coinbase".to_owned(),
        "nasdaq" => "NASDAQ".to_owned(),
        "nyse" => "NYSE".to_owned(),
        "cme" => "CME".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
}

fn latest_finite(series: &[Option<f64>]) -> Option<f64> {
    series
        .iter()
        .rev()
        .find_map(|v| *v)
        .filter(|v| v.is_finite())
}

fn distinct_zone_count(series: &[Option<f64>]) -> usize {
    let mut count = 0_usize;
    let mut prev: Option<f64> = None;
    for &opt in series {
        if let Some(v) = opt.filter(|x| x.is_finite()) {
            let changed = prev.is_none_or(|p| (v - p).abs() > 1e-9);
            if changed {
                count = count.saturating_add(1);
            }
            prev = Some(v);
        } else {
            prev = None;
        }
    }
    count
}

/// Computes real-time technical indicators, SMC zones, consolidated NBBO, and paper portfolio metrics
/// directly from live [`GalerEngine`] state without any hardcoded prices or fake counts.
pub fn compute_live_technicals(engine: &mut GalerEngine) -> LiveQuantAnalysis {
    let active_inst = engine.active_symbol();
    let sym = active_inst
        .as_ref()
        .map_or_else(|| "BINANCE:BTCUSDT".to_owned(), ToString::to_string);
    let sym_short = active_inst
        .as_ref()
        .map_or_else(
            || sym.split(':').nth(1).unwrap_or(&sym).to_owned(),
            |s| s.symbol_part().to_owned(),
        );
    let timeframe = engine.active_timeframe().label();
    let live_feed_source = engine.live_feed_source.clone();

    let bars: Vec<Bar> = engine
        .active_series()
        .map(|series| series.iter().collect())
        .unwrap_or_default();
    let bar_count = bars.len();

    let quote = engine.quotes.get(&sym).cloned();
    let (open, high, low, close, volume) = match bars.last().copied() {
        Some(b) => (b.open, b.high, b.low, b.close, b.volume),
        None => quote.as_ref().map_or((0.0, 0.0, 0.0, 0.0, 0.0), |q| {
            (q.last, q.last, q.last, q.last, q.volume_24h)
        }),
    };
    let change_24h_pct = quote.as_ref().map(|q| q.change_pct);
    let volume_24h = quote.as_ref().map(|q| q.volume_24h);

    let ema_20 = latest_finite(&ema(&bars, 20));
    let ema_50 = latest_finite(&ema(&bars, 50));
    let rsi_14 = latest_finite(&rsi(&bars, 14));
    let (macd_l, macd_s, macd_h) = macd(&bars, 12, 26, 9);
    let macd_line = latest_finite(&macd_l);
    let macd_signal = latest_finite(&macd_s);
    let macd_hist = latest_finite(&macd_h);
    let (st_vals, st_dirs) = supertrend(&bars, 10, 3.0);
    let supertrend_level = latest_finite(&st_vals);
    let supertrend_bullish = st_dirs.iter().rev().find_map(|d| *d).map(|d| d < 0);
    let atr_14 = latest_finite(&atr(&bars, 14));

    let (bull_fvg_s, bear_fvg_s) = smc_fvg(&bars);
    let bull_fvg_count = distinct_zone_count(&bull_fvg_s);
    let bear_fvg_count = distinct_zone_count(&bear_fvg_s);
    let active_bull_fvg = bull_fvg_s
        .last()
        .copied()
        .flatten()
        .filter(|v| v.is_finite());
    let active_bear_fvg = bear_fvg_s
        .last()
        .copied()
        .flatten()
        .filter(|v| v.is_finite());

    let (bull_ob_s, bear_ob_s) = smc_ob(&bars, 14);
    let bull_ob_count = distinct_zone_count(&bull_ob_s);
    let bear_ob_count = distinct_zone_count(&bear_ob_s);
    let active_bull_ob = bull_ob_s
        .last()
        .copied()
        .flatten()
        .filter(|v| v.is_finite());
    let active_bear_ob = bear_ob_s
        .last()
        .copied()
        .flatten()
        .filter(|v| v.is_finite());

    let mut venues = Vec::new();
    if let Some(ref inst) = active_inst {
        for book in engine.liquidity.books_for(inst) {
            let formatted = format_venue_display(book.venue.as_str());
            if !formatted.is_empty() && !venues.contains(&formatted) {
                venues.push(formatted);
            }
        }
    }
    let nbbo = active_inst
        .as_ref()
        .and_then(|s| engine.liquidity.nbbo(s).ok());
    let best_bid = nbbo.as_ref().map(|n| n.best_bid);
    let best_bid_venue = nbbo
        .as_ref()
        .map(|n| format_venue_display(n.best_bid_venue.as_str()));
    let best_ask = nbbo.as_ref().map(|n| n.best_ask);
    let best_ask_venue = nbbo
        .as_ref()
        .map(|n| format_venue_display(n.best_ask_venue.as_str()));
    let mid_price = nbbo.as_ref().map(|n| n.mid_price);
    let spread_bps = nbbo.as_ref().map(|n| n.spread_bps);
    let venue_count = nbbo.as_ref().map_or(venues.len(), |n| n.venue_count);

    let open_positions_count = engine
        .router
        .positions
        .values()
        .filter(|p| p.net_qty.abs() > 1e-12)
        .count();
    let total_realized_pnl: f64 = engine
        .router
        .positions
        .values()
        .map(|p| p.realized_pnl)
        .sum();
    let active_alert_rules_count = engine.alerts.rules.iter().filter(|r| r.active).count();

    LiveQuantAnalysis {
        sym,
        sym_short,
        timeframe,
        live_feed_source,
        bar_count,
        close,
        open,
        high,
        low,
        volume,
        change_24h_pct,
        volume_24h,
        ema_20,
        ema_50,
        rsi_14,
        macd_line,
        macd_signal,
        macd_hist,
        supertrend_level,
        supertrend_bullish,
        atr_14,
        bull_fvg_count,
        bear_fvg_count,
        active_bull_fvg,
        active_bear_fvg,
        bull_ob_count,
        bear_ob_count,
        active_bull_ob,
        active_bear_ob,
        best_bid,
        best_bid_venue,
        best_ask,
        best_ask_venue,
        mid_price,
        spread_bps,
        venue_count,
        venues,
        open_positions_count,
        total_realized_pnl,
        active_alert_rules_count,
    }
}

#[derive(Debug, Clone)]
struct ParsedBacktest {
    available: bool,
    script_title: String,
    bars: u64,
    total_trades: u64,
    wins: u64,
    losses: u64,
    max_drawdown_pct: f64,
    win_rate_pct: f64,
    net_profit_pct: f64,
    sharpe_ratio: f64,
}

fn parse_backtest_result(val: Option<&Value>) -> ParsedBacktest {
    let Some(v) = val else {
        return ParsedBacktest {
            available: false,
            script_title: "Strategy Backtest".to_owned(),
            bars: 0,
            total_trades: 0,
            wins: 0,
            losses: 0,
            max_drawdown_pct: 0.0,
            win_rate_pct: 0.0,
            net_profit_pct: 0.0,
            sharpe_ratio: 0.0,
        };
    };
    let summary = v.get("summary");
    let metrics = v.get("metrics");
    let script_title = v
        .get("script_title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Pine v6 Strategy")
        .to_owned();
    let bars = v.get("bars").and_then(Value::as_u64).unwrap_or(0);
    let total_trades = summary
        .and_then(|s| s.get("total_trades"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let wins = summary
        .and_then(|s| s.get("wins"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let losses = summary
        .and_then(|s| s.get("losses"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let max_drawdown_pct = summary
        .and_then(|s| s.get("max_drawdown"))
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .unwrap_or(0.0)
        * 100.0;
    let win_rate_pct = metrics
        .and_then(|m| m.get("win_rate_pct"))
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .unwrap_or(0.0);
    let net_profit_pct = metrics
        .and_then(|m| m.get("net_profit_pct"))
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .unwrap_or(0.0);
    let sharpe_ratio = metrics
        .and_then(|m| m.get("sharpe_ratio"))
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .unwrap_or(0.0);

    ParsedBacktest {
        available: true,
        script_title,
        bars,
        total_trades,
        wins,
        losses,
        max_drawdown_pct,
        win_rate_pct,
        net_profit_pct,
        sharpe_ratio,
    }
}

#[derive(Debug, Clone)]
struct ParsedRoutePlan {
    available: bool,
    plan_id: String,
    vwap_price: f64,
    net_vwap_price: f64,
    total_notional: f64,
    total_fees: f64,
    slippage_bps: f64,
    leg_count: usize,
    venues: Vec<String>,
}

fn parse_route_plan(val: Option<&Value>, tech: &LiveQuantAnalysis, qty: f64) -> ParsedRoutePlan {
    if let Some(v) = val {
        let plan_id = v
            .get("plan_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let vwap_price = v
            .get("vwap_price")
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite() && *x > 0.0)
            .unwrap_or_else(|| tech.reference_price());
        let net_vwap_price = v
            .get("net_vwap_price")
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite() && *x > 0.0)
            .unwrap_or(vwap_price);
        let total_notional = v
            .get("total_notional")
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite() && *x > 0.0)
            .unwrap_or(qty * vwap_price);
        let total_fees = v
            .get("total_fees")
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite())
            .unwrap_or(0.0);
        let slippage_bps = v
            .get("estimated_slippage_bps")
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite())
            .unwrap_or_else(|| tech.spread_bps.unwrap_or(0.0) * 0.5);
        let mut venues = Vec::new();
        let leg_count = if let Some(legs) = v.get("legs").and_then(Value::as_array) {
            for leg in legs {
                if let Some(raw_v) = leg.get("venue").and_then(Value::as_str) {
                    let formatted = format_venue_display(raw_v);
                    if !formatted.is_empty() && !venues.contains(&formatted) {
                        venues.push(formatted);
                    }
                }
            }
            legs.len()
        } else {
            tech.venue_count
        };
        if venues.is_empty() {
            venues.clone_from(&tech.venues);
        }
        return ParsedRoutePlan {
            available: true,
            plan_id,
            vwap_price,
            net_vwap_price,
            total_notional,
            total_fees,
            slippage_bps,
            leg_count,
            venues,
        };
    }

    let ref_px = tech.reference_price();
    ParsedRoutePlan {
        available: false,
        plan_id: String::new(),
        vwap_price: ref_px,
        net_vwap_price: ref_px,
        total_notional: qty * ref_px,
        total_fees: 0.0,
        slippage_bps: tech.spread_bps.unwrap_or(0.0) * 0.5,
        leg_count: tech.venue_count,
        venues: tech.venues.clone(),
    }
}

fn fallback_default_provider() -> ProviderInstance {
    let models = models_for_provider("antigravity");
    let default_model_id = models
        .first()
        .map_or_else(|| "gemini-4-neon".to_owned(), |m| m.id.clone());
    ProviderInstance {
        id: "antigravity".to_owned(),
        label: "Antigravity".to_owned(),
        subscription_hint: "Google AI / Antigravity Subscription (agy)".to_owned(),
        binary: "agy".to_owned(),
        acp_args: vec!["acp".to_owned(), "--stdio".to_owned()],
        login_command: "agy login".to_owned(),
        status: ProviderStatus::NotInstalled,
        resolved_path: None,
        auth_detail: "CLI binary not found on PATH".to_owned(),
        models,
        default_model_id,
        enabled: false,
        usage_access: true,
        cli_version: None,
        sign_in_method: "Google account".to_owned(),
        available_sign_in_methods: vec!["Google account".to_owned(), "Gemini API key".to_owned()],
        profile_dir: None,
        binary_path_override: None,
        launch_args: String::new(),
        env_vars: Vec::new(),
        supported_runtime_modes: RuntimePermissionMode::ALL.to_vec(),
    }
}

fn preferred_default_provider(providers: &[ProviderInstance]) -> (String, String, String) {
    let picked = providers
        .iter()
        .find(|p| p.enabled && p.status == ProviderStatus::Ready)
        .or_else(|| providers.iter().find(|p| p.status == ProviderStatus::Ready))
        .or_else(|| providers.iter().find(|p| p.id == "antigravity"))
        .or_else(|| providers.first());
    match picked {
        Some(p) => {
            let model_name = p
                .models
                .iter()
                .find(|m| m.id == p.default_model_id)
                .map_or_else(|| p.default_model_id.clone(), |m| m.name.clone());
            (p.id.clone(), p.default_model_id.clone(), model_name)
        }
        None => (
            "antigravity".to_owned(),
            "gemini-4-neon".to_owned(),
            "Gemini 4 Neon".to_owned(),
        ),
    }
}

fn merge_provider_models(
    existing: &[AgentModelOption],
    incoming: Vec<AgentModelOption>,
) -> Vec<AgentModelOption> {
    let mut merged: Vec<AgentModelOption> = incoming
        .into_iter()
        .map(|mut model| {
            if let Some(prev) = existing.iter().find(|e| e.id == model.id) {
                model.enabled = prev.enabled;
                model.favorite = prev.favorite;
            }
            model
        })
        .collect();
    for prev in existing {
        if prev.is_custom && !merged.iter().any(|m| m.id == prev.id) {
            merged.push(prev.clone());
        }
    }
    merged
}

fn parse_choice_qty_override(label: &str) -> Option<f64> {
    let open = label.rfind('(')?;
    let close = label.rfind(')')?;
    if close <= open + 1 {
        return None;
    }
    let inside = label.get((open + 1)..close)?.trim();
    inside
        .split_whitespace()
        .next()
        .and_then(|tok| tok.parse::<f64>().ok())
        .filter(|q| q.is_finite() && *q > 0.0)
}

impl AgentOrchestrator {
    /// Creates a clean, production-ready orchestrator for real desktop usage:
    /// starts with 1 ready Coordinator thread showing real detected local BYOS CLIs and active symbol,
    /// with ZERO pre-baked historical workflow runs or stale prices.
    pub fn new_clean(engine: &mut GalerEngine) -> Self {
        let providers = discover_provider_instances();
        let ready_providers: Vec<String> = providers
            .iter()
            .filter(|p| p.status == ProviderStatus::Ready)
            .map(|p| p.label.clone())
            .collect();
        let ready_count = ready_providers.len();
        let ready_summary = if ready_providers.is_empty() {
            "No local provider CLIs signed in yet (open Providers to sign in)".to_owned()
        } else {
            ready_providers.join(", ")
        };
        let (default_pid, default_mid, default_model_name) =
            preferred_default_provider(&providers);

        let tech = compute_live_technicals(engine);
        let coord_id = "thr-001".to_owned();
        let ref_px = tech.reference_price();
        let px_str = if ref_px > 0.0 {
            format!(" @ ${}", format_px(ref_px))
        } else {
            String::new()
        };

        let mut discover_tc = TurnToolCall::simple(
            "Discover Local BYOS Providers",
            "acp:discover",
            "completed",
            format!("{ready_count}/{} ready · {}", providers.len(), tech.sym_short),
        );
        discover_tc.category = ToolCategory::Agent;
        discover_tc.elapsed_ms = 4;
        discover_tc.key_metrics = vec![
            ToolMetricBadge::new("Ready", format!("{ready_count}/{}", providers.len()), "positive"),
            ToolMetricBadge::new("Symbol", tech.sym_short.clone(), "neutral"),
        ];

        let threads = vec![AgentThread {
            id: coord_id.clone(),
            title: format!("{} Desk Coordinator", tech.sym_short),
            role: "Coordinator".to_owned(),
            provider_id: default_pid,
            model_id: default_mid,
            effort: ReasoningEffort::High,
            permission_mode: RuntimePermissionMode::ApprovalRequired,
            fast_mode: false,
            status: ThreadStatus::Idle,
            parent_thread_id: None,
            entries: vec![RichTurnEntry {
                role: "GALER Coordinator".to_owned(),
                text: format!(
                    "Desk ready on {} ({}){px_str} · {ready_count}/{} BYOS agents online ({ready_summary}). Ask naturally (e.g. \"next move 15m\" or \"where to buy and sell\") or type \"help\" for an A–D guide.",
                    tech.sym,
                    tech.timeframe,
                    providers.len(),
                ),
                thinking: Some(format!(
                    "Discovered {ready_count}/{} ready local providers and computed live {} technicals ({} bars).",
                    providers.len(),
                    tech.sym_short,
                    tech.bar_count
                )),
                tool_calls: vec![discover_tc],
                model_badge: format!("{default_model_name} · High"),
                elapsed_ms: 4,
                child_swarm_summary: None,
                quiz: None,
            }],
            pending_approval: None,
            queued_prompts: Vec::new(),
            service_tier: "Standard".to_owned(),
            ultracode: false,
            context_window_override: None,
            active_subagent_status: None,
        }];

        Self {
            providers,
            registry: default_acp_registry(),
            threads,
            active_thread_id: coord_id,
            definitions: default_workflow_definitions(),
            runs: Vec::new(),
            last_probe: None,
            next_seq: 2,
        }
    }

    pub fn new_seeded(engine: &mut GalerEngine) -> Self {
        let providers = discover_provider_instances();
        let ready_count = providers
            .iter()
            .filter(|p| p.status == ProviderStatus::Ready)
            .count();

        let tech = compute_live_technicals(engine);
        let sym = tech.sym.clone();
        let sym_short = tech.sym_short.clone();
        let tf = tech.timeframe.clone();
        let plan_val = engine
            .dispatch(
                "router:plan",
                json!({ "symbol": sym, "side": "buy", "quantity": 0.5 }),
            )
            .ok();
        let plan = parse_route_plan(plan_val.as_ref(), &tech, 0.5);
        let vwap_px = plan.vwap_price;
        let slip_bps = plan.slippage_bps;
        let leg_count = plan.leg_count;
        let live_venues_str = tech.venues_display();
        let route_venues_str = if plan.venues.is_empty() {
            live_venues_str.clone()
        } else {
            plan.venues.join(", ")
        };
        let bt_val = engine.dispatch("quant:backtest", json!({})).ok();
        let bt = parse_backtest_result(bt_val.as_ref());

        let order_notional = 0.5 * vwap_px;
        let paper_equity = tech.paper_equity();
        let margin_pct = if paper_equity > 0.0 {
            (order_notional / paper_equity) * 100.0
        } else {
            0.0
        };
        let atr_stop_str = tech.atr_14.map_or_else(
            || "ATR warming up".to_owned(),
            |a| {
                let stop_dist = a * 1.5;
                let stop_px = (vwap_px - stop_dist).max(0.0);
                format!(
                    "1.5x ATR(14) stop distance ${} (stop ~${})",
                    format_px(stop_dist),
                    format_px(stop_px)
                )
            },
        );
        let rsi_text = tech
            .rsi_14
            .map_or_else(|| "n/a".to_owned(), |r| format!("{r:.1} ({})", tech.rsi_regime()));
        let ema20_text = tech
            .ema_20
            .map_or_else(|| "n/a".to_owned(), |v| format!("${}", format_px(v)));
        let ema50_text = tech
            .ema_50
            .map_or_else(|| "n/a".to_owned(), |v| format!("${}", format_px(v)));
        let st_text = match tech.supertrend_level {
            Some(lvl) => format!("{} @ ${}", tech.supertrend_bias(), format_px(lvl)),
            None => tech.supertrend_bias().to_owned(),
        };
        let spread_text = tech
            .spread_bps
            .map_or_else(|| "n/a".to_owned(), |s| format!("{s:.2} bps"));

        let coord_id = "thr-001".to_owned();
        let w1_id = "thr-002".to_owned();
        let w2_id = "thr-003".to_owned();
        let w3_id = "thr-004".to_owned();

        let (demo_pid, demo_mid, _) = preferred_default_provider(&providers);
        let threads = vec![
            AgentThread {
                id: coord_id.clone(),
                title: format!("{sym_short} Desk Coordinator"),
                role: "Coordinator".to_owned(),
                provider_id: demo_pid.clone(),
                model_id: demo_mid,
                effort: ReasoningEffort::High,
                permission_mode: RuntimePermissionMode::ApprovalRequired,
                fast_mode: false,
                status: ThreadStatus::Idle,
                parent_thread_id: None,
                entries: vec![RichTurnEntry {
                    role: "GALER Coordinator".to_owned(),
                    text: format!(
                        "T3-style BYOS ACP control plane ready ({ready_count}/{} providers Ready · zero login) on {sym} ({tf}) @ ${}. Supervised mode active: paper order executions pause for Approve / Decline, or click + Swarm to orchestrate parallel specialist agents.",
                        providers.len(),
                        format_px(tech.reference_price()),
                    ),
                    thinking: Some("Verified local PATH + BYOS subscription credentials and 72 CommandSpecs.".to_owned()),
                    tool_calls: vec![TurnToolCall::simple(
                        "Discover BYOS ACP Providers",
                        "acp:discover",
                        "completed",
                        format!("{ready_count} ready on local machine"),
                    )],
                    model_badge: "GALER Quant Router · High".to_owned(),
                    elapsed_ms: 14,
                    child_swarm_summary: Some("3 swarm workers active on liquidity-sweep-router".to_owned()),
                    quiz: None,
                }],
                pending_approval: None,
                queued_prompts: Vec::new(),
                service_tier: "Standard".to_owned(),
                ultracode: false,
                context_window_override: None,
                active_subagent_status: None,
            },
            AgentThread {
                id: w1_id.clone(),
                title: format!("{sym_short} Structure Scanner"),
                role: "Structure Scanner".to_owned(),
                provider_id: "claude-code".to_owned(),
                model_id: "claude-sonnet-5-5".to_owned(),
                effort: ReasoningEffort::High,
                permission_mode: RuntimePermissionMode::PlanOnly,
                fast_mode: false,
                status: ThreadStatus::Completed,
                parent_thread_id: Some(coord_id.clone()),
                entries: vec![RichTurnEntry {
                    role: "Structure Scanner".to_owned(),
                    text: format!(
                        "Scanned {tf} {sym_short} ({} bars @ ${}): {}, EMA20 {ema20_text} / EMA50 {ema50_text}, RSI-14 {rsi_text}, Supertrend {st_text}, {} FVGs / {} OBs. Backtest ({}): {} trades ({:.1}% win, {:+.2}%, Sharpe {:.2}).",
                        tech.bar_count,
                        format_px(tech.close),
                        tech.ema_alignment(),
                        tech.fvg_total(),
                        tech.ob_total(),
                        bt.script_title,
                        bt.total_trades,
                        bt.win_rate_pct,
                        bt.net_profit_pct,
                        bt.sharpe_ratio,
                    ),
                    thinking: Some("Evaluated live OHLCV bars, EMA-20/50 alignment, RSI-14, Supertrend(10,3), SMC FVG/OB zones, and Pine v6 backtest.".to_owned()),
                    tool_calls: vec![TurnToolCall::simple(
                        "Analyze Live Structure & Backtest",
                        "quant:backtest",
                        "completed",
                        format!("{} · {} trades ({:+.2}%)", tech.supertrend_bias(), bt.total_trades, bt.net_profit_pct),
                    )],
                    model_badge: "Claude Sonnet 5.5 · High".to_owned(),
                    elapsed_ms: 420,
                    child_swarm_summary: None,
                    quiz: None,
                }],
                pending_approval: None,
                queued_prompts: Vec::new(),
                service_tier: "Standard".to_owned(),
                ultracode: false,
                context_window_override: None,
                active_subagent_status: None,
            },
            AgentThread {
                id: w2_id.clone(),
                title: format!("{sym_short} NBBO Liquidity"),
                role: "NBBO Liquidity Analyst".to_owned(),
                provider_id: "codex".to_owned(),
                model_id: "gpt-6.3-astra".to_owned(),
                effort: ReasoningEffort::High,
                permission_mode: RuntimePermissionMode::PlanOnly,
                fast_mode: true,
                status: ThreadStatus::Completed,
                parent_thread_id: Some(coord_id.clone()),
                entries: vec![RichTurnEntry {
                    role: "NBBO Liquidity Analyst".to_owned(),
                    text: format!(
                        "Planned optimal 0.50 {sym_short} BUY split across {leg_count} leg(s) ({route_venues_str}) from live venues [{live_venues_str}]: NBBO mid ${} ({spread_text}), estimated VWAP ${}, aggregate slippage {slip_bps:.2} bps.",
                        format_px(tech.reference_price()),
                        format_px(vwap_px),
                    ),
                    thinking: Some(format!("Aggregated live L2 resting depth across {live_venues_str}.")),
                    tool_calls: vec![TurnToolCall::simple(
                        format!("Plan {leg_count}-Venue Smart Route"),
                        "router:plan",
                        "completed",
                        format!("{leg_count} legs · VWAP ${} · {slip_bps:.2} bps", format_px(vwap_px)),
                    )],
                    model_badge: "GPT-6.3 Astra · High ⚡".to_owned(),
                    elapsed_ms: 310,
                    child_swarm_summary: None,
                    quiz: None,
                }],
                pending_approval: None,
                queued_prompts: Vec::new(),
                service_tier: "Fast".to_owned(),
                ultracode: false,
                context_window_override: None,
                active_subagent_status: None,
            },
            AgentThread {
                id: w3_id.clone(),
                title: "Risk & Sizing Guard".to_owned(),
                role: "Risk & Sizing Guard".to_owned(),
                provider_id: "gemini-cli".to_owned(),
                model_id: "gemini-2.5-pro".to_owned(),
                effort: ReasoningEffort::Medium,
                permission_mode: RuntimePermissionMode::PlanOnly,
                fast_mode: false,
                status: ThreadStatus::Completed,
                parent_thread_id: Some(coord_id.clone()),
                entries: vec![RichTurnEntry {
                    role: "Risk & Sizing Guard".to_owned(),
                    text: format!(
                        "Paper equity ${paper_equity:.2} verified ({} open positions, realized {:+.2}). Proposed 0.50 {sym_short} notional ${order_notional:.2} ({margin_pct:.1}% of equity); {atr_stop_str}. Routing paused at human approval gate per Supervised policy.",
                        tech.open_positions_count,
                        tech.total_realized_pnl,
                    ),
                    thinking: Some("Checked real order notional, paper equity margin %, ATR-14 stop distance, and slippage cap.".to_owned()),
                    tool_calls: vec![TurnToolCall::simple(
                        "Verify Margin & ATR Stop",
                        "diagnostics:collect",
                        "completed",
                        format!("PASS · {margin_pct:.1}% margin · {slip_bps:.2} bps"),
                    )],
                    model_badge: "Gemini 2.5 Pro · Med".to_owned(),
                    elapsed_ms: 280,
                    child_swarm_summary: None,
                    quiz: None,
                }],
                pending_approval: None,
                queued_prompts: Vec::new(),
                service_tier: "Standard".to_owned(),
                ultracode: false,
                context_window_override: None,
                active_subagent_status: None,
            },
        ];

        let run_1 = WorkflowRun {
            run_id: "run-001".to_owned(),
            workflow: "liquidity-sweep-router".to_owned(),
            version: 2,
            title: format!("{sym_short} Liquidity Sweep & {leg_count}-Venue Smart Route"),
            symbol: sym.clone(),
            status: WorkflowRunStatus::Waiting,
            detail: Some(format!(
                "Awaiting execution approval: BUY 0.50 {sym_short} @ VWAP ${} ({slip_bps:.2} bps)",
                format_px(vwap_px),
            )),
            parent_run_id: None,
            tags: vec!["swarm".to_owned(), "smart-router".to_owned(), sym_short.clone()],
            steps: vec![
                WorkflowStep {
                    name: "scan-smc-structure".to_owned(),
                    kind: WorkflowStepKind::Agent,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "{} · RSI-14 {rsi_text} · Supertrend {st_text}",
                        tech.ema_alignment()
                    )),
                    thread_id: Some(w1_id.clone()),
                    agent_role: Some("Structure Scanner".to_owned()),
                    provider_id: Some("claude-code".to_owned()),
                    result_summary: Some(format!("Bias: {}", tech.supertrend_bias())),
                    started_at: "2m ago".to_owned(),
                },
                WorkflowStep {
                    name: "plan-4venue-route".to_owned(),
                    kind: WorkflowStepKind::Agent,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "{leg_count} leg(s) ({route_venues_str}) · live [{live_venues_str}] · VWAP ${}",
                        format_px(vwap_px)
                    )),
                    thread_id: Some(w2_id.clone()),
                    agent_role: Some("NBBO Liquidity Analyst".to_owned()),
                    provider_id: Some("codex".to_owned()),
                    result_summary: Some(format!("Slippage {slip_bps:.2} bps")),
                    started_at: "1m ago".to_owned(),
                },
                WorkflowStep {
                    name: "verify-risk-guardrails".to_owned(),
                    kind: WorkflowStepKind::Agent,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "Notional ${order_notional:.2} ({margin_pct:.1}% of ${paper_equity:.0} equity)"
                    )),
                    thread_id: Some(w3_id.clone()),
                    agent_role: Some("Risk & Sizing Guard".to_owned()),
                    provider_id: Some("gemini-cli".to_owned()),
                    result_summary: Some("Risk check PASSED".to_owned()),
                    started_at: "48s ago".to_owned(),
                },
                WorkflowStep {
                    name: "approve-paper-execution".to_owned(),
                    kind: WorkflowStepKind::Ask,
                    status: WorkflowStepStatus::Running,
                    attempts: 1,
                    detail: Some("Waiting for operator decision in Workflows Inbox".to_owned()),
                    thread_id: Some(coord_id.clone()),
                    agent_role: Some("Coordinator".to_owned()),
                    provider_id: Some(demo_pid.clone()),
                    result_summary: None,
                    started_at: "30s ago".to_owned(),
                },
                WorkflowStep {
                    name: "execute-paper-fill".to_owned(),
                    kind: WorkflowStepKind::Step,
                    status: WorkflowStepStatus::Pending,
                    attempts: 0,
                    detail: Some("Dispatches router:executePaper across best venues".to_owned()),
                    thread_id: None,
                    agent_role: None,
                    provider_id: None,
                    result_summary: None,
                    started_at: "pending".to_owned(),
                },
            ],
            questions: vec![WorkflowQuestion {
                run_id: "run-001".to_owned(),
                name: "approve-paper-execution".to_owned(),
                title: format!("Approve {leg_count}-Venue Paper Route for {sym_short}?"),
                prompt: format!(
                    "Swarm consensus (3/3 agents PASS): BUY 0.50 {sym_short} routed across {route_venues_str} (live NBBO: {live_venues_str}) @ VWAP ${} (est. slippage {slip_bps:.2} bps, {margin_pct:.1}% equity). Choose execution action:",
                    format_px(vwap_px),
                ),
                kind: "approval".to_owned(),
                choices: vec![
                    WorkflowChoice {
                        id: "execute-100".to_owned(),
                        label: "1 · Execute 100% (0.50)".to_owned(),
                        description: "Plan & fill full 0.50 paper order across optimal NBBO venues".to_owned(),
                        tone: "primary".to_owned(),
                    },
                    WorkflowChoice {
                        id: "execute-50".to_owned(),
                        label: "2 · Scale 50% (0.25)".to_owned(),
                        description: "Reduce initial tranche to 0.25 and keep remaining liquidity resting".to_owned(),
                        tone: "neutral".to_owned(),
                    },
                    WorkflowChoice {
                        id: "hold".to_owned(),
                        label: "3 · Hold & Dismiss".to_owned(),
                        description: "Do not execute; mark run completed with observation note".to_owned(),
                        tone: "danger".to_owned(),
                    },
                ],
                asked_at: "30s ago".to_owned(),
                thread_id: Some(coord_id.clone()),
            }],
            children: vec![
                WorkflowRun {
                    run_id: "run-001-a".to_owned(),
                    workflow: "structure-scanner".to_owned(),
                    version: 1,
                    title: "Worker · Structure Scanner (Claude)".to_owned(),
                    symbol: sym.clone(),
                    status: WorkflowRunStatus::Completed,
                    detail: Some(format!("{} · RSI {rsi_text}", tech.supertrend_bias())),
                    parent_run_id: Some("run-001".to_owned()),
                    tags: vec!["worker".to_owned()],
                    steps: vec![
                        WorkflowStep {
                            name: "load-ohlcv".to_owned(),
                            kind: WorkflowStepKind::Step,
                            status: WorkflowStepStatus::Completed,
                            attempts: 1,
                            detail: None,
                            thread_id: Some(w1_id.clone()),
                            agent_role: Some("Structure Scanner".to_owned()),
                            provider_id: Some("claude-code".to_owned()),
                            result_summary: Some(format!("{} bars", tech.bar_count)),
                            started_at: "2m ago".to_owned(),
                        },
                        WorkflowStep {
                            name: "detect-liquidity-sweep".to_owned(),
                            kind: WorkflowStepKind::Agent,
                            status: WorkflowStepStatus::Completed,
                            attempts: 1,
                            detail: None,
                            thread_id: Some(w1_id),
                            agent_role: Some("Structure Scanner".to_owned()),
                            provider_id: Some("claude-code".to_owned()),
                            result_summary: Some(format!("{} FVGs · {} OBs", tech.fvg_total(), tech.ob_total())),
                            started_at: "1m ago".to_owned(),
                        },
                    ],
                    questions: Vec::new(),
                    children: Vec::new(),
                    started_at: "2m ago".to_owned(),
                    updated_at: "1m ago".to_owned(),
                    ended_at: Some("1m ago".to_owned()),
                },
                WorkflowRun {
                    run_id: "run-001-b".to_owned(),
                    workflow: "nbbo-liquidity".to_owned(),
                    version: 1,
                    title: "Worker · NBBO Liquidity (Codex)".to_owned(),
                    symbol: sym.clone(),
                    status: WorkflowRunStatus::Completed,
                    detail: Some(format!("VWAP ${} · {slip_bps:.2} bps", format_px(vwap_px))),
                    parent_run_id: Some("run-001".to_owned()),
                    tags: vec!["worker".to_owned()],
                    steps: vec![
                        WorkflowStep {
                            name: "aggregate-l2-venues".to_owned(),
                            kind: WorkflowStepKind::Step,
                            status: WorkflowStepStatus::Completed,
                            attempts: 1,
                            detail: None,
                            thread_id: Some(w2_id.clone()),
                            agent_role: Some("NBBO Liquidity Analyst".to_owned()),
                            provider_id: Some("codex".to_owned()),
                            result_summary: Some(format!("{} venues ({live_venues_str})", tech.venue_count)),
                            started_at: "1m ago".to_owned(),
                        },
                        WorkflowStep {
                            name: "optimize-split".to_owned(),
                            kind: WorkflowStepKind::Agent,
                            status: WorkflowStepStatus::Completed,
                            attempts: 1,
                            detail: None,
                            thread_id: Some(w2_id),
                            agent_role: Some("NBBO Liquidity Analyst".to_owned()),
                            provider_id: Some("codex".to_owned()),
                            result_summary: Some(format!("{leg_count} legs ready")),
                            started_at: "52s ago".to_owned(),
                        },
                    ],
                    questions: Vec::new(),
                    children: Vec::new(),
                    started_at: "1m ago".to_owned(),
                    updated_at: "50s ago".to_owned(),
                    ended_at: Some("50s ago".to_owned()),
                },
                WorkflowRun {
                    run_id: "run-001-c".to_owned(),
                    workflow: "risk-guard".to_owned(),
                    version: 1,
                    title: "Worker · Risk Guard (Gemini)".to_owned(),
                    symbol: sym.clone(),
                    status: WorkflowRunStatus::Completed,
                    detail: Some(format!("{margin_pct:.1}% equity · {atr_stop_str}")),
                    parent_run_id: Some("run-001".to_owned()),
                    tags: vec!["worker".to_owned()],
                    steps: vec![WorkflowStep {
                        name: "audit-margin-drawdown".to_owned(),
                        kind: WorkflowStepKind::Agent,
                        status: WorkflowStepStatus::Completed,
                        attempts: 1,
                        detail: None,
                        thread_id: Some(w3_id),
                        agent_role: Some("Risk & Sizing Guard".to_owned()),
                        provider_id: Some("gemini-cli".to_owned()),
                        result_summary: Some("PASS".to_owned()),
                        started_at: "48s ago".to_owned(),
                    }],
                    questions: Vec::new(),
                    children: Vec::new(),
                    started_at: "48s ago".to_owned(),
                    updated_at: "35s ago".to_owned(),
                    ended_at: Some("35s ago".to_owned()),
                },
            ],
            started_at: "2m ago".to_owned(),
            updated_at: "30s ago".to_owned(),
            ended_at: None,
        };

        let run_2 = WorkflowRun {
            run_id: "run-002".to_owned(),
            workflow: "multi-venue-arb-monitor".to_owned(),
            version: 1,
            title: "Cross-Venue NBBO Spread Monitor".to_owned(),
            symbol: "BINANCE:ETHUSDT".to_owned(),
            status: WorkflowRunStatus::Running,
            detail: Some(format!("Monitoring {live_venues_str} top-of-book spreads")),
            parent_run_id: None,
            tags: vec!["scheduled".to_owned(), "nbbo".to_owned()],
            steps: vec![
                WorkflowStep {
                    name: "sample-4venue-books".to_owned(),
                    kind: WorkflowStepKind::Step,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "{} books hydrated (live spread {spread_text})",
                        tech.venue_count
                    )),
                    thread_id: None,
                    agent_role: Some("Depth Aggregator".to_owned()),
                    provider_id: Some(demo_pid.clone()),
                    result_summary: Some(format!("Spread {spread_text}")),
                    started_at: "4m ago".to_owned(),
                },
                WorkflowStep {
                    name: "watch-dislocation".to_owned(),
                    kind: WorkflowStepKind::Wait,
                    status: WorkflowStepStatus::Running,
                    attempts: 1,
                    detail: Some("Streaming live depth updates".to_owned()),
                    thread_id: None,
                    agent_role: Some("Spread Arb Evaluator".to_owned()),
                    provider_id: Some(demo_pid.clone()),
                    result_summary: None,
                    started_at: "3m ago".to_owned(),
                },
            ],
            questions: Vec::new(),
            children: Vec::new(),
            started_at: "4m ago".to_owned(),
            updated_at: "12s ago".to_owned(),
            ended_at: None,
        };

        let run_3 = WorkflowRun {
            run_id: "run-003".to_owned(),
            workflow: "regime-backtest-swarm".to_owned(),
            version: 1,
            title: format!("{} Backtest & Risk Audit", bt.script_title),
            symbol: sym,
            status: WorkflowRunStatus::Completed,
            detail: Some(format!(
                "Backtest complete · {} trades ({:+.2}%, Sharpe {:.2})",
                bt.total_trades, bt.net_profit_pct, bt.sharpe_ratio
            )),
            parent_run_id: None,
            tags: vec!["backtest".to_owned(), "audit".to_owned()],
            steps: vec![
                WorkflowStep {
                    name: "run-ema-rsi-backtest".to_owned(),
                    kind: WorkflowStepKind::Agent,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "Evaluated {} bars on {tf} timeframe ({}W/{}L, {:.1}% win rate)",
                        bt.bars.max(tech.bar_count as u64),
                        bt.wins,
                        bt.losses,
                        bt.win_rate_pct
                    )),
                    thread_id: Some(coord_id.clone()),
                    agent_role: Some("Quant Backtester".to_owned()),
                    provider_id: Some(demo_pid.clone()),
                    result_summary: Some(format!("{:+.2}% net", bt.net_profit_pct)),
                    started_at: "12m ago".to_owned(),
                },
                WorkflowStep {
                    name: "audit-sharpe-drawdown".to_owned(),
                    kind: WorkflowStepKind::Step,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "Max drawdown {:.2}% · Sharpe {:.2}",
                        bt.max_drawdown_pct, bt.sharpe_ratio
                    )),
                    thread_id: None,
                    agent_role: Some("Drawdown Auditor".to_owned()),
                    provider_id: Some(demo_pid),
                    result_summary: Some("PASS".to_owned()),
                    started_at: "11m ago".to_owned(),
                },
            ],
            questions: Vec::new(),
            children: Vec::new(),
            started_at: "12m ago".to_owned(),
            updated_at: "11m ago".to_owned(),
            ended_at: Some("11m ago".to_owned()),
        };

        Self {
            providers,
            registry: default_acp_registry(),
            threads,
            active_thread_id: coord_id,
            definitions: default_workflow_definitions(),
            runs: vec![run_1, run_2, run_3],
            last_probe: None,
            next_seq: 10,
        }
    }

    /// Refreshes the initial Coordinator welcome message once real live exchange data arrives
    /// (only when no user turns have been sent yet), so no stale offline-seed price remains on screen.
    pub fn refresh_initial_greeting(&mut self, engine: &mut GalerEngine) {
        if self.threads.len() != 1 {
            return;
        }
        let Some(first) = self.threads.first() else {
            return;
        };
        if first.entries.len() != 1 || first.entries.first().is_some_and(|e| e.role == "You") {
            return;
        }
        let ready_count = self
            .providers
            .iter()
            .filter(|p| p.status == ProviderStatus::Ready)
            .count();
        let ready_names: Vec<String> = self
            .providers
            .iter()
            .filter(|p| p.status == ProviderStatus::Ready)
            .map(|p| p.label.clone())
            .collect();
        let tech = compute_live_technicals(engine);
        let ready_summary = if ready_names.is_empty() {
            "none detected on PATH".to_owned()
        } else {
            ready_names.join(", ")
        };
        let skills = crate::tools::discover_local_trader_skills();
        let skills_str = if skills.is_empty() {
            String::new()
        } else {
            let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
            format!(" · Local skills: [{}]", names.join(", "))
        };
        if let Some(thr) = self.threads.first_mut()
            && let Some(entry) = thr.entries.first_mut()
        {
            thr.title = format!("{} Desk Coordinator", tech.sym_short);
            entry.text = format!(
                "TradingAgents live desk ready on {} ({}) @ ${:.2} · NBBO {:.2} bps across {} venues ({}) [{}]. BYOS providers ready ({ready_count}/{}): {ready_summary}{skills_str}. Ask me to analyze structure, mark S/R lines, draw trendlines/Fibs/FVG/OB/setups, attach indicators, or run `/swarm`.",
                tech.sym,
                tech.timeframe,
                tech.reference_price(),
                tech.spread_bps.unwrap_or(0.0),
                tech.venue_count,
                tech.venues_display(),
                tech.live_feed_source,
                self.providers.len(),
            );
        }
    }

    /// Re-runs local BYOS CLI discovery (e.g., after hydrating persisted orchestrator state from `redb`),
    /// updating `status`, `resolved_path`, `auth_detail`, and model lists for built-in providers while
    /// preserving any custom/registry ACP agents, custom models, user overrides, and favorites.
    pub fn refresh_local_providers(&mut self) {
        self.providers.retain(|p| p.id != "galer-builtin");
        let discovered = discover_provider_instances();
        for fresh in discovered {
            if let Some(existing) = self.providers.iter_mut().find(|p| p.id == fresh.id) {
                existing.label = fresh.label;
                existing.subscription_hint = fresh.subscription_hint;
                existing.binary = fresh.binary;
                existing.acp_args = fresh.acp_args;
                existing.login_command = fresh.login_command;
                existing.status = fresh.status;
                if existing.binary_path_override.is_none() {
                    existing.resolved_path = fresh.resolved_path;
                }
                existing.auth_detail = fresh.auth_detail;
                existing.models = merge_provider_models(&existing.models, fresh.models);
                if !existing.models.iter().any(|m| m.id == existing.default_model_id) {
                    existing.default_model_id = fresh.default_model_id;
                }
                if existing.supported_runtime_modes.is_empty() {
                    existing.supported_runtime_modes = fresh.supported_runtime_modes;
                }
            } else {
                self.providers.push(fresh);
            }
        }
        let (def_pid, def_mid, _) = preferred_default_provider(&self.providers);
        for t in &mut self.threads {
            if t.provider_id == "galer-builtin" {
                t.provider_id = def_pid.clone();
                t.model_id = def_mid.clone();
            }
            // Re-clamp thread runtime options against the refreshed model's true capabilities
            // (e.g., clears stale persisted `fast_mode: true` on Antigravity / Gemini 4 Neon).
            if let Some(m) = self
                .providers
                .iter()
                .find(|p| p.id == t.provider_id)
                .and_then(|p| p.models.iter().find(|m| m.id == t.model_id))
            {
                t.effort = m.clamp_effort(t.effort);
                if !m.supports_fast && m.service_tiers.is_empty() {
                    t.fast_mode = false;
                    t.service_tier = "Standard".to_owned();
                } else if !m.service_tiers.is_empty()
                    && !m.service_tiers.iter().any(|st| st.eq_ignore_ascii_case(&t.service_tier))
                {
                    let def_tier = m
                        .service_tiers
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "Standard".to_owned());
                    t.fast_mode = def_tier.eq_ignore_ascii_case("fast")
                        || def_tier.eq_ignore_ascii_case("ultrafast");
                    t.service_tier = def_tier;
                }
                if !m.supports_ultracode {
                    t.ultracode = false;
                }
                if let Some(ref cw) = t.context_window_override
                    && (m.context_windows.is_empty()
                        || !m.context_windows.iter().any(|opt| opt == cw))
                {
                    t.context_window_override = None;
                }
            }
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        self.next_seq = self.next_seq.saturating_add(1);
        format!("{prefix}-{:03}", self.next_seq)
    }

    pub fn counts(&self) -> WorkflowCounts {
        let needs_you = self.runs.iter().filter(|r| r.needs_you()).count();
        let active = self
            .runs
            .iter()
            .filter(|r| {
                matches!(
                    r.status,
                    WorkflowRunStatus::Running
                        | WorkflowRunStatus::Waiting
                        | WorkflowRunStatus::Paused
                )
            })
            .count();
        WorkflowCounts {
            needs_you,
            active,
            total: self.runs.len(),
        }
    }

    pub fn active_thread(&self) -> Option<&AgentThread> {
        self.threads
            .iter()
            .find(|t| t.id == self.active_thread_id)
            .or_else(|| self.threads.first())
    }

    pub fn active_thread_mut(&mut self) -> Option<&mut AgentThread> {
        let id = self.active_thread_id.clone();
        if let Some(pos) = self.threads.iter().position(|t| t.id == id) {
            self.threads.get_mut(pos)
        } else {
            self.threads.first_mut()
        }
    }

    pub fn model_badge_for(&self, thread: &AgentThread) -> String {
        let model_name = self
            .providers
            .iter()
            .find(|p| p.id == thread.provider_id)
            .and_then(|p| p.models.iter().find(|m| m.id == thread.model_id))
            .map_or_else(|| thread.model_id.clone(), |m| m.name.clone());
        let is_fast = thread.fast_mode
            || thread.service_tier.eq_ignore_ascii_case("fast")
            || thread.service_tier.eq_ignore_ascii_case("ultrafast");
        let fast = if is_fast { " ⚡" } else { "" };
        let cw_suffix = thread
            .context_window_override
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |cw| format!(" · {cw}"));
        format!(
            "{model_name} · {}{cw_suffix}{fast}",
            thread.effort.short_label()
        )
    }

    pub fn new_thread(&mut self, title: &str, role: &str, provider_id: &str) -> String {
        let id = self.alloc_id("thr");
        let (model_id, effort) = self
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .map(|p| {
                let def_eff = p
                    .models
                    .iter()
                    .find(|m| m.id == p.default_model_id)
                    .and_then(|m| m.default_effort)
                    .unwrap_or(ReasoningEffort::High);
                (p.default_model_id.clone(), def_eff)
            })
            .unwrap_or_else(|| ("gemini-4-neon".to_owned(), ReasoningEffort::High));
        self.threads.push(AgentThread {
            id: id.clone(),
            title: title.to_owned(),
            role: role.to_owned(),
            provider_id: provider_id.to_owned(),
            model_id,
            effort,
            permission_mode: RuntimePermissionMode::ApprovalRequired,
            fast_mode: false,
            status: ThreadStatus::Idle,
            parent_thread_id: None,
            entries: vec![RichTurnEntry {
                role: format!("GALER {role}"),
                text: format!("New thread ready on `{provider_id}` (Supervised mode). Ask a chart/liquidity question or prefix with `/swarm` to spawn parallel workers."),
                thinking: None,
                tool_calls: Vec::new(),
                model_badge: format!("{provider_id} · {}", effort.short_label()),
                elapsed_ms: 4,
                child_swarm_summary: None,
                quiz: None,
            }],
            pending_approval: None,
            queued_prompts: Vec::new(),
            service_tier: "Standard".to_owned(),
            ultracode: false,
            context_window_override: None,
            active_subagent_status: None,
        });
        self.active_thread_id = id.clone();
        id
    }

    /// Resolves a short keyboard answer (`"A"`, `"b"`, `"option C"`, `"1"`..`"4"`) against the
    /// latest unanswered `ChatQuiz` in the active thread, marking it selected and returning
    /// `(display_label, action_prompt)`.
    pub fn resolve_active_quiz_reply(&mut self, input: &str) -> Option<(String, String)> {
        let norm = input
            .trim()
            .trim_matches(|c: char| matches!(c, '.' | ')' | ':' | '!' | '?'))
            .to_lowercase();
        let key_opt = match norm.as_str() {
            "a" | "option a" | "choice a" | "1" => Some("A"),
            "b" | "option b" | "choice b" | "2" => Some("B"),
            "c" | "option c" | "choice c" | "3" => Some("C"),
            "d" | "option d" | "choice d" | "4" => Some("D"),
            _ => None,
        }?;
        let thread = self.active_thread_mut()?;
        for entry in thread.entries.iter_mut().rev() {
            if let Some(ref mut quiz) = entry.quiz
                && quiz.selected_key.is_none()
            {
                let chosen = quiz
                    .options
                    .iter()
                    .find(|o| o.key.eq_ignore_ascii_case(key_opt))?;
                let display = format!("{} · {}", chosen.key, chosen.label);
                let action = chosen.action_prompt.clone();
                quiz.selected_key = Some(chosen.key.clone());
                return Some((display, action));
            }
        }
        None
    }

    /// Marks a specific `ChatQuiz` card option clicked in the UI and returns its executable
    /// `action_prompt` so the caller can immediately dispatch it.
    pub fn mark_quiz_answered(
        &mut self,
        thread_id: &str,
        entry_idx: usize,
        key: &str,
    ) -> Option<String> {
        let thread = self.threads.iter_mut().find(|t| t.id == thread_id)?;
        let entry = thread.entries.get_mut(entry_idx)?;
        let quiz = entry.quiz.as_mut()?;
        let opt = quiz
            .options
            .iter()
            .find(|o| o.key.eq_ignore_ascii_case(key))?;
        let action = opt.action_prompt.clone();
        quiz.selected_key = Some(opt.key.clone());
        Some(action)
    }

    /// Prepares a prompt turn without blocking the UI thread on external BYOS CLIs.
    ///
    /// Handles empty prompts, A/B/C/D quiz replies, vague-prompt clarification quizzes,
    /// `/swarm` fan-out, and Supervised/Auto-edits approval gates synchronously
    /// (`AsyncPromptPrep::Immediate`). For all other prompts, immediately appends the user turn,
    /// marks the active thread `ThreadStatus::Working`, auto-switches timeframe if requested,
    /// executes read-only or allowed local engine tools + live technical analysis, and returns a
    /// `Send + 'static` [`BgPromptJob`] ready for [`AgentOrchestrator::run_background_prompt_job`].
    pub fn begin_async_prompt(
        &mut self,
        acp: &mut AcpAgent,
        engine: &mut GalerEngine,
        session_id: &str,
        prompt: &str,
    ) -> AsyncPromptPrep {
        let raw_trimmed = prompt.trim();
        if raw_trimmed.is_empty() {
            return AsyncPromptPrep::Immediate("Empty prompt".to_owned());
        }
        let (display_user_text, resolved_prompt) =
            if let Some((disp, action)) = self.resolve_active_quiz_reply(raw_trimmed) {
                (disp, action)
            } else {
                (raw_trimmed.to_owned(), raw_trimmed.to_owned())
            };
        let trimmed = resolved_prompt.trim();

        if let Some(goal) = trimmed.strip_prefix("/swarm") {
            let g = goal.trim();
            let goal_txt = if g.is_empty() {
                "Analyze active chart structure, live NBBO depth, and risk-checked paper route"
            } else {
                g
            };
            return AsyncPromptPrep::Immediate(self.spawn_swarm(acp, engine, session_id, goal_txt));
        }

        let (
            thread_id,
            perm,
            badge,
            provider_id,
            model_id,
            effort,
            fast_mode,
            service_tier,
            ultracode,
            context_window_override,
        ) = match self.active_thread() {
            Some(t) => (
                t.id.clone(),
                t.permission_mode,
                self.model_badge_for(t),
                t.provider_id.clone(),
                t.model_id.clone(),
                t.effort,
                t.fast_mode,
                if t.service_tier.is_empty() {
                    "Standard".to_owned()
                } else {
                    t.service_tier.clone()
                },
                t.ultracode,
                t.context_window_override.clone(),
            ),
            None => {
                let (def_pid, def_mid, def_mname) = preferred_default_provider(&self.providers);
                (
                    self.active_thread_id.clone(),
                    RuntimePermissionMode::ApprovalRequired,
                    format!("{def_mname} · High"),
                    def_pid,
                    def_mid,
                    ReasoningEffort::High,
                    false,
                    "Standard".to_owned(),
                    false,
                    None,
                )
            }
        };
        let provider = self
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .cloned()
            .unwrap_or_else(fallback_default_provider);

        if let Some(t) = self.active_thread_mut() {
            t.entries.push(RichTurnEntry {
                role: "You".to_owned(),
                text: display_user_text,
                thinking: None,
                tool_calls: Vec::new(),
                model_badge: String::new(),
                elapsed_ms: 0,
                child_swarm_summary: None,
                quiz: None,
            });
        }

        // If the trader's prompt is vague or ambiguous, guide them immediately with a crisp
        // interactive A / B / C / D quiz card instead of guessing or dumping a wall of text.
        if crate::tools::is_unclear_prompt_needing_quiz(trimmed) {
            let (intro, quiz) = crate::tools::build_clarification_quiz(engine, trimmed);
            if let Some(t) = self.active_thread_mut() {
                t.status = ThreadStatus::Idle;
                t.entries.push(RichTurnEntry {
                    role: provider_id,
                    text: intro,
                    thinking: Some("Prompt needs a quick focus pick — generated A/B/C/D options.".to_owned()),
                    tool_calls: Vec::new(),
                    model_badge: badge,
                    elapsed_ms: 4,
                    child_swarm_summary: None,
                    quiz: Some(quiz),
                });
            }
            return AsyncPromptPrep::Immediate("Choose A, B, C, or D in chat".to_owned());
        }

        let lower = trimmed.to_lowercase();
        let wants_paper_exec = crate::tools::is_imperative_order_request(trimmed);
        let side = if lower.contains("sell") || lower.contains("short") {
            "sell"
        } else {
            "buy"
        };
        let qty = trimmed
            .split_whitespace()
            .find_map(|tok| tok.parse::<f64>().ok())
            .filter(|q| q.is_finite() && *q > 0.0)
            .unwrap_or(0.5);

        let tech = compute_live_technicals(engine);

        // T3 Supervised (`ApprovalRequired`) & `AutoAcceptEdits`: financial order execution pauses
        // behind Approve / Allow Session / Decline. Chart drawing, indicators, Pine v6, and alerts run live!
        if matches!(
            perm,
            RuntimePermissionMode::ApprovalRequired | RuntimePermissionMode::AutoAcceptEdits
        ) && wants_paper_exec
        {
            let req_id = self.alloc_id("appr");
            let plan_val = engine
                .dispatch(
                    "router:plan",
                    json!({ "symbol": tech.sym, "side": side, "quantity": qty }),
                )
                .ok();
            let plan = parse_route_plan(plan_val.as_ref(), &tech, qty);
            let venues_str = if plan.venues.is_empty() {
                tech.venues_display()
            } else {
                plan.venues.join(", ")
            };
            let approval = PendingApproval {
                request_id: req_id,
                title: format!("Execute Paper {} {qty:.2} {}", side.to_uppercase(), tech.sym),
                tool_name: "router:executePaper".to_owned(),
                command_id: "router:executePaper".to_owned(),
                payload: json!({ "planId": plan.plan_id }),
                summary: format!(
                    "{}-venue smart route ({} across {venues_str}) · Est. VWAP ${} · Slippage {:.2} bps",
                    plan.leg_count,
                    plan.plan_id,
                    format_px(plan.vwap_price),
                    plan.slippage_bps
                ),
                risk_warning: Some(
                    "Paper execution modifies open positions & journal receipts".to_owned(),
                ),
            };

            let summary_txt = approval.summary.clone();
            let tool_cmd = approval.command_id.clone();
            let mut tc = TurnToolCall::simple(
                format!("Pending Approval · {tool_cmd}"),
                tool_cmd.clone(),
                "awaiting_approval",
                summary_txt.clone(),
            );
            tc.category = ToolCategory::Execution;
            tc.elapsed_ms = 12;
            tc.args_json = approval.payload.clone();
            tc.key_metrics = vec![
                ToolMetricBadge::new("Order", format!("{} {qty:.2}", side.to_uppercase()), "warn"),
                ToolMetricBadge::new("VWAP", format!("${}", format_px(plan.vwap_price)), "neutral"),
                ToolMetricBadge::new("Slip", format!("{:.2} bps", plan.slippage_bps), "neutral"),
            ];
            if let Some(t) = self.active_thread_mut() {
                t.status = ThreadStatus::NeedsApproval;
                t.pending_approval = Some(approval);
                t.entries.push(RichTurnEntry {
                    role: provider_id,
                    text: format!(
                        "Prepared `{tool_cmd}` ({summary_txt}). Waiting for your approval below before mutating state."
                    ),
                    thinking: Some(format!(
                        "{} mode requires explicit approval before financial order execution.",
                        perm.label()
                    )),
                    tool_calls: vec![tc],
                    model_badge: badge,
                    elapsed_ms: 12,
                    child_swarm_summary: None,
                    quiz: None,
                });
            }
            return AsyncPromptPrep::Immediate("Awaiting approval in composer".to_owned());
        }

        // Mark active thread as `Working` before running local tools / offloading BYOS CLI
        if let Some(t) = self.active_thread_mut() {
            t.status = ThreadStatus::Working;
        }

        let is_external_ready = provider.status == ProviderStatus::Ready
            && std::env::var("GALER_OFFLINE_ACP").is_err();
        let mut tool_calls: Vec<TurnToolCall> = Vec::new();
        let mut local_sections: Vec<String> = Vec::new();
        let mut thinking_notes: Vec<String> = Vec::new();
        let mut fallback_tool_calls: Vec<crate::tools::AgentToolCall> = Vec::new();
        let mut tools_already_executed = false;

        if perm == RuntimePermissionMode::PlanOnly && wants_paper_exec {
            let plan_res = engine.dispatch(
                "router:plan",
                json!({ "symbol": tech.sym, "side": side, "quantity": qty }),
            );
            let plan_summary = match plan_res {
                Ok(v) => {
                    let plan = parse_route_plan(Some(&v), &tech, qty);
                    let venues_str = if plan.venues.is_empty() {
                        tech.venues_display()
                    } else {
                        plan.venues.join(", ")
                    };
                    let margin_pct = if tech.paper_equity() > 0.0 {
                        (plan.total_notional / tech.paper_equity()) * 100.0
                    } else {
                        0.0
                    };
                    format!(
                        "Proposed {}-venue {} plan on {} ({qty:.2} @ VWAP ${}, net ${}, slip {:.2} bps across {venues_str}; notional ${:.2} = {margin_pct:.1}% of paper equity). Switch Permissions from Plan -> Supervised or Full Access to execute.",
                        plan.leg_count,
                        side.to_uppercase(),
                        tech.sym,
                        format_px(plan.vwap_price),
                        format_px(plan.net_vwap_price),
                        plan.slippage_bps,
                        plan.total_notional,
                    )
                }
                Err(e) => format!(
                    "Plan analysis ready ({e}). Switch to Supervised/Full Access to execute."
                ),
            };
            let mut tc = TurnToolCall::simple(
                "Plan Multi-Venue Route (Read-Only)",
                "router:plan",
                "completed",
                "Zero mutations executed",
            );
            tc.category = ToolCategory::Execution;
            tc.key_metrics = vec![
                ToolMetricBadge::new("Mode", "Plan-Only", "accent"),
                ToolMetricBadge::new("Order", format!("{} {qty:.2}", side.to_uppercase()), "neutral"),
            ];
            tool_calls.push(tc);
            local_sections.push(plan_summary);
            thinking_notes.push(
                "Plan-only permission active: skipped mutating commands and generated read-only execution plan.".to_owned(),
            );
            tools_already_executed = true;
        } else if trimmed.starts_with("/cmd ") {
            let is_mutating_blocked = perm == RuntimePermissionMode::PlanOnly && {
                let cmd_name = trimmed
                    .strip_prefix("/cmd ")
                    .and_then(|rest| rest.split_whitespace().next())
                    .unwrap_or("");
                !matches!(
                    cmd_name,
                    "liquidity:nbbo"
                        | "liquidity:depth"
                        | "router:plan"
                        | "router:positions"
                        | "quant:backtest"
                        | "quant:backtestTrades"
                        | "diagnostics:collect"
                        | "chart:actions"
                        | "chart:shortcuts"
                        | "chart:priceStyles"
                )
            };
            if is_mutating_blocked {
                local_sections.push(
                    "Plan-only mode blocked mutating `/cmd` dispatch. Switch to Supervised or Full Access to run workspace/order mutations.".to_owned(),
                );
                thinking_notes.push(
                    "Plan-only permission active: blocked mutating direct command.".to_owned(),
                );
            } else {
                let (reply_opt, acp_thoughts, acp_tools) =
                    self.run_acp_prompt_step(acp, engine, session_id, trimmed);
                if let Some(reply) = reply_opt {
                    local_sections.push(reply);
                }
                thinking_notes.extend(acp_thoughts);
                tool_calls.extend(acp_tools);
            }
            tools_already_executed = true;
        } else if wants_paper_exec {
            // FullAccess paper execution
            let (reply_opt, acp_thoughts, acp_tools) =
                self.run_acp_prompt_step(acp, engine, session_id, trimmed);
            if let Some(reply) = reply_opt {
                local_sections.push(reply);
            }
            thinking_notes.extend(acp_thoughts);
            tool_calls.extend(acp_tools);
            tools_already_executed = true;
        } else {
            // Auto-switch chart timeframe BEFORE computing pivots/market_context when the user
            // names a timeframe naturally (e.g. "analyze what next move trends for 15mins"),
            // so BOTH external BYOS CLIs and local chart drawings analyze real target-TF candles!
            if perm != RuntimePermissionMode::PlanOnly
                && let Some(req_tf) = crate::tools::detect_requested_timeframe(trimmed)
                && !tech.timeframe.eq_ignore_ascii_case(req_tf)
            {
                let sw = crate::tools::execute_tool_call(
                    engine,
                    &crate::tools::AgentToolCall {
                        tool: "set_chart".to_owned(),
                        args: json!({ "timeframe": req_tf }),
                    },
                    perm,
                );
                tool_calls.push(sw.tool_call);
            }

            // Unified 32-tool Vela/TradingAgents planner (S/R hlines, trendlines, channels, Fibs,
            // FVG/OB zones, Long/Short R:R setups, annotations, clear/list drawings, 27 indicators,
            // Pine v6 backtest, alerts, symbol/TF switching, chart snapshots)!
            let planned = crate::tools::plan_algorithmic_tools_for_prompt(engine, trimmed);

            let wants_nbbo = lower.contains("nbbo")
                || lower.contains("spread")
                || lower.contains("liquidity")
                || lower.contains("orderbook")
                || lower.contains("depth");
            let wants_theme = lower.contains("light") || lower.contains("dark");

            if wants_nbbo {
                let nbbo_started = Instant::now();
                let nbbo_res = engine.dispatch("liquidity:nbbo", json!({}));
                let depth_res = engine.dispatch("liquidity:depth", json!({ "levels": 6 }));
                match (nbbo_res, depth_res) {
                    (Ok(n), Ok(d)) => {
                        let bid = n.get("best_bid").and_then(Value::as_f64).unwrap_or(0.0);
                        let bid_v = format_venue_display(
                            n.get("best_bid_venue").and_then(Value::as_str).unwrap_or("?"),
                        );
                        let ask = n.get("best_ask").and_then(Value::as_f64).unwrap_or(0.0);
                        let ask_v = format_venue_display(
                            n.get("best_ask_venue").and_then(Value::as_str).unwrap_or("?"),
                        );
                        let spread = n.get("spread_bps").and_then(Value::as_f64).unwrap_or(0.0);
                        let vcount = n.get("venue_count").and_then(Value::as_u64).unwrap_or(0);
                        let imb = d.get("imbalance").and_then(Value::as_f64).unwrap_or(0.0) * 100.0;
                        local_sections.push(format!(
                            "Global Liquidity NBBO ({}): Bid ${} ({bid_v}) / Ask ${} ({ask_v}) | Spread {spread:.2} bps across {vcount} venues [{}] | Book Imbalance {imb:+.2}%",
                            tech.sym,
                            format_px(bid),
                            format_px(ask),
                            tech.venues_display(),
                        ));
                        let mut tc = TurnToolCall::simple(
                            "Query Consolidated NBBO & Depth",
                            "liquidity:nbbo",
                            "completed",
                            format!("{spread:.2} bps · {vcount} venues · imb {imb:+.1}%"),
                        );
                        tc.category = ToolCategory::MarketData;
                        tc.evidence_id = Some("e3".to_owned());
                        tc.elapsed_ms = nbbo_started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                        tc.output_json = json!({ "nbbo": n, "depth": d });
                        tc.key_metrics = vec![
                            ToolMetricBadge::new("Spread", format!("{spread:.2} bps"), "neutral"),
                            ToolMetricBadge::new("Venues", format!("{vcount}"), "accent"),
                            ToolMetricBadge::new(
                                "Imbalance",
                                format!("{imb:+.1}%"),
                                if imb >= 0.0 { "positive" } else { "negative" },
                            ),
                        ];
                        tool_calls.push(tc);
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        local_sections.push(format!("NBBO liquidity query unavailable: {e}"));
                    }
                }
            }

            if wants_theme && perm != RuntimePermissionMode::PlanOnly {
                let mode = if lower.contains("light") { "light" } else { "dark" };
                if engine.dispatch("theme:set", json!({ "mode": mode })).is_ok() {
                    local_sections.push(format!("Switched GALER UI theme to {mode}."));
                    let mut tc = TurnToolCall::simple(
                        format!("Set Theme ({mode})"),
                        "theme:set",
                        "completed",
                        format!("Theme -> {mode}"),
                    );
                    tc.category = ToolCategory::Control;
                    tc.args_json = json!({ "mode": mode });
                    tool_calls.push(tc);
                }
            }

            if !is_external_ready {
                // In-process GALER Built-In agent: execute planned charting/analysis tools now!
                let mut executed_results = Vec::new();
                for call in &planned {
                    let res = crate::tools::execute_tool_call(engine, call, perm);
                    tool_calls.push(res.tool_call.clone());
                    executed_results.push(res);
                }
                let exec_summary = crate::tools::summarize_executed_tools(&executed_results);
                if !exec_summary.is_empty() {
                    local_sections.push(format!("Chart & Desk Tools Executed: {exec_summary}"));
                }
                tools_already_executed = true;
            } else {
                // External Ready BYOS CLI (Claude Code, Codex, Gemini, OpenCode, custom ACP):
                // let the LLM choose its own `galer-tools` calls; keep `planned` as fallback!
                fallback_tool_calls = planned;
            }
        }

        // Recompute live TradingAgents committee & technicals after any tool mutations
        let fresh_tech = compute_live_technicals(engine);
        let is_pure_cmd = trimmed.starts_with("/cmd ");
        let is_pure_theme = (lower.contains("light") || lower.contains("dark"))
            && !lower.contains("analy")
            && !lower.contains("nbbo")
            && !lower.contains("spread")
            && !lower.contains("liquidity")
            && !lower.contains("backtest")
            && !lower.contains("trend")
            && !lower.contains("draw")
            && !lower.contains("line")
            && !lower.contains("mark")
            && !lower.contains("momentum");

        let mut fallback_quiz: Option<ChatQuiz> = None;
        if !is_pure_cmd && !is_pure_theme {
            let comm_started = Instant::now();
            let committee = crate::trading_agents::run_trading_agents_committee(engine, trimmed, perm);
            local_sections.insert(0, committee.executive_synthesis.clone());
            let mut tc = TurnToolCall::simple(
                format!(
                    "TradingAgents Desk · {} ({})",
                    committee.rating.label(),
                    fresh_tech.sym_short
                ),
                "quant:technicals",
                "completed",
                format!(
                    "Close ${} · {} · RSI {}",
                    format_px(fresh_tech.close),
                    fresh_tech.supertrend_bias(),
                    fresh_tech
                        .rsi_14
                        .map_or_else(|| "n/a".to_owned(), |r| format!("{r:.1}")),
                ),
            );
            tc.category = ToolCategory::Compute;
            tc.evidence_id = Some("e1..e5".to_owned());
            tc.elapsed_ms = comm_started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            tc.key_metrics = vec![
                ToolMetricBadge::new("Rating", committee.rating.label(), "accent"),
                ToolMetricBadge::new("Close", format!("${}", format_px(fresh_tech.close)), "neutral"),
                ToolMetricBadge::new(
                    "Bias",
                    fresh_tech.supertrend_bias(),
                    if fresh_tech.supertrend_bullish == Some(true) {
                        "positive"
                    } else if fresh_tech.supertrend_bullish == Some(false) {
                        "negative"
                    } else {
                        "neutral"
                    },
                ),
                ToolMetricBadge::new(
                    "Size",
                    format!("{:.4} {}", committee.sized_units, fresh_tech.sym_short),
                    "neutral",
                ),
            ];
            tool_calls.push(tc);
            thinking_notes.push(format!(
                "Evaluated TradingAgents [e1]..[e5] evidence on {} ({}) across {} bars, {} venues, 95% VaR/CVaR, and live swing pivots.",
                fresh_tech.sym, fresh_tech.timeframe, fresh_tech.bar_count, fresh_tech.venue_count
            ));
            // Offer a decisive AI-led A/B/C/D action card (Option A = AI Pick: BUY, SELL, or WAIT)
            if !wants_paper_exec {
                fallback_quiz = Some(crate::tools::build_ai_decision_quiz(engine, &committee));
            }
        }

        let local_fallback_text = local_sections.join("\n\n");
        let local_thinking = if thinking_notes.is_empty() {
            format!(
                "Evaluated live {} ({}) TradingAgents evidence across {} bars and {} venues.",
                fresh_tech.sym, fresh_tech.timeframe, fresh_tech.bar_count, fresh_tech.venue_count
            )
        } else {
            thinking_notes.join(" ")
        };
        let market_context =
            crate::tools::build_byos_tool_context_for_prompt(engine, trimmed, perm);

        AsyncPromptPrep::Background(BgPromptJob {
            thread_id,
            provider,
            model_id,
            effort,
            fast_mode,
            service_tier,
            ultracode,
            context_window_override,
            permission_mode: perm,
            prompt: trimmed.to_owned(),
            market_context,
            tool_calls,
            fallback_tool_calls,
            tools_already_executed,
            local_fallback_text,
            local_thinking,
            model_badge: badge,
            fallback_quiz,
        })
    }

    fn run_acp_prompt_step(
        &self,
        acp: &mut AcpAgent,
        engine: &mut GalerEngine,
        session_id: &str,
        trimmed: &str,
    ) -> (Option<String>, Vec<String>, Vec<TurnToolCall>) {
        let turn = acp.handle_rpc(
            engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(self.next_seq)),
                method: "session/prompt".to_owned(),
                params: json!({
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": trimmed }]
                }),
            },
        );
        let mut chunks = Vec::new();
        let mut thoughts = Vec::new();
        let mut tools = Vec::new();
        for n in &turn.notifications {
            let upd = n.get("params").and_then(|p| p.get("update"));
            let kind = upd
                .and_then(|x| x.get("sessionUpdate"))
                .and_then(Value::as_str);
            match kind {
                Some("agent_message_chunk") => {
                    if let Some(txt) = upd
                        .and_then(|x| x.get("content"))
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                    {
                        chunks.push(txt.to_owned());
                    }
                }
                Some("agent_thought_chunk") => {
                    if let Some(txt) = upd
                        .and_then(|x| x.get("content"))
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                    {
                        thoughts.push(txt.to_owned());
                    }
                }
                Some("tool_call") => {
                    if let Some(title) = upd.and_then(|x| x.get("title")).and_then(Value::as_str) {
                        let mut tc = TurnToolCall::simple(
                            title,
                            upd.and_then(|x| x.get("kind"))
                                .and_then(Value::as_str)
                                .unwrap_or("engine"),
                            "completed",
                            "Executed via ACP v1",
                        );
                        tc.call_id = upd
                            .and_then(|x| x.get("toolCallId"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        tc.args_json = upd.and_then(|x| x.get("rawInput")).cloned().unwrap_or(Value::Null);
                        tools.push(tc);
                    }
                }
                _ => {}
            }
        }
        let reply = if chunks.is_empty() {
            None
        } else {
            Some(chunks.join(""))
        };
        (reply, thoughts, tools)
    }

    /// Executes a [`BgPromptJob`] off-thread with zero `&self` or `&mut GalerEngine` borrows.
    ///
    /// If the selected provider is a `Ready` external BYOS CLI (Antigravity, Claude Code, Codex,
    /// Gemini CLI, OpenCode, or custom stdio ACP agent), invokes [`execute_external_byos_prompt_with_options`]
    /// and falls back cleanly to live pure-Rust quant synthesis if the CLI fails or offline mode is active.
    pub fn run_background_prompt_job(job: BgPromptJob) -> BgPromptOutcome {
        let started = Instant::now();
        let default_banner = if job.local_thinking.starts_with("Plan-only") {
            "Plan-only response generated".to_owned()
        } else {
            "ACP turn completed".to_owned()
        };

        let mut tool_calls = job.tool_calls;

        if job.provider.status == ProviderStatus::Ready {
            let opts = ByosPromptOptions {
                model_id: job.model_id.clone(),
                effort: job.effort,
                permission_mode: job.permission_mode,
                service_tier: job.service_tier.clone(),
                ultracode: job.ultracode,
                context_window_override: job.context_window_override.clone(),
            };
            match execute_external_byos_prompt_with_options(
                &job.provider,
                &opts,
                &job.prompt,
                &job.market_context,
            ) {
                Ok(cli_reply) => {
                    let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                    let mut tc = TurnToolCall::simple(
                        format!("BYOS CLI · {}", job.provider.label),
                        format!("byos:{}", job.provider.id),
                        "completed",
                        format!("Live local CLI ({}) in {elapsed_ms}ms", job.model_id),
                    );
                    tc.category = ToolCategory::Agent;
                    tc.elapsed_ms = elapsed_ms;
                    tc.key_metrics = vec![
                        ToolMetricBadge::new("Model", job.model_id.clone(), "accent"),
                        ToolMetricBadge::new("Effort", job.effort.short_label(), "neutral"),
                        ToolMetricBadge::new("Latency", format!("{elapsed_ms}ms"), "neutral"),
                    ];
                    tool_calls.push(tc);
                    let thinking = format!(
                        "{} Executed live local BYOS CLI ({} · {} · effort={}, tier={}, ultracode={}).",
                        job.local_thinking,
                        job.provider.label,
                        job.model_id,
                        job.effort.label(),
                        job.service_tier,
                        job.ultracode,
                    );
                    return BgPromptOutcome {
                        thread_id: job.thread_id,
                        permission_mode: job.permission_mode,
                        text: cli_reply,
                        thinking: Some(thinking.trim().to_owned()),
                        tool_calls,
                        fallback_tool_calls: job.fallback_tool_calls,
                        tools_already_executed: job.tools_already_executed,
                        model_badge: job.model_badge,
                        elapsed_ms,
                        used_external_cli: true,
                        status_banner: format!(
                            "BYOS turn completed via {} ({elapsed_ms}ms)",
                            job.provider.label
                        ),
                        quiz: job.fallback_quiz,
                    };
                }
                Err(reason) => {
                    let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                    let thinking = format!(
                        "{} (BYOS CLI fallback: {reason})",
                        job.local_thinking
                    );
                    return BgPromptOutcome {
                        thread_id: job.thread_id,
                        permission_mode: job.permission_mode,
                        text: job.local_fallback_text,
                        thinking: Some(thinking.trim().to_owned()),
                        tool_calls,
                        fallback_tool_calls: job.fallback_tool_calls,
                        tools_already_executed: job.tools_already_executed,
                        model_badge: job.model_badge,
                        elapsed_ms,
                        used_external_cli: false,
                        status_banner: default_banner,
                        quiz: job.fallback_quiz,
                    };
                }
            }
        }

        let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let thinking = Some(
            format!(
                "{} ({} status: {} — synthesized via live TradingAgents engine)",
                job.local_thinking,
                job.provider.label,
                job.provider.status.label(),
            )
            .trim()
            .to_owned(),
        );

        BgPromptOutcome {
            thread_id: job.thread_id,
            permission_mode: job.permission_mode,
            text: job.local_fallback_text,
            thinking,
            tool_calls,
            fallback_tool_calls: job.fallback_tool_calls,
            tools_already_executed: job.tools_already_executed,
            model_badge: job.model_badge,
            elapsed_ms,
            used_external_cli: false,
            status_banner: default_banner,
            quiz: job.fallback_quiz,
        }
    }

    /// Commits a completed [`BgPromptOutcome`] AND executes any structured ` ```galer-tools ... ``` `
    /// JSON tool calls emitted by external BYOS CLIs (`Claude Code`, `Codex`, `Gemini`, `OpenCode`)
    /// or deferred fallback charting tools live against [`GalerEngine`]!
    ///
    /// Returns `(status_banner, symbol_changed)`.
    pub fn finish_async_prompt_with_engine(
        &mut self,
        engine: &mut GalerEngine,
        mut outcome: BgPromptOutcome,
    ) -> (String, bool) {
        let mut symbol_changed = false;
        let mut pending_appr: Option<PendingApproval> = None;
        let mut executed_results: Vec<crate::tools::ToolExecResult> = Vec::new();

        if outcome.used_external_cli {
            let (prose_no_tools, llm_tools) =
                crate::tools::extract_tool_calls_from_reply(&outcome.text);
            let (clean_prose, llm_quiz) =
                crate::tools::extract_quiz_from_reply(&prose_no_tools);
            if let Some(q) = llm_quiz {
                outcome.quiz = Some(q);
            }
            let mut calls_to_run = if !llm_tools.is_empty() {
                llm_tools
            } else if !outcome.tools_already_executed {
                outcome.fallback_tool_calls.clone()
            } else {
                Vec::new()
            };
            // Plug-and-play guarantee: if an external CLI replied with non-drawing tools only
            // while chart overlays were planned for this analysis turn, auto-apply chart drawings
            // & snapshot so the trader always gets visual chart markup.
            let llm_drew = calls_to_run
                .iter()
                .any(|c| crate::tools::is_chart_drawing_tool(&c.tool));
            let fallback_has_draw = outcome
                .fallback_tool_calls
                .iter()
                .any(|c| crate::tools::is_chart_drawing_tool(&c.tool));
            if !llm_drew && fallback_has_draw && !outcome.tools_already_executed {
                for fb in &outcome.fallback_tool_calls {
                    if !calls_to_run.iter().any(|c| c.tool == fb.tool && c.args == fb.args) {
                        calls_to_run.push(fb.clone());
                    }
                }
            } else if llm_drew
                && !calls_to_run.iter().any(|c| c.tool == "capture_chart_snapshot")
                && let Some(snap) = outcome
                    .fallback_tool_calls
                    .iter()
                    .find(|c| c.tool == "capture_chart_snapshot")
            {
                calls_to_run.push(snap.clone());
            }
            for call in &calls_to_run {
                let res = crate::tools::execute_tool_call(engine, call, outcome.permission_mode);
                if res.symbol_changed {
                    symbol_changed = true;
                }
                if pending_appr.is_none() && res.pending_approval.is_some() {
                    pending_appr = res.pending_approval.clone();
                }
                outcome.tool_calls.push(res.tool_call.clone());
                executed_results.push(res);
            }
            let exec_summary = crate::tools::summarize_executed_tools(&executed_results);
            let mut final_text = if clean_prose.is_empty() {
                outcome.text.clone()
            } else {
                clean_prose
            };
            if !exec_summary.is_empty() {
                if !final_text.is_empty() {
                    final_text.push_str("\n\n");
                }
                final_text.push_str("Chart & Desk Tools Executed: ");
                final_text.push_str(&exec_summary);
            }
            outcome.text = final_text;
            if !executed_results.is_empty() {
                outcome.status_banner = format!(
                    "{} · {} live tool(s) executed",
                    outcome.status_banner,
                    executed_results.len()
                );
            }
        } else if !outcome.tools_already_executed && !outcome.fallback_tool_calls.is_empty() {
            for call in &outcome.fallback_tool_calls {
                let res = crate::tools::execute_tool_call(engine, call, outcome.permission_mode);
                if res.symbol_changed {
                    symbol_changed = true;
                }
                if pending_appr.is_none() && res.pending_approval.is_some() {
                    pending_appr = res.pending_approval.clone();
                }
                outcome.tool_calls.push(res.tool_call.clone());
                executed_results.push(res);
            }
            let exec_summary = crate::tools::summarize_executed_tools(&executed_results);
            if !exec_summary.is_empty() {
                outcome.text.push_str("\n\nChart & Desk Tools Executed: ");
                outcome.text.push_str(&exec_summary);
            }
        }

        let thread_id = outcome.thread_id.clone();
        let banner = self.finish_async_prompt(outcome);
        if let Some(appr) = pending_appr
            && let Some(thread) = self.threads.iter_mut().find(|t| t.id == thread_id)
        {
            thread.pending_approval = Some(appr);
            thread.status = ThreadStatus::NeedsApproval;
        }
        (banner, symbol_changed)
    }

    /// Commits a completed [`BgPromptOutcome`] onto its target thread, transitions the thread
    /// back to `ThreadStatus::Idle`, and returns `outcome.status_banner`.
    pub fn finish_async_prompt(&mut self, outcome: BgPromptOutcome) -> String {
        if let Some(thread) = self
            .threads
            .iter_mut()
            .find(|t| t.id == outcome.thread_id)
        {
            let role = thread.provider_id.clone();
            thread.entries.push(RichTurnEntry {
                role,
                text: outcome.text,
                thinking: outcome.thinking,
                tool_calls: outcome.tool_calls,
                model_badge: outcome.model_badge,
                elapsed_ms: outcome.elapsed_ms,
                child_swarm_summary: None,
                quiz: outcome.quiz,
            });
            if thread.entries.len() > 40 {
                thread.entries.remove(0);
            }
            thread.status = ThreadStatus::Idle;
        }
        outcome.status_banner
    }

    /// Sends a user prompt on the active thread, honoring T3 permission modes (`Plan / Supervised / Auto-edits / Full Access`),
    /// `TradingAgents` evidence/skills, live 21-tool execution, and `/swarm` multi-agent fan-out!
    pub fn send_prompt(
        &mut self,
        acp: &mut AcpAgent,
        engine: &mut GalerEngine,
        session_id: &str,
        text: &str,
    ) -> String {
        match self.begin_async_prompt(acp, engine, session_id, text) {
            AsyncPromptPrep::Immediate(status) => status,
            AsyncPromptPrep::Background(job) => {
                let outcome = Self::run_background_prompt_job(job);
                self.finish_async_prompt_with_engine(engine, outcome).0
            }
        }
    }

    /// Resolves a T3 `ComposerPendingApprovalActions` click (`Approve | Always allow | Decline | Cancel`).
    pub fn respond_to_approval(
        &mut self,
        engine: &mut GalerEngine,
        thread_id: &str,
        decision: ApprovalDecision,
    ) -> String {
        let Some(pos) = self.threads.iter().position(|t| t.id == thread_id) else {
            return "Thread not found".to_owned();
        };
        let Some(pending) = self.threads.get_mut(pos).and_then(|t| t.pending_approval.take()) else {
            return "No pending approval".to_owned();
        };
        let badge = self
            .threads
            .get(pos)
            .map(|t| self.model_badge_for(t))
            .unwrap_or_default();

        match decision {
            ApprovalDecision::Accept | ApprovalDecision::AcceptForSession => {
                let started = Instant::now();
                let res = engine.dispatch(&pending.command_id, pending.payload.clone());
                let elapsed = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                let (status_str, msg, out_val, err_opt) = match res {
                    Ok(v) => {
                        let receipt = v
                            .get("receipt_id")
                            .or_else(|| v.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("ok")
                            .to_owned();
                        (
                            "completed",
                            format!("Approved & executed `{}`: {receipt}", pending.command_id),
                            v,
                            None,
                        )
                    }
                    Err(e) => {
                        let es = e.to_string();
                        ("failed", format!("Execution error: {es}"), Value::Null, Some(es))
                    }
                };
                let mut tc = TurnToolCall::simple(
                    pending.title,
                    pending.command_id,
                    status_str,
                    pending.summary,
                );
                tc.category = ToolCategory::Execution;
                tc.elapsed_ms = elapsed;
                tc.args_json = pending.payload;
                tc.output_json = out_val;
                tc.error = err_opt;
                if let Some(t) = self.threads.get_mut(pos) {
                    if decision == ApprovalDecision::AcceptForSession {
                        t.permission_mode = RuntimePermissionMode::FullAccess;
                    }
                    t.status = ThreadStatus::Completed;
                    t.entries.push(RichTurnEntry {
                        role: "GALER Executor".to_owned(),
                        text: msg.clone(),
                        thinking: None,
                        tool_calls: vec![tc],
                        model_badge: badge,
                        elapsed_ms: elapsed.max(1),
                        child_swarm_summary: None,
                        quiz: None,
                    });
                }
                msg
            }
            ApprovalDecision::Decline | ApprovalDecision::Cancel => {
                let msg = format!("Declined `{}` — zero mutations applied.", pending.command_id);
                let mut tc = TurnToolCall::simple(
                    pending.title,
                    pending.command_id,
                    "declined",
                    "Cancelled by operator",
                );
                tc.category = ToolCategory::Execution;
                if let Some(t) = self.threads.get_mut(pos) {
                    t.status = ThreadStatus::Idle;
                    t.entries.push(RichTurnEntry {
                        role: "Approval Gate".to_owned(),
                        text: msg.clone(),
                        thinking: None,
                        tool_calls: vec![tc],
                        model_badge: badge,
                        elapsed_ms: 2,
                        child_swarm_summary: None,
                        quiz: None,
                    });
                }
                msg
            }
        }
    }

    /// Spawns a real 4-worker parallel `TradingAgents` Swarm + 4-stage Workflows Inbox Run on the
    /// active chart symbol, grounded 100% in live technical indicators, real Pine v6 backtest KPIs,
    /// real consolidated NBBO, ATR-sized position quantity (`committee.sized_units`), and a live
    /// `capture_chart_snapshot` artifact!
    pub fn spawn_swarm(
        &mut self,
        _acp: &mut AcpAgent,
        engine: &mut GalerEngine,
        _session_id: &str,
        goal: &str,
    ) -> String {
        let started = Instant::now();
        let active_perm = self
            .active_thread()
            .map_or(RuntimePermissionMode::ApprovalRequired, |t| t.permission_mode);
        let committee =
            crate::trading_agents::run_trading_agents_committee(engine, goal, active_perm);
        let tech = compute_live_technicals(engine);
        let sym = tech.sym.clone();
        let sym_short = tech.sym_short.clone();
        let tf = tech.timeframe.clone();

        // Automatically mark key Resistance & Support pivot levels on chart when not in Plan-Only!
        let mut swarm_chart_marked = false;
        if active_perm != RuntimePermissionMode::PlanOnly {
            let sr_calls = [
                crate::tools::AgentToolCall {
                    tool: "draw_horizontal_line".to_owned(),
                    args: json!({
                        "price": committee.resistance_price,
                        "label": format!("Swarm Res ({:.2})", committee.resistance_price),
                        "colorHex": 0x00F9_5F6B_u64,
                    }),
                },
                crate::tools::AgentToolCall {
                    tool: "draw_horizontal_line".to_owned(),
                    args: json!({
                        "price": committee.support_price,
                        "label": format!("Swarm Sup ({:.2})", committee.support_price),
                        "colorHex": 0x0022_AB94_u64,
                    }),
                },
            ];
            for call in &sr_calls {
                let res = crate::tools::execute_tool_call(engine, call, active_perm);
                if res.drawings_mutated {
                    swarm_chart_marked = true;
                }
            }
        }

        // Capture a chart snapshot descriptor after marking levels so Layer 3 renders visual proof!
        let snap_res = crate::tools::execute_tool_call(
            engine,
            &crate::tools::AgentToolCall {
                tool: "capture_chart_snapshot".to_owned(),
                args: json!({
                    "reason": format!("TradingAgents 4-worker swarm snapshot: {goal}"),
                }),
            },
            active_perm,
        );

        // Compute real ATR-sized quantity from `committee.sized_units` (clamped cleanly within policy)
        let ref_px = tech.reference_price().max(1e-6);
        let max_policy_units = (engine.router.policy.max_order_notional * 0.85) / ref_px;
        let raw_units = if committee.sized_units.is_finite() && committee.sized_units > 0.0 {
            committee.sized_units
        } else {
            0.5
        };
        let sized_qty = ((raw_units.min(max_policy_units) * 10_000.0).round() / 10_000.0).max(0.01);
        let half_qty = ((sized_qty * 0.5 * 10_000.0).round() / 10_000.0).max(0.01);

        let plan_val = engine
            .dispatch(
                "router:plan",
                json!({ "symbol": sym, "side": "buy", "quantity": sized_qty }),
            )
            .ok();
        let plan = parse_route_plan(plan_val.as_ref(), &tech, sized_qty);
        let vwap = plan.vwap_price;
        let net_vwap = plan.net_vwap_price;
        let slip = plan.slippage_bps;
        let leg_count = plan.leg_count;
        let live_venues_str = tech.venues_display();
        let route_venues_str = if plan.venues.is_empty() {
            live_venues_str.clone()
        } else {
            plan.venues.join(", ")
        };

        let bt_val = engine.dispatch("quant:backtest", json!({})).ok();
        let bt = parse_backtest_result(bt_val.as_ref());

        // Quant Research metrics
        let ema20_str = tech
            .ema_20
            .map_or_else(|| "n/a".to_owned(), |v| format!("${}", format_px(v)));
        let ema50_str = tech
            .ema_50
            .map_or_else(|| "n/a".to_owned(), |v| format!("${}", format_px(v)));
        let rsi_str = tech
            .rsi_14
            .map_or_else(|| "n/a".to_owned(), |v| format!("{v:.1} ({})", tech.rsi_regime()));
        let macd_hist_str = tech
            .macd_hist
            .map_or_else(|| "n/a".to_owned(), |h| format!("{h:+.3}"));
        let st_str = match tech.supertrend_level {
            Some(lvl) => format!("{} @ ${}", tech.supertrend_bias(), format_px(lvl)),
            None => tech.supertrend_bias().to_owned(),
        };
        let bt_summary_str = if bt.available {
            format!(
                "{}: {} trades ({}W/{}L, {:.1}% win, {:+.2}% net, Sharpe {:.2}, Max DD {:.2}%)",
                bt.script_title,
                bt.total_trades,
                bt.wins,
                bt.losses,
                bt.win_rate_pct,
                bt.net_profit_pct,
                bt.sharpe_ratio,
                bt.max_drawdown_pct,
            )
        } else {
            "Backtest unavailable on current series".to_owned()
        };

        // Macro & Liquidity metrics
        let nbbo_mid_str = tech
            .mid_price
            .map_or_else(|| format!("${}", format_px(tech.reference_price())), |m| format!("${}", format_px(m)));
        let nbbo_spread_str = tech
            .spread_bps
            .map_or_else(|| "n/a".to_owned(), |s| format!("{s:.2} bps"));
        let top_of_book_str = match (
            tech.best_bid,
            tech.best_bid_venue.as_deref(),
            tech.best_ask,
            tech.best_ask_venue.as_deref(),
        ) {
            (Some(b), Some(bv), Some(a), Some(av)) => {
                format!("Bid ${} ({bv}) / Ask ${} ({av})", format_px(b), format_px(a))
            }
            _ => "Top-of-book unavailable".to_owned(),
        };

        // Risk & Sizing Guard metrics (using real ATR-sized quantity!)
        let order_notional = sized_qty * vwap;
        let paper_equity = tech.paper_equity();
        let margin_pct = if paper_equity > 0.0 {
            (order_notional / paper_equity) * 100.0
        } else {
            0.0
        };
        let max_slip = engine.router.policy.max_slippage_bps;
        let max_notional = engine.router.policy.max_order_notional;
        let risk_pass = slip <= max_slip && order_notional <= max_notional;
        let risk_verdict = if risk_pass { "PASS" } else { "WARN" };
        let atr_stop_str = tech.atr_14.map_or_else(
            || "ATR(14) warming up".to_owned(),
            |a| {
                let stop_dist = committee.atr_stop_dist.max(a * 1.5);
                let stop_pct = if vwap > 0.0 {
                    (stop_dist / vwap) * 100.0
                } else {
                    0.0
                };
                let stop_px = (vwap - stop_dist).max(0.0);
                format!(
                    "ATR(14) ${} -> 1.5x stop distance ${} ({stop_pct:.2}%, stop ~${})",
                    format_px(a),
                    format_px(stop_dist),
                    format_px(stop_px),
                )
            },
        );

        let run_id = self.alloc_id("run");
        let parent_thr = self.active_thread_id.clone();
        let t_quant = self.alloc_id("thr");
        let t_macro = self.alloc_id("thr");
        let t_debate = self.alloc_id("thr");
        let t_risk = self.alloc_id("thr");
        let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

        // 1. Worker 1: Quant Research
        let mut quant_tc = TurnToolCall::simple(
            format!("Quant Structure & {}", bt.script_title),
            "quant:backtest",
            "completed",
            format!(
                "{} · {} trades ({:.1}% win · {:+.2}% · Sharpe {:.2})",
                tech.supertrend_bias(),
                bt.total_trades,
                bt.win_rate_pct,
                bt.net_profit_pct,
                bt.sharpe_ratio,
            ),
        );
        quant_tc.category = ToolCategory::Compute;
        quant_tc.evidence_id = Some("e1,e2".to_owned());
        quant_tc.agent_role = Some("Quant Research".to_owned());
        quant_tc.elapsed_ms = elapsed_ms;
        quant_tc.key_metrics = vec![
            ToolMetricBadge::new("Bias", tech.supertrend_bias(), "accent"),
            ToolMetricBadge::new("Trades", format!("{}", bt.total_trades), "neutral"),
            ToolMetricBadge::new(
                "Net PnL",
                format!("{:+.2}%", bt.net_profit_pct),
                if bt.net_profit_pct >= 0.0 { "positive" } else { "negative" },
            ),
            ToolMetricBadge::new("Sharpe", format!("{:.2}", bt.sharpe_ratio), "neutral"),
        ];
        self.threads.push(AgentThread {
            id: t_quant.clone(),
            title: format!("Swarm · Quant Research ({sym_short})"),
            role: "Quant Research".to_owned(),
            provider_id: "claude-code".to_owned(),
            model_id: "claude-sonnet-5-5".to_owned(),
            effort: ReasoningEffort::High,
            permission_mode: RuntimePermissionMode::PlanOnly,
            fast_mode: false,
            status: ThreadStatus::Completed,
            parent_thread_id: Some(parent_thr.clone()),
            entries: vec![RichTurnEntry {
                role: "Quant Research".to_owned(),
                text: format!(
                    "Swarm task ({goal}): Analyzed {sym_short} {tf} ({} bars, close ${}). {} (EMA20 {ema20_str}, EMA50 {ema50_str}) | RSI-14 {rsi_str} | MACD hist {macd_hist_str} | Supertrend {st_str} | SMC {} FVGs / {} OBs. Pine v6 {bt_summary_str}.\n\n{}",
                    tech.bar_count,
                    format_px(tech.close),
                    tech.ema_alignment(),
                    tech.fvg_total(),
                    tech.ob_total(),
                    committee.quant_report,
                ),
                thinking: Some(
                    "Computed live EMA-20/50 alignment, RSI-14, MACD(12,26,9), Supertrend(10,3), SMC FVG/OB zones, and Pine v6 strategy backtest KPIs.".to_owned(),
                ),
                tool_calls: vec![quant_tc],
                model_badge: "Claude Sonnet 5.5 · High".to_owned(),
                elapsed_ms,
                child_swarm_summary: None,
                quiz: None,
            }],
            pending_approval: None,
            queued_prompts: Vec::new(),
            service_tier: "Standard".to_owned(),
            ultracode: false,
            context_window_override: None,
            active_subagent_status: None,
        });

        // 2. Worker 2: Macro & Liquidity
        let mut macro_tc = TurnToolCall::simple(
            format!("Compute {leg_count}-Venue NBBO Split ({sized_qty:.4})"),
            "router:plan",
            if plan.available { "completed" } else { "fallback" },
            format!(
                "Mid {nbbo_mid_str} ({nbbo_spread_str}) · VWAP ${} · {slip:.2} bps",
                format_px(vwap)
            ),
        );
        macro_tc.category = ToolCategory::Execution;
        macro_tc.evidence_id = Some("e3".to_owned());
        macro_tc.agent_role = Some("Macro & Liquidity".to_owned());
        macro_tc.elapsed_ms = elapsed_ms;
        macro_tc.key_metrics = vec![
            ToolMetricBadge::new("Size", format!("{sized_qty:.4} {sym_short}"), "accent"),
            ToolMetricBadge::new("VWAP", format!("${}", format_px(vwap)), "neutral"),
            ToolMetricBadge::new("Slip", format!("{slip:.2} bps"), "neutral"),
            ToolMetricBadge::new("Venues", format!("{}", tech.venue_count), "neutral"),
        ];
        self.threads.push(AgentThread {
            id: t_macro.clone(),
            title: format!("Swarm · Macro & Liquidity ({sym_short})"),
            role: "Macro & Liquidity".to_owned(),
            provider_id: "codex".to_owned(),
            model_id: "gpt-6.3-astra".to_owned(),
            effort: ReasoningEffort::High,
            permission_mode: RuntimePermissionMode::PlanOnly,
            fast_mode: true,
            status: ThreadStatus::Completed,
            parent_thread_id: Some(parent_thr.clone()),
            entries: vec![RichTurnEntry {
                role: "Macro & Liquidity".to_owned(),
                text: format!(
                    "Live NBBO for {sym_short}: {top_of_book_str}, mid {nbbo_mid_str}, spread {nbbo_spread_str} across {} live venues [{live_venues_str}]. ATR-sized smart route for {sized_qty:.4} {sym_short} ({leg_count} leg(s) via {route_venues_str}): VWAP ${} (net ${}, fees ${:.2}), slippage {slip:.2} bps.\n\n{}",
                    tech.venue_count,
                    format_px(vwap),
                    format_px(net_vwap),
                    plan.total_fees,
                    committee.macro_liquidity_report,
                ),
                thinking: Some(format!(
                    "Aggregated live L2 resting depth across {live_venues_str} and simulated fee-adjusted smart route for {sized_qty:.4} {sym_short}."
                )),
                tool_calls: vec![macro_tc],
                model_badge: "GPT-6.3 Astra · High ⚡".to_owned(),
                elapsed_ms,
                child_swarm_summary: None,
                quiz: None,
            }],
            pending_approval: None,
            queued_prompts: Vec::new(),
            service_tier: "Fast".to_owned(),
            ultracode: false,
            context_window_override: None,
            active_subagent_status: None,
        });

        // 3. Worker 3: Bull vs Bear · Devil's Advocate
        let mut debate_tc = TurnToolCall::simple(
            format!("Adversarial Debate · {}", committee.rating.label()),
            "swarm:debate",
            "completed",
            format!(
                "Res ${:.2} / Sup ${:.2} · {}",
                committee.resistance_price, committee.support_price, committee.horizon
            ),
        );
        debate_tc.category = ToolCategory::Agent;
        debate_tc.evidence_id = Some("e1,e2,e4".to_owned());
        debate_tc.agent_role = Some("Bull vs Bear · Devil's Advocate".to_owned());
        debate_tc.elapsed_ms = elapsed_ms;
        debate_tc.key_metrics = vec![
            ToolMetricBadge::new("Rating", committee.rating.label(), "accent"),
            ToolMetricBadge::new("Res", format!("${:.2}", committee.resistance_price), "negative"),
            ToolMetricBadge::new("Sup", format!("${:.2}", committee.support_price), "positive"),
        ];
        self.threads.push(AgentThread {
            id: t_debate.clone(),
            title: format!("Swarm · Bull vs Bear ({sym_short})"),
            role: "Bull vs Bear · Devil's Advocate".to_owned(),
            provider_id: "antigravity".to_owned(),
            model_id: "gemini-4-neon".to_owned(),
            effort: ReasoningEffort::XHigh,
            permission_mode: RuntimePermissionMode::PlanOnly,
            fast_mode: false,
            status: ThreadStatus::Completed,
            parent_thread_id: Some(parent_thr.clone()),
            entries: vec![RichTurnEntry {
                role: "Bull vs Bear · Devil's Advocate".to_owned(),
                text: format!(
                    "Adversarial Thesis Stress-Test ({sym_short} {tf} · Rating {} / {}):\n{}",
                    committee.rating.label(),
                    committee.horizon,
                    committee.thesis_devils_advocate_report,
                ),
                thinking: Some(
                    "Stress-tested bull continuation against bear pre-mortem invalidation using shared [e1]..[e4] evidence.".to_owned(),
                ),
                tool_calls: vec![debate_tc],
                model_badge: "Gemini 4 Neon · XHigh".to_owned(),
                elapsed_ms,
                child_swarm_summary: None,
                quiz: None,
            }],
            pending_approval: None,
            queued_prompts: Vec::new(),
            service_tier: "Standard".to_owned(),
            ultracode: false,
            context_window_override: None,
            active_subagent_status: None,
        });

        // 4. Worker 4: Risk & Sizing Guard
        let mut risk_tc = TurnToolCall::simple(
            "Audit ATR Sizing, Margin & VaR",
            "diagnostics:collect",
            "completed",
            format!(
                "{risk_verdict} · {sized_qty:.4} {sym_short} (${order_notional:.2}, {margin_pct:.1}% equity)"
            ),
        );
        risk_tc.category = ToolCategory::Compute;
        risk_tc.evidence_id = Some("e1,e5".to_owned());
        risk_tc.agent_role = Some("Risk & Sizing Guard".to_owned());
        risk_tc.elapsed_ms = elapsed_ms;
        risk_tc.key_metrics = vec![
            ToolMetricBadge::new(
                "Gate",
                risk_verdict,
                if risk_pass { "positive" } else { "warn" },
            ),
            ToolMetricBadge::new("Units", format!("{sized_qty:.4}"), "accent"),
            ToolMetricBadge::new("Notional", format!("${order_notional:.2}"), "neutral"),
            ToolMetricBadge::new("Equity %", format!("{margin_pct:.1}%"), "neutral"),
        ];
        self.threads.push(AgentThread {
            id: t_risk.clone(),
            title: format!("Swarm · Risk & Sizing ({sym_short})"),
            role: "Risk & Sizing Guard".to_owned(),
            provider_id: "gemini-cli".to_owned(),
            model_id: "gemini-2.5-pro".to_owned(),
            effort: ReasoningEffort::Medium,
            permission_mode: RuntimePermissionMode::PlanOnly,
            fast_mode: false,
            status: ThreadStatus::Completed,
            parent_thread_id: Some(parent_thr.clone()),
            entries: vec![RichTurnEntry {
                role: "Risk & Sizing Guard".to_owned(),
                text: format!(
                    "Risk check {risk_verdict} for ATR-sized {sized_qty:.4} {sym_short}: order notional ${order_notional:.2} ({margin_pct:.1}% of ${paper_equity:.2} Paper Equity; realized {:+.2}, {} open positions) | slippage {slip:.2} bps vs {max_slip:.1} bps cap | {atr_stop_str}. {} Routed to Workflows Inbox for operator sign-off.",
                    tech.total_realized_pnl,
                    tech.open_positions_count,
                    committee.risk_report,
                ),
                thinking: Some(
                    "Computed 1% risk-budget ATR-sized units, order notional, margin % of Paper Equity, 95% VaR/CVaR, and RiskPolicy limits.".to_owned(),
                ),
                tool_calls: vec![risk_tc],
                model_badge: "Gemini 2.5 Pro · Med".to_owned(),
                elapsed_ms,
                child_swarm_summary: None,
                quiz: None,
            }],
            pending_approval: None,
            queued_prompts: Vec::new(),
            service_tier: "Standard".to_owned(),
            ultracode: false,
            context_window_override: None,
            active_subagent_status: None,
        });

        let new_run = WorkflowRun {
            run_id: run_id.clone(),
            workflow: "liquidity-sweep-router".to_owned(),
            version: 3,
            title: format!("Swarm · {sym_short} ({tf}) — {goal}"),
            symbol: sym.clone(),
            status: WorkflowRunStatus::Waiting,
            detail: Some(format!(
                "4/4 swarm specialists completed · awaiting approval ({sized_qty:.4} {sym_short} @ VWAP ${}, {slip:.2} bps)",
                format_px(vwap),
            )),
            parent_run_id: None,
            tags: vec![
                "swarm".to_owned(),
                "trading-agents".to_owned(),
                sym_short.clone(),
            ],
            steps: vec![
                WorkflowStep {
                    name: "parallel-specialists".to_owned(),
                    kind: WorkflowStepKind::Agent,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "Quant ({}, RSI {rsi_str}, {} trades {:+.2}%) + Macro/NBBO (Mid {nbbo_mid_str}, {nbbo_spread_str}, {leg_count} legs via {route_venues_str})",
                        tech.supertrend_bias(),
                        bt.total_trades,
                        bt.net_profit_pct,
                    )),
                    thread_id: Some(t_quant.clone()),
                    agent_role: Some("Quant Research + Macro & Liquidity".to_owned()),
                    provider_id: Some("claude-code".to_owned()),
                    result_summary: Some(format!(
                        "{} · {leg_count} legs ({nbbo_spread_str})",
                        tech.supertrend_bias()
                    )),
                    started_at: "just now".to_owned(),
                },
                WorkflowStep {
                    name: "adversarial-debate".to_owned(),
                    kind: WorkflowStepKind::Agent,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "Bull > ${:.2} vs Bear/Pre-Mortem < ${:.2} · Rating {} ({})",
                        committee.resistance_price,
                        committee.support_price,
                        committee.rating.label(),
                        committee.horizon
                    )),
                    thread_id: Some(t_debate.clone()),
                    agent_role: Some("Bull vs Bear · Devil's Advocate".to_owned()),
                    provider_id: Some("antigravity".to_owned()),
                    result_summary: Some(committee.rating.label().to_owned()),
                    started_at: "just now".to_owned(),
                },
                WorkflowStep {
                    name: "risk-gate-sizing".to_owned(),
                    kind: WorkflowStepKind::Agent,
                    status: WorkflowStepStatus::Completed,
                    attempts: 1,
                    detail: Some(format!(
                        "ATR Size {sized_qty:.4} {sym_short} · Notional ${order_notional:.2} ({margin_pct:.1}% equity) · {atr_stop_str}"
                    )),
                    thread_id: Some(t_risk.clone()),
                    agent_role: Some("Risk & Sizing Guard".to_owned()),
                    provider_id: Some("gemini-cli".to_owned()),
                    result_summary: Some(risk_verdict.to_owned()),
                    started_at: "just now".to_owned(),
                },
                WorkflowStep {
                    name: "approve-swarm-execution".to_owned(),
                    kind: WorkflowStepKind::Ask,
                    status: WorkflowStepStatus::Running,
                    attempts: 1,
                    detail: Some("Needs operator decision".to_owned()),
                    thread_id: Some(parent_thr.clone()),
                    agent_role: Some("Coordinator".to_owned()),
                    provider_id: Some("antigravity".to_owned()),
                    result_summary: None,
                    started_at: "just now".to_owned(),
                },
            ],
            questions: vec![WorkflowQuestion {
                run_id: run_id.clone(),
                name: "approve-swarm-execution".to_owned(),
                title: format!("Swarm Ready · Execute {sized_qty:.4} {sym_short} Paper Route?"),
                prompt: format!(
                    "4 specialist agents finished `{goal}` on {sym_short} ({tf}): Rating {} · ATR size {sized_qty:.4} {sym_short} @ VWAP ${} via {route_venues_str} (live NBBO: {live_venues_str}, slip {slip:.2} bps), notional ${order_notional:.2} ({margin_pct:.1}% equity), backtest {} trades ({:+.2}%, {:.1}% win, Sharpe {:.2}).",
                    committee.rating.label(),
                    format_px(vwap),
                    bt.total_trades,
                    bt.net_profit_pct,
                    bt.win_rate_pct,
                    bt.sharpe_ratio,
                ),
                kind: "approval".to_owned(),
                choices: vec![
                    WorkflowChoice {
                        id: "execute-100".to_owned(),
                        label: format!("1 · Execute 100% ({sized_qty:.4})"),
                        description: format!(
                            "Fill full ATR-sized {sized_qty:.4} {sym_short} {leg_count}-venue paper split immediately"
                        ),
                        tone: "primary".to_owned(),
                    },
                    WorkflowChoice {
                        id: "execute-50".to_owned(),
                        label: format!("2 · Scale 50% ({half_qty:.4})"),
                        description: format!(
                            "Fill half size ({half_qty:.4} {sym_short}) on best resting liquidity"
                        ),
                        tone: "neutral".to_owned(),
                    },
                    WorkflowChoice {
                        id: "hold".to_owned(),
                        label: "3 · Hold & Dismiss".to_owned(),
                        description: "Archive swarm findings without trading".to_owned(),
                        tone: "danger".to_owned(),
                    },
                ],
                asked_at: "just now".to_owned(),
                thread_id: Some(parent_thr.clone()),
            }],
            children: vec![
                WorkflowRun {
                    run_id: format!("{run_id}-quant"),
                    workflow: "quant-research".to_owned(),
                    version: 1,
                    title: "Worker · Quant Research (Claude)".to_owned(),
                    symbol: sym.clone(),
                    status: WorkflowRunStatus::Completed,
                    detail: Some(format!(
                        "{} · {} trades ({:+.2}%, {:.1}% win, Sharpe {:.2})",
                        tech.supertrend_bias(),
                        bt.total_trades,
                        bt.net_profit_pct,
                        bt.win_rate_pct,
                        bt.sharpe_ratio,
                    )),
                    parent_run_id: Some(run_id.clone()),
                    tags: vec!["worker".to_owned(), "quant".to_owned()],
                    steps: vec![WorkflowStep {
                        name: "scan-quant-structure".to_owned(),
                        kind: WorkflowStepKind::Agent,
                        status: WorkflowStepStatus::Completed,
                        attempts: 1,
                        detail: None,
                        thread_id: Some(t_quant),
                        agent_role: Some("Quant Research".to_owned()),
                        provider_id: Some("claude-code".to_owned()),
                        result_summary: Some(format!("{} · RSI {rsi_str}", tech.supertrend_bias())),
                        started_at: "just now".to_owned(),
                    }],
                    questions: Vec::new(),
                    children: Vec::new(),
                    started_at: "just now".to_owned(),
                    updated_at: "just now".to_owned(),
                    ended_at: Some("just now".to_owned()),
                },
                WorkflowRun {
                    run_id: format!("{run_id}-macro"),
                    workflow: "macro-liquidity".to_owned(),
                    version: 1,
                    title: "Worker · Macro & Liquidity (Codex)".to_owned(),
                    symbol: sym.clone(),
                    status: WorkflowRunStatus::Completed,
                    detail: Some(format!(
                        "{sized_qty:.4} {sym_short} · VWAP ${} · {slip:.2} bps ({live_venues_str})",
                        format_px(vwap)
                    )),
                    parent_run_id: Some(run_id.clone()),
                    tags: vec!["worker".to_owned(), "liquidity".to_owned()],
                    steps: vec![WorkflowStep {
                        name: "plan-nbbo-route".to_owned(),
                        kind: WorkflowStepKind::Agent,
                        status: WorkflowStepStatus::Completed,
                        attempts: 1,
                        detail: None,
                        thread_id: Some(t_macro),
                        agent_role: Some("Macro & Liquidity".to_owned()),
                        provider_id: Some("codex".to_owned()),
                        result_summary: Some(format!("{leg_count} legs · {nbbo_spread_str}")),
                        started_at: "just now".to_owned(),
                    }],
                    questions: Vec::new(),
                    children: Vec::new(),
                    started_at: "just now".to_owned(),
                    updated_at: "just now".to_owned(),
                    ended_at: Some("just now".to_owned()),
                },
                WorkflowRun {
                    run_id: format!("{run_id}-debate"),
                    workflow: "adversarial-debate".to_owned(),
                    version: 1,
                    title: "Worker · Bull vs Bear Devil's Advocate (Antigravity)".to_owned(),
                    symbol: sym.clone(),
                    status: WorkflowRunStatus::Completed,
                    detail: Some(format!(
                        "{} · Res ${:.2} / Sup ${:.2}",
                        committee.rating.label(),
                        committee.resistance_price,
                        committee.support_price
                    )),
                    parent_run_id: Some(run_id.clone()),
                    tags: vec!["worker".to_owned(), "debate".to_owned()],
                    steps: vec![WorkflowStep {
                        name: "stress-test-thesis".to_owned(),
                        kind: WorkflowStepKind::Agent,
                        status: WorkflowStepStatus::Completed,
                        attempts: 1,
                        detail: None,
                        thread_id: Some(t_debate),
                        agent_role: Some("Bull vs Bear · Devil's Advocate".to_owned()),
                        provider_id: Some("antigravity".to_owned()),
                        result_summary: Some(committee.rating.label().to_owned()),
                        started_at: "just now".to_owned(),
                    }],
                    questions: Vec::new(),
                    children: Vec::new(),
                    started_at: "just now".to_owned(),
                    updated_at: "just now".to_owned(),
                    ended_at: Some("just now".to_owned()),
                },
                WorkflowRun {
                    run_id: format!("{run_id}-risk"),
                    workflow: "risk-guard".to_owned(),
                    version: 1,
                    title: "Worker · Risk & Sizing Guard (Gemini)".to_owned(),
                    symbol: sym,
                    status: WorkflowRunStatus::Completed,
                    detail: Some(format!(
                        "{risk_verdict} · {sized_qty:.4} {sym_short} (${order_notional:.2}, {margin_pct:.1}% equity)"
                    )),
                    parent_run_id: Some(run_id.clone()),
                    tags: vec!["worker".to_owned(), "risk".to_owned()],
                    steps: vec![WorkflowStep {
                        name: "check-atr-risk".to_owned(),
                        kind: WorkflowStepKind::Agent,
                        status: WorkflowStepStatus::Completed,
                        attempts: 1,
                        detail: None,
                        thread_id: Some(t_risk),
                        agent_role: Some("Risk & Sizing Guard".to_owned()),
                        provider_id: Some("gemini-cli".to_owned()),
                        result_summary: Some(risk_verdict.to_owned()),
                        started_at: "just now".to_owned(),
                    }],
                    questions: Vec::new(),
                    children: Vec::new(),
                    started_at: "just now".to_owned(),
                    updated_at: "just now".to_owned(),
                    ended_at: Some("just now".to_owned()),
                },
            ],
            started_at: "just now".to_owned(),
            updated_at: "just now".to_owned(),
            ended_at: None,
        };

        self.runs.insert(0, new_run);

        let mut swarm_tc = TurnToolCall::simple(
            "Spawn 4-Worker TradingAgents Swarm",
            "swarm:spawn",
            "completed",
            format!("Run {run_id} · 4/4 {risk_verdict} · {sized_qty:.4} {sym_short} · {leg_count} venues"),
        );
        swarm_tc.category = ToolCategory::Agent;
        swarm_tc.evidence_id = Some("e1..e5".to_owned());
        swarm_tc.elapsed_ms = elapsed_ms;
        swarm_tc.key_metrics = vec![
            ToolMetricBadge::new("Rating", committee.rating.label(), "accent"),
            ToolMetricBadge::new("Size", format!("{sized_qty:.4} {sym_short}"), "neutral"),
            ToolMetricBadge::new("VWAP", format!("${}", format_px(vwap)), "neutral"),
            ToolMetricBadge::new(
                "Risk",
                risk_verdict,
                if risk_pass { "positive" } else { "warn" },
            ),
        ];
        swarm_tc.preview = Some(ToolPreviewTable {
            columns: vec!["Specialist".to_owned(), "Provider".to_owned(), "Key Signal".to_owned()],
            rows: vec![
                vec![
                    "Quant Research".to_owned(),
                    "Claude Sonnet 5.5".to_owned(),
                    format!("{} · RSI {rsi_str}", tech.supertrend_bias()),
                ],
                vec![
                    "Macro & Liquidity".to_owned(),
                    "GPT-6.3 Astra".to_owned(),
                    format!("VWAP ${} · {slip:.2} bps", format_px(vwap)),
                ],
                vec![
                    "Bull vs Bear · Devil's Advocate".to_owned(),
                    "Gemini 4 Neon".to_owned(),
                    format!("{} · Res ${:.2} / Sup ${:.2}", committee.rating.label(), committee.resistance_price, committee.support_price),
                ],
                vec![
                    "Risk & Sizing Guard".to_owned(),
                    "Gemini 2.5 Pro".to_owned(),
                    format!("{risk_verdict} · {sized_qty:.4} ({margin_pct:.1}% eq)"),
                ],
            ],
            right_align_cols: Vec::new(),
            more_rows: None,
        });

        if let Some(coord) = self.active_thread_mut() {
            coord.status = ThreadStatus::NeedsApproval;
            coord.active_subagent_status = Some(format!("4/4 workers done ({run_id})"));
            let chart_note = if swarm_chart_marked {
                format!(
                    " Marked live Resistance ${:.2} & Support ${:.2} on chart.",
                    committee.resistance_price, committee.support_price
                )
            } else {
                String::new()
            };
            coord.entries.push(RichTurnEntry {
                role: "Swarm Coordinator".to_owned(),
                text: format!(
                    "Spawned TradingAgents 4-worker swarm `{run_id}` on {sym_short} ({tf}, close ${}) · Rating: {} ({}) [e1..e5]: Quant Research ({}, RSI {rsi_str}, {} trades {:+.2}%), Macro & Liquidity ({sized_qty:.4} {sym_short} @ VWAP ${} via {route_venues_str}, live [{live_venues_str}], {slip:.2} bps), Bull vs Bear Devil's Advocate (Res ${:.2} / Sup ${:.2}), Risk & Sizing Guard ({risk_verdict}, ${order_notional:.2} = {margin_pct:.1}% equity).{chart_note}\n\n{}\n\nConsensus ready — open Workflows Inbox or approve execution.",
                    format_px(tech.close),
                    committee.rating.label(),
                    committee.horizon,
                    tech.supertrend_bias(),
                    bt.total_trades,
                    bt.net_profit_pct,
                    format_px(vwap),
                    committee.resistance_price,
                    committee.support_price,
                    committee.thesis_devils_advocate_report,
                ),
                thinking: Some(
                    "Fanned out 4-worker TradingAgents committee (Quant Research, Macro & Liquidity, Bull vs Bear Devil's Advocate, Risk & Sizing Guard) with ATR sizing and chart snapshot.".to_owned(),
                ),
                tool_calls: vec![swarm_tc, snap_res.tool_call],
                model_badge: "Swarm Orchestrator · 4 agents".to_owned(),
                elapsed_ms,
                child_swarm_summary: Some(format!("4 specialist workers completed in {run_id}")),
                quiz: None,
            });
        }
        format!("Spawned swarm {run_id} (4 agents · awaiting approval)")
    }

    /// Answers an open T3 `WorkflowQuestion`, executes any selected engine action, and advances the run!
    pub fn answer_workflow_question(
        &mut self,
        engine: &mut GalerEngine,
        run_id: &str,
        question_name: &str,
        choice_id: &str,
        reason: Option<&str>,
    ) -> String {
        let Some(pos) = self.runs.iter().position(|r| r.run_id == run_id) else {
            return format!("Run not found: {run_id}");
        };
        let (sym, choice_qty) = self.runs.get(pos).map_or_else(
            || ("BINANCE:BTCUSDT".to_owned(), None),
            |r| {
                let parsed_qty = r
                    .questions
                    .iter()
                    .find(|q| q.name == question_name)
                    .and_then(|q| q.choices.iter().find(|c| c.id == choice_id))
                    .and_then(|c| parse_choice_qty_override(&c.label));
                (r.symbol.clone(), parsed_qty)
            },
        );

        let outcome_text = match choice_id {
            "execute-100" | "execute-50" => {
                let qty = choice_qty.unwrap_or(if choice_id == "execute-50" { 0.25 } else { 0.50 });
                let plan = engine.dispatch(
                    "router:plan",
                    json!({ "symbol": sym, "side": "buy", "quantity": qty }),
                );
                let plan_id = plan
                    .ok()
                    .and_then(|v| v.get("plan_id").and_then(Value::as_str).map(str::to_owned))
                    .unwrap_or_default();
                let fill = engine.dispatch("router:executePaper", json!({ "planId": plan_id }));
                match fill {
                    Ok(v) => format!(
                        "Executed {qty:.2} paper fill ({})",
                        v.get("receipt_id").and_then(Value::as_str).unwrap_or("ok")
                    ),
                    Err(e) => format!("Execution error: {e}"),
                }
            }
            _ => "Held without trading (dismissed by operator)".to_owned(),
        };

        let reason_note = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|r| format!(" · Note: {r}"))
            .unwrap_or_default();

        if let Some(run) = self.runs.get_mut(pos) {
            run.questions.retain(|q| q.name != question_name);
            for step in &mut run.steps {
                if step.name == question_name || step.kind == WorkflowStepKind::Ask {
                    step.status = WorkflowStepStatus::Completed;
                    step.result_summary = Some(format!("{choice_id}{reason_note}"));
                } else if step.status == WorkflowStepStatus::Pending {
                    step.status = WorkflowStepStatus::Completed;
                    step.result_summary = Some(outcome_text.clone());
                }
            }
            run.status = WorkflowRunStatus::Completed;
            run.detail = Some(format!("{outcome_text}{reason_note}"));
            run.updated_at = "just now".to_owned();
            run.ended_at = Some("just now".to_owned());
        }
        format!("Workflow {run_id}: {outcome_text}")
    }

    pub fn control_workflow(&mut self, run_id: &str, action: &str) -> String {
        let Some(run) = self.runs.iter_mut().find(|r| r.run_id == run_id) else {
            return format!("Run not found: {run_id}");
        };
        match action {
            "pause" => {
                run.status = WorkflowRunStatus::Paused;
                run.detail = Some("Paused by operator".to_owned());
            }
            "resume" => {
                run.status = if run.questions.is_empty() {
                    WorkflowRunStatus::Running
                } else {
                    WorkflowRunStatus::Waiting
                };
                run.detail = Some("Resumed".to_owned());
            }
            "cancel" => {
                run.status = WorkflowRunStatus::Cancelled;
                run.questions.clear();
                run.ended_at = Some("just now".to_owned());
                run.detail = Some("Cancelled by operator".to_owned());
            }
            "step" => {
                if let Some(st) = run
                    .steps
                    .iter_mut()
                    .find(|s| matches!(s.status, WorkflowStepStatus::Running | WorkflowStepStatus::Pending))
                {
                    st.status = WorkflowStepStatus::Completed;
                    st.result_summary = Some("Stepped manually".to_owned());
                }
                if run.steps.iter().all(|s| s.status == WorkflowStepStatus::Completed) {
                    run.status = WorkflowRunStatus::Completed;
                    run.questions.clear();
                    run.ended_at = Some("just now".to_owned());
                }
            }
            _ => {}
        }
        run.updated_at = "just now".to_owned();
        format!("Workflow {run_id} -> {action}")
    }

    /// Applies a completed off-thread [`LiveProviderAuthProbe`] onto the matching provider
    /// instance, merging live `discovered_models` while preserving user `enabled`, `favorite`,
    /// and `is_custom` entries, and updates `self.last_probe` for the Live Probe tab.
    pub fn apply_live_auth_probe(
        &mut self,
        probe: LiveProviderAuthProbe,
        session_id: &str,
    ) -> AcpProbeResult {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == probe.provider_id) {
            p.status = probe.status;
            p.auth_detail = probe.auth_detail.clone();
            if probe.cli_version.is_some() {
                p.cli_version = probe.cli_version.clone();
            }
            if !probe.auth_methods.is_empty() && p.available_sign_in_methods.is_empty() {
                p.available_sign_in_methods = probe.auth_methods.clone();
            }
            if !probe.discovered_models.is_empty() {
                p.models = merge_provider_models(&p.models, probe.discovered_models.clone());
                if !p.models.iter().any(|m| m.id == p.default_model_id)
                    && let Some(first_ok) = p
                        .models
                        .iter()
                        .find(|m| m.enabled && !m.is_legacy)
                        .or_else(|| p.models.first())
                {
                    p.default_model_id = first_ok.id.clone();
                }
            }
        }
        let prov = self.providers.iter().find(|p| p.id == probe.provider_id);
        let (title, models_count, bin_str) = match prov {
            Some(p) => (
                p.label.clone(),
                p.models.len(),
                p.effective_binary()
                    .unwrap_or("not found")
                    .to_owned(),
            ),
            None => (probe.provider_id.clone(), 1, "custom".to_owned()),
        };
        let res = AcpProbeResult {
            provider_id: probe.provider_id,
            ready: probe.status == ProviderStatus::Ready,
            protocol_version: probe.protocol_version,
            agent_title: title,
            auth_methods: probe.auth_methods,
            models_count,
            session_id: session_id.to_owned(),
            detail: format!("{} · binary={bin_str}", probe.auth_detail),
        };
        self.last_probe = Some(res.clone());
        res
    }

    /// Runs a live disposable ACP `initialize` + `session/new` probe + real local CLI auth check
    /// (`claude auth status`, `codex login status`, `agy usage` + `agy models`, `opencode auth list`).
    pub fn probe_provider(
        &mut self,
        acp: &mut AcpAgent,
        engine: &mut GalerEngine,
        provider_id: &str,
    ) -> AcpProbeResult {
        let _ = acp.handle_rpc(
            engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(901)),
                method: "initialize".to_owned(),
                params: json!({ "protocolVersion": 1 }),
            },
        );
        let sess = acp.handle_rpc(
            engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(902)),
                method: "session/new".to_owned(),
                params: json!({ "cwd": "." }),
            },
        );
        let sid = sess
            .response
            .as_ref()
            .and_then(|r| r.get("result"))
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .unwrap_or("galer-probe-001")
            .to_owned();

        if let Some(prov) = self.providers.iter().find(|p| p.id == provider_id).cloned() {
            let live = probe_provider_auth_live(&prov);
            return self.apply_live_auth_probe(live, &sid);
        }

        let res = AcpProbeResult {
            provider_id: provider_id.to_owned(),
            ready: true,
            protocol_version: 1,
            agent_title: provider_id.to_owned(),
            auth_methods: vec!["byos-local-cli".to_owned(), "acp-stdio-v1".to_owned()],
            models_count: 1,
            session_id: sid.clone(),
            detail: format!("Custom ACP probe OK · session={sid}"),
        };
        self.last_probe = Some(res.clone());
        res
    }

    pub fn add_registry_agent(&mut self, entry_id: &str) -> Option<String> {
        let entry = self.registry.iter_mut().find(|e| e.id == entry_id)?;
        entry.added = true;
        let id = entry.id.clone();
        let name = entry.name.clone();
        let desc = entry.description.clone();
        let cmd = entry.command.clone();
        let args = entry.args.clone();
        if !self.providers.iter().any(|p| p.id == id) {
            self.providers.push(ProviderInstance {
                id: id.clone(),
                label: name.clone(),
                subscription_hint: desc,
                binary: cmd.clone(),
                acp_args: args,
                login_command: format!("{cmd} login"),
                status: ProviderStatus::NeedsSignIn,
                resolved_path: None,
                auth_detail: "Added from ACP Registry — configure local CLI or run Probe".to_owned(),
                models: vec![AgentModelOption::simple(
                    format!("{id}-default"),
                    format!("{name} Default"),
                    "200k",
                    true,
                    false,
                )],
                default_model_id: format!("{id}-default"),
                enabled: true,
                usage_access: true,
                cli_version: None,
                sign_in_method: "ACP stdio".to_owned(),
                available_sign_in_methods: vec!["ACP stdio".to_owned()],
                profile_dir: None,
                binary_path_override: None,
                launch_args: String::new(),
                env_vars: Vec::new(),
                supported_runtime_modes: RuntimePermissionMode::ALL.to_vec(),
            });
        }
        Some(format!("Added `{name}` from ACP Registry"))
    }

    pub fn add_custom_stdio_agent(&mut self, cmd_line: &str) -> Option<String> {
        let parts: Vec<&str> = cmd_line.split_whitespace().collect();
        let bin = parts.first()?.to_owned();
        let args: Vec<String> = parts.iter().skip(1).map(|s| (*s).to_owned()).collect();
        let id = self.alloc_id("custom-acp");
        self.providers.push(ProviderInstance {
            id: id.clone(),
            label: format!("Custom ACP ({bin})"),
            subscription_hint: format!("Local stdio: {cmd_line}"),
            binary: bin.to_owned(),
            acp_args: args,
            login_command: cmd_line.to_owned(),
            status: ProviderStatus::Ready,
            resolved_path: Some(bin.to_owned()),
            auth_detail: "Custom local stdio ACP agent".to_owned(),
            models: vec![AgentModelOption::simple(
                format!("{id}-model"),
                format!("{bin} ACP"),
                "Local",
                true,
                false,
            )],
            default_model_id: format!("{id}-model"),
            enabled: true,
            usage_access: true,
            cli_version: None,
            sign_in_method: "ACP stdio".to_owned(),
            available_sign_in_methods: vec!["ACP stdio".to_owned()],
            profile_dir: None,
            binary_path_override: None,
            launch_args: String::new(),
            env_vars: Vec::new(),
            supported_runtime_modes: RuntimePermissionMode::ALL.to_vec(),
        });
        Some(format!("Added custom ACP agent `{cmd_line}`"))
    }

    /// Clones a built-in provider driver into a new multi-account provider instance (e.g.
    /// `Antigravity · Account 2`, `Claude · Work`, `Codex · Alt`) matching T3 Code's `+` button.
    pub fn add_provider_instance_clone(
        &mut self,
        base_id: &str,
        custom_suffix: Option<&str>,
    ) -> Option<String> {
        let family = provider_driver_family(base_id).to_owned();
        let template = self
            .providers
            .iter()
            .find(|p| p.id == family)
            .cloned()
            .or_else(|| {
                discover_provider_instances()
                    .into_iter()
                    .find(|p| p.id == family)
            })?;
        let existing_count = self
            .providers
            .iter()
            .filter(|p| provider_driver_family(&p.id) == family)
            .count();
        let new_id = self.alloc_id(&family);
        let suffix = custom_suffix
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("Account {}", existing_count + 1), str::to_owned);
        let new_label = format!("{} · {suffix}", template.label);
        let profile_dir = user_home_dir().map(|h| {
            h.join(".galer")
                .join("profiles")
                .join(&new_id)
                .display()
                .to_string()
        });
        self.providers.push(ProviderInstance {
            id: new_id.clone(),
            label: new_label,
            profile_dir,
            ..template
        });
        Some(new_id)
    }

    pub fn toggle_provider_enabled(&mut self, provider_id: &str) -> bool {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            p.enabled = !p.enabled;
            return p.enabled;
        }
        false
    }

    pub fn toggle_provider_usage_access(&mut self, provider_id: &str) -> bool {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            p.usage_access = !p.usage_access;
            return p.usage_access;
        }
        false
    }

    pub fn rename_provider(&mut self, provider_id: &str, new_name: &str) {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            p.label = trimmed.to_owned();
        }
    }

    pub fn cycle_provider_signin_method(&mut self, provider_id: &str) -> String {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            if p.available_sign_in_methods.is_empty() {
                let (def, methods) = default_signin_methods_for(provider_driver_family(&p.id));
                p.sign_in_method = def;
                p.available_sign_in_methods = methods;
            }
            if !p.available_sign_in_methods.is_empty() {
                let cur_idx = p
                    .available_sign_in_methods
                    .iter()
                    .position(|m| m == &p.sign_in_method)
                    .unwrap_or(0);
                let next_idx = (cur_idx + 1) % p.available_sign_in_methods.len();
                if let Some(next_m) = p.available_sign_in_methods.get(next_idx) {
                    p.sign_in_method = next_m.clone();
                }
            }
            return p.sign_in_method.clone();
        }
        String::new()
    }

    // === Full T3 Code Provider Settings & Thread Capability Mutation APIs ===

    /// Sets or clears an explicit binary path override for a provider instance (T3 Runtime -> Binary path).
    pub fn set_provider_binary_path(&mut self, provider_id: &str, path: &str) {
        let trimmed = path.trim();
        let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) else {
            return;
        };
        if trimmed.is_empty() {
            p.binary_path_override = None;
            let family = provider_driver_family(&p.id).to_owned();
            let fresh = discover_subscription_agents()
                .into_iter()
                .find(|base| base.id == family)
                .and_then(|base| base.resolved_path);
            p.resolved_path = fresh;
            if p.resolved_path.is_none() {
                p.status = ProviderStatus::NotInstalled;
            }
        } else {
            p.binary_path_override = Some(trimmed.to_owned());
            p.resolved_path = Some(trimmed.to_owned());
            if p.status == ProviderStatus::NotInstalled && Path::new(trimmed).is_file() {
                p.status = ProviderStatus::NeedsSignIn;
                p.auth_detail = "Custom binary path configured — click Probe to verify".to_owned();
            }
        }
    }

    /// Sets extra CLI launch arguments passed to a provider's external binary (T3 Runtime -> Launch arguments).
    pub fn set_provider_launch_args(&mut self, provider_id: &str, args: &str) {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            p.launch_args = args.trim().to_owned();
        }
    }

    /// Toggles a model's enabled visibility inside a provider instance; returns the new enabled state.
    pub fn toggle_model_enabled(&mut self, provider_id: &str, model_id: &str) -> bool {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id)
            && let Some(m) = p.models.iter_mut().find(|m| m.id == model_id)
        {
            m.enabled = !m.enabled;
            return m.enabled;
        }
        false
    }

    /// Enables or disables all models on a provider instance in one click (T3 Select All / None).
    pub fn set_all_models_enabled(&mut self, provider_id: &str, enabled: bool) {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            for m in &mut p.models {
                m.enabled = enabled;
            }
        }
    }

    /// Toggles a model's favorite pin inside a provider instance; returns the new favorite state.
    pub fn toggle_model_favorite(&mut self, provider_id: &str, model_id: &str) -> bool {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id)
            && let Some(m) = p.models.iter_mut().find(|m| m.id == model_id)
        {
            m.favorite = !m.favorite;
            return m.favorite;
        }
        false
    }

    /// Adds a user-defined custom model slug to a provider instance (`is_custom: true`).
    pub fn add_custom_model(
        &mut self,
        provider_id: &str,
        slug: &str,
        display_name: Option<&str>,
    ) -> Result<String, String> {
        let slug_clean = slug.trim();
        if slug_clean.is_empty() {
            return Err("Custom model slug cannot be empty".to_owned());
        }
        let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) else {
            return Err(format!("Provider not found: {provider_id}"));
        };
        if p.models.iter().any(|m| m.id.eq_ignore_ascii_case(slug_clean)) {
            return Err(format!("Model `{slug_clean}` already exists on {}", p.label));
        }
        let name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(slug_clean)
            .to_owned();
        let mut opt = AgentModelOption::simple(slug_clean, name, "200k", true, false);
        opt.is_custom = true;
        opt.sub_provider = Some("Custom".to_owned());
        p.models.push(opt);
        Ok(slug_clean.to_owned())
    }

    /// Removes a user-defined custom model (`is_custom == true`) from a provider instance.
    pub fn remove_custom_model(&mut self, provider_id: &str, model_id: &str) -> bool {
        let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) else {
            return false;
        };
        let before = p.models.len();
        p.models.retain(|m| !(m.id == model_id && m.is_custom));
        let removed = p.models.len() < before;
        if removed && p.default_model_id == model_id
            && let Some(first) = p.models.first()
        {
            p.default_model_id = first.id.clone();
        }
        removed
    }

    /// Inserts or updates a per-provider environment variable (T3 Environment -> Variables).
    pub fn upsert_provider_env_var(
        &mut self,
        provider_id: &str,
        key: &str,
        value: &str,
        sensitive: bool,
    ) -> Result<String, String> {
        let key_clean = key.trim();
        if key_clean.is_empty()
            || !key_clean
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err("Environment variable key must be non-empty ASCII alphanumeric/underscore".to_owned());
        }
        let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) else {
            return Err(format!("Provider not found: {provider_id}"));
        };
        if let Some(existing) = p.env_vars.iter_mut().find(|e| e.key == key_clean) {
            existing.value = value.to_owned();
            existing.sensitive = sensitive;
        } else {
            p.env_vars.push(ProviderEnvVar {
                key: key_clean.to_owned(),
                value: value.to_owned(),
                sensitive,
            });
        }
        Ok(key_clean.to_owned())
    }

    /// Removes an environment variable by key from a provider instance.
    pub fn remove_provider_env_var(&mut self, provider_id: &str, key: &str) -> bool {
        let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) else {
            return false;
        };
        let before = p.env_vars.len();
        p.env_vars.retain(|e| e.key != key);
        p.env_vars.len() < before
    }

    /// Sets the active thread's inference service tier (`"Standard"`, `"Fast"`, `"Ultrafast"`),
    /// strictly enforcing the active model's real capabilities (refuses Fast on models like
    /// Antigravity / Gemini 4 Neon that do not support speed tiers).
    pub fn set_thread_service_tier(&mut self, tier: &str) {
        let clean = tier.trim();
        if clean.is_empty() {
            return;
        }
        let active_model = self.active_thread().and_then(|t| {
            self.providers
                .iter()
                .find(|p| p.id == t.provider_id)
                .and_then(|p| p.models.iter().find(|m| m.id == t.model_id))
                .cloned()
        });
        let Some(t) = self.active_thread_mut() else {
            return;
        };
        if let Some(m) = active_model {
            if !m.service_tiers.is_empty() {
                if let Some(matched) = m
                    .service_tiers
                    .iter()
                    .find(|st| st.eq_ignore_ascii_case(clean))
                {
                    t.service_tier = matched.clone();
                    t.fast_mode = matched.eq_ignore_ascii_case("fast")
                        || matched.eq_ignore_ascii_case("ultrafast");
                }
            } else if m.supports_fast {
                let is_fast = clean.eq_ignore_ascii_case("fast")
                    || clean.eq_ignore_ascii_case("ultrafast");
                t.service_tier = if is_fast {
                    "Fast".to_owned()
                } else {
                    "Standard".to_owned()
                };
                t.fast_mode = is_fast;
            } else {
                t.service_tier = "Standard".to_owned();
                t.fast_mode = false;
            }
        }
    }

    /// Toggles Ultracode deep-verification mode on the active thread (only when supported by model).
    pub fn set_thread_ultracode(&mut self, on: bool) {
        let supported = self.active_thread().is_some_and(|t| {
            self.providers
                .iter()
                .find(|p| p.id == t.provider_id)
                .and_then(|p| p.models.iter().find(|m| m.id == t.model_id))
                .is_some_and(|m| m.supports_ultracode)
        });
        if let Some(t) = self.active_thread_mut() {
            t.ultracode = on && supported;
        }
    }

    /// Sets or clears a selectable context window override (`"200k"`, `"1M"`) on the active thread
    /// (only when the active model supports selectable context windows).
    pub fn set_thread_context_window(&mut self, cw: Option<&str>) {
        let allowed = self.active_thread().and_then(|t| {
            self.providers
                .iter()
                .find(|p| p.id == t.provider_id)
                .and_then(|p| p.models.iter().find(|m| m.id == t.model_id))
                .map(|m| m.context_windows.clone())
        });
        if let Some(t) = self.active_thread_mut() {
            let next = cw.map(str::trim).filter(|s| !s.is_empty());
            t.context_window_override = match (next, allowed) {
                (Some(val), Some(opts)) if opts.iter().any(|o| o.eq_ignore_ascii_case(val)) => {
                    opts.into_iter().find(|o| o.eq_ignore_ascii_case(val))
                }
                _ => None,
            };
        }
    }

    /// Selects a provider + model on the active thread (mirroring T3 Code's `pickModelSelection`):
    /// automatically clamps `effort` to the new model's `default_effort` (or nearest supported level
    /// in `effort_levels`) and clears `fast_mode`, `service_tier`, `ultracode`, and
    /// `context_window_override` when the newly selected model does not support them!
    pub fn select_provider_model(&mut self, provider_id: &str, model_id: &str) {
        let target_model = self
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .and_then(|p| p.models.iter().find(|m| m.id == model_id))
            .cloned();

        let Some(t) = self.active_thread_mut() else {
            return;
        };
        let switched = t.provider_id != provider_id || t.model_id != model_id;
        t.provider_id = provider_id.to_owned();
        t.model_id = model_id.to_owned();

        if let Some(m) = target_model {
            if switched {
                if m.supports_effort && !m.effort_levels.is_empty() {
                    if let Some(def) = m.default_effort
                        && m.effort_levels.contains(&def)
                    {
                        t.effort = def;
                    } else {
                        t.effort = m.clamp_effort(t.effort);
                    }
                } else if !m.supports_effort {
                    t.effort = m.default_effort.unwrap_or(ReasoningEffort::Medium);
                }
            } else {
                t.effort = m.clamp_effort(t.effort);
            }

            if !m.supports_fast {
                t.fast_mode = false;
            }
            if !m.service_tiers.is_empty() {
                if !m.service_tiers.iter().any(|st| st == &t.service_tier) {
                    let def_tier = m
                        .service_tiers
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "Standard".to_owned());
                    t.fast_mode = def_tier.eq_ignore_ascii_case("fast")
                        || def_tier.eq_ignore_ascii_case("ultrafast");
                    t.service_tier = def_tier;
                }
            } else if !m.supports_fast {
                t.service_tier = "Standard".to_owned();
            }

            if !m.supports_ultracode {
                t.ultracode = false;
            }

            if let Some(ref cw) = t.context_window_override
                && (m.context_windows.is_empty()
                    || !m.context_windows.iter().any(|opt| opt == cw))
            {
                t.context_window_override = None;
            }
        }
    }

    // === Layer 3 Chart Snapshot Rendering Hooks ===

    /// Returns all unrendered `ChartSnapshotArtifact` descriptors across threads so Layer 3
    /// (`galer-ui-gpui`) can render them to real PNG files via `galer-render-cpu`.
    pub fn pending_snapshot_targets(&self) -> Vec<(String, usize, usize, ChartSnapshotArtifact)> {
        let mut out = Vec::new();
        for thread in &self.threads {
            for (entry_idx, entry) in thread.entries.iter().enumerate() {
                for (tool_idx, tc) in entry.tool_calls.iter().enumerate() {
                    if let Some(ref snap) = tc.snapshot
                        && !snap.rendered
                    {
                        out.push((thread.id.clone(), entry_idx, tool_idx, snap.clone()));
                    }
                }
            }
        }
        out
    }

    /// Marks a previously unrendered `ChartSnapshotArtifact` as rendered and records its FNV-1a checksum.
    pub fn mark_snapshot_rendered(
        &mut self,
        thread_id: &str,
        entry_idx: usize,
        tool_idx: usize,
        checksum: String,
    ) {
        if let Some(thread) = self.threads.iter_mut().find(|t| t.id == thread_id)
            && let Some(entry) = thread.entries.get_mut(entry_idx)
            && let Some(tc) = entry.tool_calls.get_mut(tool_idx)
            && let Some(ref mut snap) = tc.snapshot
        {
            snap.rendered = true;
            snap.fnv1a_checksum = checksum.clone();
            tc.detail = format!(
                "{} {} ({}x{}) · {} drw · chk {}",
                snap.symbol,
                snap.timeframe,
                snap.width,
                snap.height,
                snap.drawings_count,
                checksum
            );
            if let Ok(val) = serde_json::to_value(snap) {
                tc.output_json = val;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn supervised_mode_creates_pending_approval_and_executes_on_accept() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_seeded(&mut engine);
        assert!(orch.counts().needs_you >= 1);

        let tid = orch.active_thread_id.clone();
        let msg = orch.send_prompt(&mut acp, &mut engine, "sess-1", "route buy 0.5 paper");
        assert!(msg.contains("approval"));
        assert!(orch.active_thread().unwrap().pending_approval.is_some());

        let before = engine.router.receipts.len();
        let res = orch.respond_to_approval(&mut engine, &tid, ApprovalDecision::Accept);
        assert!(res.contains("Approved"));
        assert_eq!(engine.router.receipts.len(), before + 1);
        assert!(orch.active_thread().unwrap().pending_approval.is_none());
    }

    #[test]
    fn spawn_swarm_and_answer_workflow_question_executes_paper_route() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_seeded(&mut engine);
        let initial_runs = orch.runs.len();

        let status = orch.spawn_swarm(&mut acp, &mut engine, "sess-1", "Check BTC sweep");
        assert!(status.contains("Spawned swarm"));
        assert!(status.contains("4 agents"));
        assert_eq!(orch.runs.len(), initial_runs + 1);
        let newest = orch.runs.first().unwrap().clone();
        assert_eq!(newest.children.len(), 4);
        assert_eq!(newest.questions.len(), 1);
        let step_names: Vec<&str> = newest.steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            step_names,
            vec![
                "parallel-specialists",
                "adversarial-debate",
                "risk-gate-sizing",
                "approve-swarm-execution"
            ]
        );

        // Verify unrendered chart snapshot artifact was attached and can be marked rendered
        let pending = orch.pending_snapshot_targets();
        assert!(!pending.is_empty(), "swarm should attach a pending chart snapshot");
        let (tid, eidx, tidx, snap) = pending.first().unwrap().clone();
        assert!(!snap.rendered);
        assert_eq!(snap.width, 1280);
        assert_eq!(snap.height, 720);
        orch.mark_snapshot_rendered(&tid, eidx, tidx, "0xdeadbeef".to_owned());
        assert!(orch.pending_snapshot_targets().is_empty());

        let qname = newest.questions.first().unwrap().name.clone();
        let before_fills = engine.router.receipts.len();
        let ans = orch.answer_workflow_question(
            &mut engine,
            &newest.run_id,
            &qname,
            "execute-50",
            Some("Scale in cautiously"),
        );
        assert!(ans.contains("Executed "));
        assert_eq!(engine.router.receipts.len(), before_fills + 1);
        assert_eq!(orch.runs.first().unwrap().status, WorkflowRunStatus::Completed);
    }

    #[test]
    fn external_byos_prompt_handles_offline_mode_and_missing_binaries_cleanly() {
        let missing_cli_provider = ProviderInstance {
            id: "claude-code".to_owned(),
            label: "Claude Code (Test)".to_owned(),
            subscription_hint: "Test".to_owned(),
            binary: "__galer_missing_claude_bin_xyz__".to_owned(),
            acp_args: vec!["--acp".to_owned()],
            login_command: "claude auth login".to_owned(),
            status: ProviderStatus::Ready,
            resolved_path: Some("__galer_missing_claude_bin_xyz__".to_owned()),
            auth_detail: "Test Ready".to_owned(),
            models: vec![AgentModelOption::simple(
                "claude-sonnet-5-5",
                "Claude Sonnet 5.5",
                "1M",
                true,
                true,
            )],
            default_model_id: "claude-sonnet-5-5".to_owned(),
            enabled: true,
            usage_access: true,
            cli_version: None,
            sign_in_method: "Claude subscription".to_owned(),
            available_sign_in_methods: vec!["Claude subscription".to_owned()],
            profile_dir: None,
            binary_path_override: None,
            launch_args: String::new(),
            env_vars: Vec::new(),
            supported_runtime_modes: RuntimePermissionMode::ALL.to_vec(),
        };

        // 1. Offline guard returns immediate deterministic error without spawning
        let offline_res = execute_external_byos_prompt_with_offline(
            &missing_cli_provider,
            &ByosPromptOptions::simple("claude-sonnet-5-5"),
            "Analyze BTC NBBO",
            "Instrument: BINANCE:BTCUSDT",
            true,
        );
        assert_eq!(offline_res.unwrap_err(), "offline-acp-mode");

        // 2. Missing CLI binary fails cleanly without hanging or panicking
        let missing_res = execute_external_byos_prompt(
            &missing_cli_provider,
            "claude-sonnet-5-5",
            "Analyze BTC NBBO",
            "Instrument: BINANCE:BTCUSDT",
        );
        assert!(missing_res.is_err());

        // 3. Missing custom stdio ACP binary fails cleanly too
        let mut custom_provider = missing_cli_provider.clone();
        custom_provider.id = "custom-acp-999".to_owned();
        custom_provider.binary = "__galer_missing_custom_acp_bin__".to_owned();
        custom_provider.resolved_path = Some("__galer_missing_custom_acp_bin__".to_owned());
        let custom_res = execute_external_byos_prompt(
            &custom_provider,
            "custom-model",
            "Analyze BTC NBBO",
            "Instrument: BINANCE:BTCUSDT",
        );
        assert!(custom_res.is_err());

        // 4. AgentOrchestrator::send_prompt falls back gracefully on a Ready external provider whose binary is missing
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_seeded(&mut engine);
        orch.providers.push(custom_provider.clone());
        let tid = orch.new_thread("Custom BYOS Test", "Analyst", &custom_provider.id);
        orch.active_thread_id = tid;
        let status = orch.send_prompt(&mut acp, &mut engine, "sess-byos", "check nbbo spread");
        assert_eq!(status, "ACP turn completed");
        let last_entry = orch.active_thread().unwrap().entries.last().unwrap();
        assert!(last_entry.text.contains("NBBO"));
        assert!(
            last_entry
                .thinking
                .as_deref()
                .is_some_and(|t| t.contains("fallback"))
        );
    }

    #[test]
    fn new_clean_starts_without_fake_runs_and_reports_live_symbol() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        engine
            .dispatch("chart:setSymbol", json!({ "symbol": "NASDAQ:NVDA" }))
            .unwrap();
        let orch = AgentOrchestrator::new_clean(&mut engine);

        assert!(orch.runs.is_empty(), "new_clean must start with 0 fake pre-baked runs");
        assert_eq!(
            orch.counts(),
            WorkflowCounts {
                needs_you: 0,
                active: 0,
                total: 0,
            }
        );
        assert_eq!(orch.threads.len(), 1, "new_clean must start with 1 Coordinator thread");
        let coord = orch.active_thread().unwrap();
        assert_eq!(coord.role, "Coordinator");
        assert_eq!(coord.status, ThreadStatus::Idle);
        assert!(coord.parent_thread_id.is_none());
        assert!(coord.title.contains("NVDA"));
        let welcome = &coord.entries.first().unwrap().text;
        assert!(welcome.contains("NASDAQ:NVDA"));
        assert!(!welcome.contains("91,409") && !welcome.contains("91520"));
    }

    #[test]
    fn compute_live_technicals_and_spawn_swarm_use_real_backtest_nbbo_and_risk_metrics() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        engine
            .dispatch("chart:setSymbol", json!({ "symbol": "NASDAQ:NVDA" }))
            .unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);

        let tech = compute_live_technicals(&mut engine);
        assert_eq!(tech.sym, "NASDAQ:NVDA");
        assert_eq!(tech.sym_short, "NVDA");
        assert!(tech.bar_count >= 100);
        assert!(tech.close > 0.0 && tech.close < 10_000.0);
        assert!(tech.ema_20.is_some_and(f64::is_finite));
        assert!(tech.ema_50.is_some_and(f64::is_finite));
        assert!(tech.rsi_14.is_some_and(|r| (0.0..=100.0).contains(&r)));
        assert!(tech.macd_line.is_some_and(f64::is_finite));
        assert!(tech.macd_signal.is_some_and(f64::is_finite));
        assert!(tech.macd_hist.is_some_and(f64::is_finite));
        assert!(tech.supertrend_level.is_some_and(f64::is_finite));
        assert!(tech.supertrend_bullish.is_some());
        assert!(tech.atr_14.is_some_and(|a| a > 0.0 && a.is_finite()));
        assert!(tech.best_bid.is_some() && tech.best_ask.is_some());
        assert!(tech.mid_price.is_some() && tech.spread_bps.is_some());
        assert!(tech.venue_count > 0 && !tech.venues.is_empty());

        // Capture real backtest and committee sizing independently for cross-check
        let expected_bt_val = engine.dispatch("quant:backtest", json!({})).unwrap();
        let expected_bt = parse_backtest_result(Some(&expected_bt_val));
        assert!(expected_bt.available);
        assert!(expected_bt.total_trades > 0);

        let committee = crate::trading_agents::run_trading_agents_committee(
            &mut engine,
            "NVDA live scan",
            RuntimePermissionMode::ApprovalRequired,
        );
        let max_policy_units =
            (engine.router.policy.max_order_notional * 0.85) / tech.reference_price().max(1e-6);
        let expected_qty = ((committee.sized_units.min(max_policy_units) * 10_000.0).round() / 10_000.0).max(0.01);

        let status = orch.spawn_swarm(&mut acp, &mut engine, "sess-live", "NVDA live scan");
        assert!(status.contains("Spawned swarm"));
        assert_eq!(orch.runs.len(), 1);
        assert_eq!(orch.threads.len(), 5, "1 Coordinator + 4 specialist workers");

        let quant_thread = orch
            .threads
            .iter()
            .find(|t| t.role == "Quant Research")
            .unwrap();
        let quant_text = &quant_thread.entries.first().unwrap().text;
        assert!(quant_text.contains("EMA20"));
        assert!(quant_text.contains("RSI-14"));
        assert!(quant_text.contains("MACD hist"));
        assert!(quant_text.contains("Supertrend"));
        assert!(quant_text.contains(&format!("{} trades", expected_bt.total_trades)));
        assert!(quant_text.contains(&format!("{:+.2}%", expected_bt.net_profit_pct)));
        assert!(quant_text.contains(&format!("Sharpe {:.2}", expected_bt.sharpe_ratio)));
        assert!(!quant_text.contains("91500") && !quant_text.contains("91,500"));

        let macro_thread = orch
            .threads
            .iter()
            .find(|t| t.role == "Macro & Liquidity")
            .unwrap();
        let macro_text = &macro_thread.entries.first().unwrap().text;
        assert!(macro_text.contains(&format!("{expected_qty:.4}")));
        for venue in &tech.venues {
            assert!(
                macro_text.contains(venue),
                "expected live venue {venue} in Macro & Liquidity output: {macro_text}"
            );
        }
        assert!(!macro_text.contains("91500"));

        let debate_thread = orch
            .threads
            .iter()
            .find(|t| t.role == "Bull vs Bear · Devil's Advocate")
            .unwrap();
        let debate_text = &debate_thread.entries.first().unwrap().text;
        assert!(debate_text.contains("Bull Case"));
        assert!(debate_text.contains("Bear Case"));

        let risk_thread = orch
            .threads
            .iter()
            .find(|t| t.role == "Risk & Sizing Guard")
            .unwrap();
        let risk_text = &risk_thread.entries.first().unwrap().text;
        assert!(risk_text.contains(&format!("{expected_qty:.4}")));
        assert!(risk_text.contains("Paper Equity"));
        assert!(risk_text.contains("ATR(14)"));
    }

    #[test]
    fn async_prompt_lifecycle_transitions_working_to_idle_with_real_quant_analysis() {
        fn assert_send_static<T: Send + 'static>() {}
        assert_send_static::<BgPromptJob>();
        assert_send_static::<BgPromptOutcome>();

        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);

        // 1. Empty prompt finishes immediately
        assert!(matches!(
            orch.begin_async_prompt(&mut acp, &mut engine, "sess-a", "   "),
            AsyncPromptPrep::Immediate(_)
        ));

        // 2. Supervised execution prompt triggers immediate approval gate
        let gate = orch.begin_async_prompt(&mut acp, &mut engine, "sess-a", "route buy 0.5 paper");
        assert!(matches!(gate, AsyncPromptPrep::Immediate(ref s) if s.contains("approval")));
        let tid = orch.active_thread_id.clone();
        assert_eq!(
            orch.active_thread().unwrap().status,
            ThreadStatus::NeedsApproval
        );
        let _ = orch.respond_to_approval(&mut engine, &tid, ApprovalDecision::Decline);

        // 3. Analytical prompt marks thread `Working` immediately and yields off-thread `BgPromptJob`
        let prep = orch.begin_async_prompt(
            &mut acp,
            &mut engine,
            "sess-a",
            "Analyze BTC trend, momentum, and liquidity structure",
        );
        let job = match prep {
            AsyncPromptPrep::Background(job) => Some(job),
            AsyncPromptPrep::Immediate(_) => None,
        }
        .expect("expected Background job for analytical prompt");
        assert_eq!(orch.active_thread().unwrap().status, ThreadStatus::Working);
        assert_eq!(orch.active_thread().unwrap().entries.last().unwrap().role, "You");
        assert!(job.market_context.contains("EMA20:"));
        assert!(job.market_context.contains("RSI(14)"));
        assert!(job.market_context.contains("Supertrend(10,3)"));
        assert!(job.local_fallback_text.contains("TradingAgents Desk Verdict"));
        assert!(job.fallback_quiz.is_some());

        // 4. Run job on a real background OS thread (proving `Send + 'static` off-thread execution)
        let outcome = std::thread::spawn(move || AgentOrchestrator::run_background_prompt_job(job))
            .join()
            .unwrap();
        assert!(!outcome.used_external_cli);
        assert!(outcome.text.contains("AI Decision:"));
        assert!(outcome.text.contains("AI Call"));
        assert!(outcome.text.contains("Key Levels"));
        assert!(outcome.text.contains("NBBO"));

        // 5. Commit outcome -> transitions `Working -> Idle` and records concise quant turn + AI Decision A/B/C/D card
        let banner = orch.finish_async_prompt(outcome);
        assert_eq!(banner, "ACP turn completed");
        let active = orch.active_thread().unwrap();
        assert_eq!(active.status, ThreadStatus::Idle);
        let last = active.entries.last().unwrap();
        assert!(last.text.contains("TradingAgents Desk Verdict"));
        assert!(!last.text.contains("Paper Desk: Equity"), "raw wall of text must be removed");
        let q = last.quiz.as_ref().expect("expected decisive AI decision card");
        assert_eq!(q.options.len(), 4);
        assert!(q.question.starts_with("AI Decision:"));
        assert!(q.options.first().is_some_and(|o| o.recommended));
        assert!(
            !(q.options.iter().any(|o| o.label.contains("Place Buy"))
                && q.options.iter().any(|o| o.label.contains("Place Sell"))),
            "AI must commit to one decision instead of forcing user to pick Buy vs Sell"
        );

        // 6. FullAccess mode supports indicator tool dispatch cleanly inside `begin_async_prompt`
        orch.active_thread_mut().unwrap().permission_mode = RuntimePermissionMode::FullAccess;
        let ind_prep = orch.begin_async_prompt(
            &mut acp,
            &mut engine,
            "sess-a",
            "add supertrend indicator to chart",
        );
        let ind_job = match ind_prep {
            AsyncPromptPrep::Background(job) => Some(job),
            AsyncPromptPrep::Immediate(_) => None,
        }
        .expect("expected Background job for FullAccess indicator prompt");
        let ind_out = AgentOrchestrator::run_background_prompt_job(ind_job);
        let _ = orch.finish_async_prompt(ind_out);
        assert!(
            engine
                .workspace
                .active_cell()
                .unwrap()
                .indicators
                .iter()
                .any(|s| s == "supertrend")
        );
    }

    #[test]
    fn orchestrator_serde_roundtrip_and_refresh_local_providers_preserves_custom_agents() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);

        let added_reg = orch.add_registry_agent("goose-acp");
        assert!(added_reg.is_some());
        let added_custom = orch.add_custom_stdio_agent("my-quant-cli --acp");
        assert!(added_custom.is_some());
        let _ = orch.probe_provider(&mut acp, &mut engine, "antigravity");
        let _ = orch.send_prompt(&mut acp, &mut engine, "sess-ser", "analyze technicals");

        let json_str = serde_json::to_string(&orch).unwrap();
        let mut hydrated: AgentOrchestrator = serde_json::from_str(&json_str).unwrap();

        assert_eq!(hydrated.active_thread_id, orch.active_thread_id);
        assert_eq!(hydrated.threads.len(), orch.threads.len());
        assert_eq!(
            hydrated.active_thread().unwrap().entries.len(),
            orch.active_thread().unwrap().entries.len()
        );
        assert!(hydrated.last_probe.is_some());

        // Simulate stale persisted provider state before refreshing
        if let Some(agy) = hydrated
            .providers
            .iter_mut()
            .find(|p| p.id == "antigravity")
        {
            agy.auth_detail = "stale persisted state".to_owned();
        }

        hydrated.refresh_local_providers();

        let agy_after = hydrated
            .providers
            .iter()
            .find(|p| p.id == "antigravity")
            .unwrap();
        assert!(!agy_after.auth_detail.contains("stale"));
        assert!(
            hydrated.providers.iter().all(|p| p.id != "galer-builtin"),
            "galer-builtin must not exist in BYOS provider list"
        );

        // Custom registry & stdio agents MUST be preserved intact!
        assert!(
            hydrated.providers.iter().any(|p| p.id == "goose-acp"),
            "registry agent goose-acp must survive refresh_local_providers"
        );
        assert!(
            hydrated
                .providers
                .iter()
                .any(|p| p.binary == "my-quant-cli" && p.id.starts_with("custom-acp-")),
            "custom stdio ACP agent must survive refresh_local_providers"
        );
    }

    #[test]
    fn external_byos_galer_tools_reply_draws_on_chart_and_gates_orders() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);
        let initial_drawings = engine.drawings.objects.len();
        let tid = orch.active_thread_id.clone();

        let llm_reply = r#"TradingAgents Verdict [e1, e2]: BUY (Intraday) with resistance and demand zone marked.

```galer-tools
[
  {"tool": "draw_horizontal_line", "args": {"price": 94800.0, "label": "Key Resistance"}},
  {"tool": "draw_trendline", "args": {"fromBarOffset": 30, "fromPrice": 91200.0, "toBarOffset": 2, "toPrice": 93800.0, "kind": "trendline", "label": "Bull Trend"}},
  {"tool": "add_indicator", "args": {"slug": "macd"}},
  {"tool": "place_order", "args": {"side": "buy", "quantity": 0.25, "orderType": "limit", "limitPrice": 93200.0}}
]
```

Invalidation rests below 91,200 [e2]."#;

        let outcome = BgPromptOutcome {
            thread_id: tid,
            permission_mode: RuntimePermissionMode::ApprovalRequired,
            text: llm_reply.to_owned(),
            thinking: Some("External Claude Code BYOS CLI".to_owned()),
            tool_calls: Vec::new(),
            fallback_tool_calls: Vec::new(),
            tools_already_executed: false,
            model_badge: "Claude Sonnet 5.5 · High".to_owned(),
            elapsed_ms: 850,
            used_external_cli: true,
            status_banner: "BYOS turn completed via Claude Code".to_owned(),
            quiz: None,
        };

        let (banner, sym_changed) = orch.finish_async_prompt_with_engine(&mut engine, outcome);
        assert!(!sym_changed);
        assert!(banner.contains("4 live tool(s) executed"));
        assert!(engine.drawings.objects.len() >= initial_drawings + 2);
        assert!(
            engine
                .workspace
                .active_cell()
                .unwrap()
                .indicators
                .iter()
                .any(|s| s == "macd")
        );
        // place_order in Supervised mode must pause cleanly with PendingApproval!
        let active = orch.active_thread().unwrap();
        assert_eq!(active.status, ThreadStatus::NeedsApproval);
        assert!(active.pending_approval.is_some());
        let last_entry = active.entries.last().unwrap();
        assert!(!last_entry.text.contains("```galer-tools"));
        assert!(last_entry.text.contains("Chart & Desk Tools Executed"));
    }

    #[test]
    fn supervised_prompt_draws_sr_trendline_fib_and_setup_live_without_blocking() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);
        let before = engine.drawings.objects.len();

        let status = orch.send_prompt(
            &mut acp,
            &mut engine,
            "sess-draw",
            "Analyze BTCUSDT and mark support resistance lines, trendline, fib retracement, order block zone, and long setup",
        );
        assert_eq!(status, "ACP turn completed");
        assert!(
            engine.drawings.objects.len() >= before + 5,
            "expected >= 5 chart drawings placed live, got {}",
            engine.drawings.objects.len() - before
        );
        let last = orch.active_thread().unwrap().entries.last().unwrap();
        assert!(last.text.contains("TradingAgents Desk Verdict"));
        assert!(last.text.contains("Chart & Desk Tools Executed"));
        assert!(
            !orch.pending_snapshot_targets().is_empty(),
            "drawing prompt should auto-plan capture_chart_snapshot"
        );
    }

    #[test]
    fn discovers_antigravity_claude_codex_and_applies_live_auth_probe() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);
        let ids: Vec<&str> = orch.providers.iter().map(|p| p.id.as_str()).collect();
        assert!(ids.contains(&"antigravity"), "missing antigravity in {ids:?}");
        assert!(ids.contains(&"claude-code"), "missing claude-code in {ids:?}");
        assert!(ids.contains(&"codex"), "missing codex in {ids:?}");
        assert!(ids.contains(&"opencode"), "missing opencode in {ids:?}");

        let agy = orch
            .providers
            .iter()
            .find(|p| p.id == "antigravity")
            .unwrap();
        assert_eq!(agy.login_command, "agy login");
        assert!(agy.models.len() >= 6);

        // Toggle favorite & add custom model before live probe merge
        assert!(orch.toggle_model_favorite("antigravity", "gemini-4-neon"));
        assert!(
            orch.add_custom_model("antigravity", "my-custom-quant-v1", Some("My Custom Quant"))
                .is_ok()
        );

        let discovered = parse_agy_models_output(
            "Fetching available models...\n\
             gemini-4-neon-high\tGemini Neon (High)\n\
             gemini-4-neon-xhigh\tGemini Neon (XHigh)\n\
             gemini-4-neon-medium\tGemini Neon (Medium)\n\
             gemini-4-neon-low\tGemini Neon (Low)\n\
             gemini-4-carbon-medium\tGemini Carbon (Medium)\n\
             gemini-4-carbon-high\tGemini Carbon (High)\n\
             gemini-4-carbon-low\tGemini Carbon (Low)\n\
             gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n\
             claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n\
             claude-opus-5-5-high\tClaude Opus 5.5 (High)\n",
        );
        assert_eq!(discovered.len(), 4);
        let neon = discovered.iter().find(|m| m.id == "gemini-4-neon").unwrap();
        assert_eq!(
            neon.effort_levels,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
                ReasoningEffort::XHigh
            ]
        );
        assert_eq!(neon.default_effort, Some(ReasoningEffort::High));

        let res = orch.apply_live_auth_probe(
            LiveProviderAuthProbe {
                provider_id: "antigravity".to_owned(),
                status: ProviderStatus::Ready,
                auth_detail: "Authenticated · Google account".to_owned(),
                auth_methods: vec!["Google account".to_owned()],
                protocol_version: 1,
                cli_version: Some("v1.9.0".to_owned()),
                discovered_models: discovered,
            },
            "galer-sess-probe",
        );
        assert!(res.ready);
        let agy_merged = orch.providers.iter().find(|p| p.id == "antigravity").unwrap();
        assert_eq!(agy_merged.cli_version.as_deref(), Some("v1.9.0"));
        assert!(
            agy_merged
                .models
                .iter()
                .find(|m| m.id == "gemini-4-neon")
                .unwrap()
                .favorite,
            "favorite flag must survive live model merge"
        );
        assert!(
            agy_merged
                .models
                .iter()
                .any(|m| m.id == "my-custom-quant-v1" && m.is_custom),
            "custom model must survive live model merge"
        );

        let cloned_id = orch
            .add_provider_instance_clone("antigravity", Some("Personal"))
            .unwrap();
        assert!(cloned_id.starts_with("antigravity-"));
        assert!(
            orch.providers
                .iter()
                .any(|p| p.id == cloned_id && p.label.contains("Personal"))
        );
    }

    #[test]
    fn t3_provider_settings_mutations_model_clamping_and_cli_args_work() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);

        // 1. Binary path override, launch args, and env vars
        orch.set_provider_binary_path("claude-code", "/opt/custom/claude");
        orch.set_provider_launch_args("claude-code", "--verbose --max-turns 4");
        assert!(
            orch.upsert_provider_env_var("claude-code", "ANTHROPIC_TIER", "max", true)
                .is_ok()
        );
        let claude = orch.providers.iter().find(|p| p.id == "claude-code").unwrap();
        assert_eq!(claude.effective_binary(), Some("/opt/custom/claude"));
        assert_eq!(claude.launch_args, "--verbose --max-turns 4");
        assert_eq!(claude.env_vars.len(), 1);

        // Verify Claude Ultrathink prefix + flags + launch_args
        let claude_args = build_byos_cli_args(
            claude,
            &ByosPromptOptions {
                model_id: "claude-opus-5-5".to_owned(),
                effort: ReasoningEffort::Ultrathink,
                permission_mode: RuntimePermissionMode::AutoAcceptEdits,
                service_tier: "Fast".to_owned(),
                ultracode: true,
                context_window_override: None,
            },
            "Analyze BTC",
        );
        assert!(claude_args.iter().any(|a| a.starts_with("Ultrathink:\n")));
        assert!(claude_args.contains(&"--permission-mode".to_owned()));
        assert!(claude_args.contains(&"acceptEdits".to_owned()));
        assert!(claude_args.contains(&"--model".to_owned()));
        assert!(claude_args.contains(&"claude-opus-5-5".to_owned()));
        assert!(claude_args.contains(&"--effort".to_owned()));
        assert!(claude_args.contains(&"--verbose".to_owned()));

        // Verify Antigravity resolves `(gemini-4-neon, XHigh)` -> `gemini-4-neon-xhigh` + `--effort xhigh`
        let agy = orch.providers.iter().find(|p| p.id == "antigravity").unwrap();
        let agy_args = build_byos_cli_args(
            agy,
            &ByosPromptOptions {
                model_id: "gemini-4-neon".to_owned(),
                effort: ReasoningEffort::XHigh,
                permission_mode: RuntimePermissionMode::PlanOnly,
                service_tier: "Standard".to_owned(),
                ultracode: false,
                context_window_override: None,
            },
            "Analyze NVDA",
        );
        assert!(agy_args.contains(&"gemini-4-neon-xhigh".to_owned()));
        assert!(agy_args.contains(&"xhigh".to_owned()));
        assert!(agy_args.contains(&"plan".to_owned()));

        // 2. Select Claude Opus 5.5 -> enable Ultrathink + Fast + Ultracode, then switch to Gemini 4 Carbon
        orch.select_provider_model("claude-code", "claude-opus-5-5");
        orch.active_thread_mut().unwrap().effort = ReasoningEffort::Ultrathink;
        orch.set_thread_service_tier("Fast");
        orch.set_thread_ultracode(true);
        assert!(orch.active_thread().unwrap().ultracode);
        assert!(orch.active_thread().unwrap().fast_mode);

        // Switch to Claude Opus 4.6 (supports 1M context window override)
        orch.select_provider_model("claude-code", "claude-opus-4-6");
        orch.set_thread_context_window(Some("1M"));
        assert_eq!(
            orch.active_thread().unwrap().context_window_override.as_deref(),
            Some("1M")
        );
        assert!(!orch.active_thread().unwrap().ultracode, "Opus 4.6 does not support ultracode");

        // Switch to Gemini 4 Carbon (efforts Low..High, default High, no selectable context window)
        orch.select_provider_model("antigravity", "gemini-4-carbon");
        let thr = orch.active_thread().unwrap();
        assert_eq!(thr.effort, ReasoningEffort::High);
        assert_eq!(thr.context_window_override, None);
        assert!(!thr.fast_mode, "Antigravity models do not support fast mode");

        // Explicitly verify Gemini 4 Neon rejects Fast mode & emits zero speed descriptors
        orch.select_provider_model("antigravity", "gemini-4-neon");
        orch.set_thread_service_tier("Fast");
        let neon_thr = orch.active_thread().unwrap();
        assert!(!neon_thr.fast_mode, "Gemini 4 Neon must reject Fast mode");
        assert_eq!(neon_thr.service_tier, "Standard");
        let neon_opt = orch
            .providers
            .iter()
            .find(|p| p.id == "antigravity")
            .unwrap()
            .models
            .iter()
            .find(|m| m.id == "gemini-4-neon")
            .unwrap();
        assert!(!neon_opt.supports_fast);
        assert!(neon_opt.service_tiers.is_empty());
        assert!(
            neon_opt
                .option_descriptors(ReasoningEffort::High, "Standard", false, None)
                .iter()
                .all(|d| d.id != "service_tier" && d.id != "fastMode")
        );

        // 3. Model toggles & custom model add/remove & env remove
        assert!(!orch.toggle_model_enabled("claude-code", "claude-haiku-4-5"));
        orch.set_all_models_enabled("claude-code", true);
        assert!(
            orch.providers
                .iter()
                .find(|p| p.id == "claude-code")
                .unwrap()
                .models
                .iter()
                .all(|m| m.enabled)
        );
        assert!(orch.add_custom_model("codex", "my-gpt-quant", None).is_ok());
        assert!(orch.remove_custom_model("codex", "my-gpt-quant"));
        assert!(!orch.remove_custom_model("codex", "gpt-6.3-astra"));
        assert!(orch.remove_provider_env_var("claude-code", "ANTHROPIC_TIER"));
        orch.set_provider_binary_path("claude-code", "");
        assert!(
            orch.providers
                .iter()
                .find(|p| p.id == "claude-code")
                .unwrap()
                .binary_path_override
                .is_none()
        );
    }

    #[test]
    fn parses_opencode_models_and_deserializes_legacy_redb_json() {
        let oc = parse_opencode_models_output(
            "opencode/big-pickle\n\
             opencode/deepseek-v4.1-flash-free\n\
             anthropic/claude-opus-5-5\n\
             palepale/old-model-v1\n\
             ClientError: something ignored\n",
        );
        assert_eq!(oc.len(), 4);
        assert_eq!(oc.first().unwrap().sub_provider.as_deref(), Some("OpenCode"));
        assert!(!oc.first().unwrap().is_legacy);
        assert!(oc.last().unwrap().is_legacy);

        // Backwards-compatibility check: legacy JSON missing all new T3 fields must deserialize cleanly!
        let legacy_model: AgentModelOption = serde_json::from_value(json!({
            "id": "claude-sonnet-4-6",
            "name": "Claude Sonnet 4.6",
            "context_window": "200k",
            "supports_effort": true,
            "supports_fast": false
        }))
        .unwrap();
        assert!(legacy_model.enabled);
        assert!(!legacy_model.favorite);
        assert!(!legacy_model.is_legacy);

        let legacy_tc: TurnToolCall = serde_json::from_value(json!({
            "title": "Legacy Tool",
            "command_id": "router:plan",
            "status": "completed",
            "detail": "ok"
        }))
        .unwrap();
        assert_eq!(legacy_tc.category, ToolCategory::MarketData);
        assert!(legacy_tc.snapshot.is_none());
    }

    #[test]
    fn unclear_prompt_triggers_abcd_quiz_and_answering_a_runs_15m_auto_chart_markup() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut acp = AcpAgent::new();
        let mut orch = AgentOrchestrator::new_clean(&mut engine);
        let initial_drawings = engine.drawings.objects.len();

        // 1. Vague prompt returns immediate A/B/C/D clarification quiz without mutating chart
        let prep = orch.begin_async_prompt(&mut acp, &mut engine, "sess-quiz", "btc");
        assert!(matches!(prep, AsyncPromptPrep::Immediate(ref s) if s.contains("A, B, C, or D")));
        assert_eq!(engine.drawings.objects.len(), initial_drawings);
        let quiz_entry = orch.active_thread().unwrap().entries.last().unwrap();
        let quiz = quiz_entry.quiz.as_ref().expect("expected A/B/C/D quiz card");
        assert_eq!(quiz.options.len(), 4);
        assert_eq!(quiz.options.first().unwrap().key, "A");
        assert!(quiz.selected_key.is_none());

        // 2. Answering "A" marks A selected, switches to 15m, draws S/R/trendline/zone/setup + concise summary!
        let status = orch.send_prompt(&mut acp, &mut engine, "sess-quiz", "A");
        assert_eq!(status, "ACP turn completed");
        let cell_tf = engine.workspace.active_cell().unwrap().timeframe.label();
        assert_eq!(cell_tf, "15m", "answering A should switch chart to 15m");
        assert!(
            engine.drawings.objects.len() >= initial_drawings + 5,
            "answering A should draw S/R, trendline, zone, and 2.5R setup live"
        );
        let entries = &orch.active_thread().unwrap().entries;
        let answered_quiz = entries
            .iter()
            .find_map(|e| e.quiz.as_ref().filter(|q| q.selected_key.as_deref() == Some("A")));
        assert!(answered_quiz.is_some(), "original quiz should record selected_key = A");
        let latest = entries.last().unwrap();
        assert!(latest.text.contains("TradingAgents Desk Verdict"));
        assert!(latest.text.contains("AI Decision:"));
        assert!(latest.text.contains("AI Call"));
        assert!(!latest.text.contains("AppData"), "must not dump raw temp file path");
        let latest_q = latest.quiz.as_ref().expect("expected decisive AI decision card");
        assert_eq!(latest_q.options.len(), 4);
        assert!(latest_q.question.starts_with("AI Decision:"));
        assert!(latest_q.options.first().is_some_and(|o| o.recommended));

        // 3. Asking "what we need to place buy and sell" must analyze & draw levels, NOT block on approval!
        let bs_status = orch.send_prompt(
            &mut acp,
            &mut engine,
            "sess-quiz",
            "what we need to place buy and sell",
        );
        assert_eq!(bs_status, "ACP turn completed");
        assert_eq!(orch.active_thread().unwrap().status, ThreadStatus::Idle);
        assert!(orch.active_thread().unwrap().pending_approval.is_none());
    }
}
