//! Agent Client Protocol (ACP) v1 JSON-RPC 2.0 implementation for GALER.
//!
//! Provides:
//! - [`AcpAgent`]: In-process & stdio ACP agent exposing the unified `GalerEngine`
//!   CommandSpec registry via `initialize`, `session/new`, `session/prompt`, `session/cancel`,
//!   and streaming `session/update` notifications (`agent_thought_chunk`, `tool_call`,
//!   `tool_call_update`, `agent_message_chunk`).
//! - [`AcpStdioClient`]: External ACP subprocess client so the GPUI frontend can connect
//!   to any ACP-compliant AI agent (Claude Code ACP, Gemini CLI ACP, Codex ACP, OpenCode ACP,
//!   or `galer-cli acp`).

pub mod compute;
pub mod contracts;
pub mod evidence;
pub mod tools;
pub mod trading_agents;
pub mod workflows;
pub use compute::*;
pub use contracts::*;
pub use evidence::*;
pub use tools::*;
pub use trading_agents::*;
pub use workflows::*;

use galer_engine::GalerEngine;
use galer_types::{GalerError, GalerResult};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

pub const ACP_PROTOCOL_VERSION: u32 = 1;
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// JSON-RPC 2.0 incoming request envelope.
#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// Outbound messages emitted during one ACP RPC call (notifications followed by response).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpTurnOutput {
    pub notifications: Vec<Value>,
    pub response: Option<Value>,
}

/// High-level chat message shown in the GPUI Agentic Quant panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpChatEntry {
    pub role: String,
    pub text: String,
    pub tool_calls: Vec<String>,
}

/// Discovered local subscription AI agent CLI (BYO-subscription model, zero app auth required).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProviderInfo {
    pub id: String,
    pub label: String,
    pub subscription_hint: String,
    pub binary: String,
    pub acp_args: Vec<String>,
    pub installed: bool,
    pub resolved_path: Option<String>,
}

/// Scans PATH for installed subscription-backed AI agent CLIs (Antigravity, Claude Code, Codex,
/// Gemini CLI, OpenCode). Zero app login required (T3 Code BYOS model).
pub fn discover_subscription_agents() -> Vec<AgentProviderInfo> {
    let specs = [
        (
            "antigravity",
            "Antigravity (ACP)",
            "Google AI / Antigravity Subscription (agy)",
            "agy",
            vec!["acp".to_owned(), "--stdio".to_owned()],
        ),
        (
            "claude-code",
            "Claude Code (ACP)",
            "Anthropic Claude Pro / Max Subscription",
            "claude",
            vec!["--acp".to_owned()],
        ),
        (
            "codex",
            "Codex CLI (ACP)",
            "ChatGPT Plus / Pro Subscription",
            "codex",
            vec!["app-server".to_owned()],
        ),
        (
            "gemini-cli",
            "Gemini CLI (ACP)",
            "Google AI / Gemini Subscription",
            "gemini",
            vec!["--experimental-acp".to_owned()],
        ),
        (
            "opencode",
            "OpenCode (ACP)",
            "BYO Subscription / Multi-Provider",
            "opencode",
            vec!["acp".to_owned()],
        ),
    ];

    specs
        .into_iter()
        .map(|(id, label, hint, bin, args)| {
            let resolved = if id == "antigravity" {
                find_on_path("agy").or_else(|| find_on_path("antigravity"))
            } else {
                find_on_path(bin)
            };
            AgentProviderInfo {
                id: id.to_owned(),
                label: label.to_owned(),
                subscription_hint: hint.to_owned(),
                binary: bin.to_owned(),
                acp_args: args,
                installed: resolved.is_some(),
                resolved_path: resolved,
            }
        })
        .collect()
}

/// Locates `galer-cli` next to the running binary or on PATH and formats a standard ACP v1
/// `mcpServers` stdio descriptor so external ACP agents (`agy acp`, `opencode acp`, `gemini`,
/// custom ACP) automatically receive GALER's 21 native chart-drawing, snapshot & trading MCP tools.
pub fn discover_galer_mcp_server() -> Option<Value> {
    let sibling = std::env::current_exe().ok().and_then(|exe| {
        let dir = exe.parent()?;
        let cand = if cfg!(windows) {
            dir.join("galer-cli.exe")
        } else {
            dir.join("galer-cli")
        };
        cand.is_file().then(|| cand.display().to_string())
    });
    let bin = sibling.or_else(|| find_on_path("galer-cli"))?;
    let mut env_list = Vec::new();
    if let Ok(db) = std::env::var("GALER_DB_PATH") {
        env_list.push(json!({ "name": "GALER_DB_PATH", "value": db }));
    }
    Some(json!({
        "name": "galer",
        "command": bin,
        "args": ["mcp"],
        "env": env_list
    }))
}

/// Supported external MCP client applications that GALER can configure automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum McpClientKind {
    ClaudeCode,
    Codex,
    Cursor,
}

impl McpClientKind {
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::Codex, Self::Cursor];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude-code" | "claudecode" => Some(Self::ClaudeCode),
            "codex" | "codex-cli" => Some(Self::Codex),
            "cursor" => Some(Self::Cursor),
            _ => None,
        }
    }
}

/// Detection & installation status for one external MCP client config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpClientStatus {
    pub client: McpClientKind,
    pub id: String,
    pub label: String,
    pub config_path: String,
    pub client_detected: bool,
    pub galer_installed: bool,
    pub binary_path: String,
}

/// Preview of the exact MCP config entry that [`install_mcp_config`] will write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpInstallPreview {
    pub client: McpClientKind,
    pub config_path: String,
    pub command: String,
    pub args: Vec<String>,
    pub snippet: String,
    pub already_installed: bool,
}

/// Resolves the best path to `galer-cli` (sibling binary first, then `PATH`, then `"galer-cli"`).
pub fn resolve_galer_cli_binary() -> String {
    let sibling = std::env::current_exe().ok().and_then(|exe| {
        let dir = exe.parent()?;
        let cand = if cfg!(windows) {
            dir.join("galer-cli.exe")
        } else {
            dir.join("galer-cli")
        };
        cand.is_file().then(|| cand.display().to_string())
    });
    sibling
        .or_else(|| find_on_path("galer-cli"))
        .unwrap_or_else(|| "galer-cli".to_owned())
}

fn user_home_dir_for_mcp() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

fn mcp_config_path_in_home(client: McpClientKind, home: &std::path::Path) -> std::path::PathBuf {
    match client {
        McpClientKind::ClaudeCode => home.join(".claude.json"),
        McpClientKind::Codex => home.join(".codex").join("config.toml"),
        McpClientKind::Cursor => home.join(".cursor").join("mcp.json"),
    }
}

fn mcp_client_dir_in_home(client: McpClientKind, home: &std::path::Path) -> std::path::PathBuf {
    match client {
        McpClientKind::ClaudeCode => home.join(".claude"),
        McpClientKind::Codex => home.join(".codex"),
        McpClientKind::Cursor => home.join(".cursor"),
    }
}

fn is_galer_installed_in_config(client: McpClientKind, config_path: &std::path::Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(config_path) else {
        return false;
    };
    match client {
        McpClientKind::ClaudeCode | McpClientKind::Cursor => serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.get("mcpServers").and_then(Value::as_object).cloned())
            .is_some_and(|servers| servers.contains_key("galer")),
        McpClientKind::Codex => raw.lines().any(|line| {
            let trimmed = line.trim();
            trimmed == "[mcp_servers.galer]" || trimmed == "[mcp_servers.\"galer\"]"
        }),
    }
}

fn escape_toml_basic_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn codex_mcp_section(command: &str) -> String {
    let escaped = escape_toml_basic_string(command);
    format!("[mcp_servers.galer]\ncommand = \"{escaped}\"\nargs = [\"mcp\"]\n")
}

fn upsert_codex_mcp_toml(existing: &str, command: &str) -> String {
    let section = codex_mcp_section(command);
    if existing.trim().is_empty() {
        return section;
    }
    let lines: Vec<&str> = existing.lines().collect();
    let mut start_idx: Option<usize> = None;
    let mut end_idx: usize = lines.len();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if start_idx.is_none() {
            if trimmed == "[mcp_servers.galer]" || trimmed == "[mcp_servers.\"galer\"]" {
                start_idx = Some(idx);
            }
        } else if trimmed.starts_with('[') && trimmed.ends_with(']') {
            end_idx = idx;
            break;
        }
    }
    if let Some(start) = start_idx {
        let mut out = String::new();
        for line in lines.get(..start).unwrap_or(&[]) {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(&section);
        let tail = lines.get(end_idx..).unwrap_or(&[]);
        if !tail.is_empty() {
            if !tail.first().is_some_and(|l| l.trim().is_empty()) {
                out.push('\n');
            }
            for line in tail {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    } else {
        let mut out = existing.trim_end().to_owned();
        out.push_str("\n\n");
        out.push_str(&section);
        out
    }
}

/// Detects Claude Code, Codex, and Cursor MCP configs under the current user's home directory.
pub fn detect_mcp_clients() -> Vec<McpClientStatus> {
    let home = user_home_dir_for_mcp();
    let mut statuses = detect_mcp_clients_in_home(&home, None);
    for st in &mut statuses {
        if !st.client_detected {
            let bin_found = match st.client {
                McpClientKind::ClaudeCode => find_on_path("claude").is_some(),
                McpClientKind::Codex => find_on_path("codex").is_some(),
                McpClientKind::Cursor => find_on_path("cursor").is_some(),
            };
            if bin_found {
                st.client_detected = true;
            }
        }
    }
    statuses
}

/// Testable variant of [`detect_mcp_clients`] operating strictly inside `home`.
pub fn detect_mcp_clients_in_home(
    home: &std::path::Path,
    galer_cli_bin: Option<&str>,
) -> Vec<McpClientStatus> {
    let bin = galer_cli_bin
        .map(str::to_owned)
        .unwrap_or_else(resolve_galer_cli_binary);
    McpClientKind::ALL
        .into_iter()
        .map(|client| {
            let config_path = mcp_config_path_in_home(client, home);
            let client_dir = mcp_client_dir_in_home(client, home);
            let client_detected = config_path.is_file() || client_dir.is_dir();
            let galer_installed = is_galer_installed_in_config(client, &config_path);
            McpClientStatus {
                client,
                id: client.id().to_owned(),
                label: client.label().to_owned(),
                config_path: config_path.display().to_string(),
                client_detected,
                galer_installed,
                binary_path: bin.clone(),
            }
        })
        .collect()
}

/// Returns a human-readable preview of the MCP server entry for `client`.
pub fn preview_mcp_install(client: McpClientKind) -> McpInstallPreview {
    let home = user_home_dir_for_mcp();
    preview_mcp_install_in_home(client, &home, None)
}

/// Testable variant of [`preview_mcp_install`] scoped to `home`.
pub fn preview_mcp_install_in_home(
    client: McpClientKind,
    home: &std::path::Path,
    galer_cli_bin: Option<&str>,
) -> McpInstallPreview {
    let bin = galer_cli_bin
        .map(str::to_owned)
        .unwrap_or_else(resolve_galer_cli_binary);
    let config_path = mcp_config_path_in_home(client, home);
    let already_installed = is_galer_installed_in_config(client, &config_path);
    let snippet = match client {
        McpClientKind::ClaudeCode => serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "galer": {
                    "type": "stdio",
                    "command": bin,
                    "args": ["mcp"]
                }
            }
        }))
        .unwrap_or_default(),
        McpClientKind::Cursor => serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "galer": {
                    "command": bin,
                    "args": ["mcp"]
                }
            }
        }))
        .unwrap_or_default(),
        McpClientKind::Codex => codex_mcp_section(&bin),
    };
    McpInstallPreview {
        client,
        config_path: config_path.display().to_string(),
        command: bin,
        args: vec!["mcp".to_owned()],
        snippet,
        already_installed,
    }
}

/// Idempotently installs or updates the `galer` MCP server entry in `client`'s config file,
/// preserving all existing user settings and other MCP servers.
pub fn install_mcp_config(client: McpClientKind) -> GalerResult<McpClientStatus> {
    let home = user_home_dir_for_mcp();
    install_mcp_config_in_home(client, &home, None)
}

/// Testable variant of [`install_mcp_config`] scoped to `home`.
pub fn install_mcp_config_in_home(
    client: McpClientKind,
    home: &std::path::Path,
    galer_cli_bin: Option<&str>,
) -> GalerResult<McpClientStatus> {
    let bin = galer_cli_bin
        .map(str::to_owned)
        .unwrap_or_else(resolve_galer_cli_binary);
    let config_path = mcp_config_path_in_home(client, home);
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            GalerError::InvalidInput(format!(
                "failed to create MCP config dir '{}': {e}",
                parent.display()
            ))
        })?;
    }

    match client {
        McpClientKind::ClaudeCode | McpClientKind::Cursor => {
            let mut root = if config_path.is_file() {
                let raw = std::fs::read_to_string(&config_path).map_err(|e| {
                    GalerError::InvalidInput(format!(
                        "failed to read '{}': {e}",
                        config_path.display()
                    ))
                })?;
                if raw.trim().is_empty() {
                    json!({})
                } else {
                    serde_json::from_str::<Value>(&raw).map_err(|e| {
                        GalerError::InvalidPayload(format!(
                            "existing MCP config '{}' is not valid JSON (refusing to overwrite): {e}",
                            config_path.display()
                        ))
                    })?
                }
            } else {
                json!({})
            };
            let root_obj = root.as_object_mut().ok_or_else(|| {
                GalerError::InvalidPayload(format!(
                    "existing MCP config '{}' root must be a JSON object",
                    config_path.display()
                ))
            })?;
            let servers_val = root_obj
                .entry("mcpServers".to_owned())
                .or_insert_with(|| json!({}));
            let servers_obj = servers_val.as_object_mut().ok_or_else(|| {
                GalerError::InvalidPayload(format!(
                    "'mcpServers' in '{}' must be a JSON object",
                    config_path.display()
                ))
            })?;
            let entry = if client == McpClientKind::ClaudeCode {
                json!({
                    "type": "stdio",
                    "command": bin,
                    "args": ["mcp"]
                })
            } else {
                json!({
                    "command": bin,
                    "args": ["mcp"]
                })
            };
            servers_obj.insert("galer".to_owned(), entry);
            let rendered = serde_json::to_string_pretty(&root)
                .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            std::fs::write(&config_path, format!("{rendered}\n")).map_err(|e| {
                GalerError::InvalidInput(format!(
                    "failed to write '{}': {e}",
                    config_path.display()
                ))
            })?;
        }
        McpClientKind::Codex => {
            let existing = if config_path.is_file() {
                std::fs::read_to_string(&config_path).map_err(|e| {
                    GalerError::InvalidInput(format!(
                        "failed to read '{}': {e}",
                        config_path.display()
                    ))
                })?
            } else {
                String::new()
            };
            let updated = upsert_codex_mcp_toml(&existing, &bin);
            std::fs::write(&config_path, updated).map_err(|e| {
                GalerError::InvalidInput(format!(
                    "failed to write '{}': {e}",
                    config_path.display()
                ))
            })?;
        }
    }

    Ok(McpClientStatus {
        client,
        id: client.id().to_owned(),
        label: client.label().to_owned(),
        config_path: config_path.display().to_string(),
        client_detected: true,
        galer_installed: true,
        binary_path: bin,
    })
}

fn binary_search_dirs(
    path_var: Option<&std::ffi::OsStr>,
    home: Option<&std::path::Path>,
    include_macos_defaults: bool,
) -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = path_var
        .map(|pv| std::env::split_paths(pv).collect())
        .unwrap_or_default();
    if include_macos_defaults {
        let mut mac_extras: Vec<std::path::PathBuf> = vec![
            std::path::PathBuf::from("/opt/homebrew/bin"),
            std::path::PathBuf::from("/usr/local/bin"),
            std::path::PathBuf::from("/Applications/Antigravity.app/Contents/Resources/app/bin"),
            std::path::PathBuf::from("/Applications/Antigravity.app/Contents/MacOS"),
        ];
        if let Some(h) = home {
            mac_extras.push(h.join(".local").join("bin"));
            mac_extras.push(h.join(".bun").join("bin"));
            mac_extras.push(h.join(".cargo").join("bin"));
            mac_extras.push(h.join(".npm-global").join("bin"));
            mac_extras.push(
                h.join("Applications")
                    .join("Antigravity.app")
                    .join("Contents")
                    .join("Resources")
                    .join("app")
                    .join("bin"),
            );
            mac_extras.push(
                h.join("Applications")
                    .join("Antigravity.app")
                    .join("Contents")
                    .join("MacOS"),
            );
        }
        for extra in mac_extras {
            if !dirs.iter().any(|d| d == &extra) {
                dirs.push(extra);
            }
        }
    }
    dirs
}

fn find_on_path(binary: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH");
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let dirs = binary_search_dirs(
        path_var.as_deref(),
        home.as_deref(),
        cfg!(target_os = "macos"),
    );
    let candidates: Vec<String> = if cfg!(target_os = "windows") {
        vec![
            format!("{binary}.exe"),
            format!("{binary}.cmd"),
            format!("{binary}.bat"),
            binary.to_owned(),
        ]
    } else {
        vec![binary.to_owned()]
    };
    for dir in dirs {
        for cand in &candidates {
            let full = dir.join(cand);
            if full.is_file() {
                return Some(full.display().to_string());
            }
        }
    }
    None
}

/// Active ACP session state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpSession {
    pub session_id: String,
    pub cwd: String,
    pub turns: usize,
    pub cancelled: bool,
}

/// Built-in GALER Agent Client Protocol (ACP) v1 Agent backed directly by [`GalerEngine`].
#[derive(Debug, Default)]
pub struct AcpAgent {
    initialized: bool,
    next_session: u64,
    next_tool_call: u64,
    pub sessions: BTreeMap<String, AcpSession>,
}

impl AcpAgent {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Processes a single ACP JSON-RPC 2.0 request and emits spec-compliant `session/update` notifications.
    pub fn handle_rpc(
        &mut self,
        engine: &mut GalerEngine,
        req: &JsonRpcRequest,
    ) -> AcpTurnOutput {
        let mut notifications = Vec::new();
        let response = match req.method.as_str() {
            "initialize" => {
                self.initialized = true;
                req.id.clone().map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": ACP_PROTOCOL_VERSION,
                            "agentCapabilities": {
                                "loadSession": false,
                                "promptCapabilities": {
                                    "image": false,
                                    "audio": false,
                                    "embeddedContext": true
                                },
                                "mcpCapabilities": {
                                    "http": false,
                                    "sse": false
                                }
                            },
                            "agentInfo": {
                                "name": "galer-acp-agent",
                                "title": "GALER Global Agentic Liquidity & Execution Router",
                                "version": env!("CARGO_PKG_VERSION")
                            },
                            "authMethods": []
                        }
                    })
                })
            }
            "session/new" => {
                self.next_session = self.next_session.saturating_add(1);
                let session_id = format!("galer-sess-{:05}", self.next_session);
                let cwd = req
                    .params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .unwrap_or(".")
                    .to_owned();
                self.sessions.insert(
                    session_id.clone(),
                    AcpSession {
                        session_id: session_id.clone(),
                        cwd,
                        turns: 0,
                        cancelled: false,
                    },
                );
                req.id.clone().map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "sessionId": session_id
                        }
                    })
                })
            }
            "session/cancel" => {
                if let Some(sid) = req.params.get("sessionId").and_then(Value::as_str)
                    && let Some(sess) = self.sessions.get_mut(sid) {
                        sess.cancelled = true;
                    }
                req.id.clone().map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {}
                    })
                })
            }
            "session/prompt" => {
                let session_id = req
                    .params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("galer-sess-00001")
                    .to_owned();
                let prompt_text = extract_prompt_text(&req.params);

                if let Some(sess) = self.sessions.get_mut(&session_id) {
                    sess.turns = sess.turns.saturating_add(1);
                    sess.cancelled = false;
                }

                let (reply, planned_calls) = self.execute_agent_turn(
                    engine,
                    &session_id,
                    &prompt_text,
                    &mut notifications,
                );

                // Emit final agent_message_chunk notification per ACP v1 schema.
                notifications.push(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": session_id,
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": {
                                "type": "text",
                                "text": reply
                            }
                        }
                    }
                }));

                req.id.clone().map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "stopReason": "end_turn",
                            "toolCallsExecuted": planned_calls
                        }
                    })
                })
            }
            "tools/list" => req.id.clone().map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": crate::tools::tool_definitions_json()
                    }
                })
            }),
            "tools/call" => {
                let name = req
                    .params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let arguments = req
                    .params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let call = crate::tools::AgentToolCall {
                    tool: name,
                    args: arguments,
                };
                let res = crate::tools::execute_tool_call(
                    engine,
                    &call,
                    crate::workflows::RuntimePermissionMode::FullAccess,
                );
                let is_err = res.tool_call.status == "failed";
                req.id.clone().map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": res.summary }],
                            "isError": is_err,
                            "toolCall": res.tool_call,
                            "symbolChanged": res.symbol_changed,
                            "drawingsMutated": res.drawings_mutated,
                            "snapshot": res.tool_call.snapshot,
                            "keyMetrics": res.tool_call.key_metrics
                        }
                    })
                })
            }
            "galer/dispatch" => {
                let cmd = req
                    .params
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let payload = req
                    .params
                    .get("payload")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let res = engine.dispatch(cmd, payload);
                req.id.clone().map(|id| match res {
                    Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32000, "message": e.to_string() }
                    }),
                })
            }
            "notifications/initialized" | "initialized" => None,
            "ping" => req.id.clone().map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {}
                })
            }),
            unknown => req.id.clone().map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("ACP method not found: {unknown}")
                    }
                })
            }),
        };

        AcpTurnOutput {
            notifications,
            response,
        }
    }

    /// Processes a Model Context Protocol (MCP `2024-11-05`) JSON-RPC 2.0 request.
    ///
    /// Serves spec-compliant `initialize` (`protocolVersion: "2024-11-05"`, `capabilities.tools`,
    /// `serverInfo.name = "galer-mcp"`), `notifications/initialized`, `ping`, `tools/list`, and
    /// `tools/call` for Claude Code, Codex, Cursor, and any standard MCP stdio client.
    pub fn handle_mcp_rpc(
        &mut self,
        engine: &mut GalerEngine,
        req: &JsonRpcRequest,
    ) -> AcpTurnOutput {
        let response = match req.method.as_str() {
            "initialize" => {
                self.initialized = true;
                req.id.clone().map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": MCP_PROTOCOL_VERSION,
                            "capabilities": {
                                "tools": {
                                    "listChanged": false
                                }
                            },
                            "serverInfo": {
                                "name": "galer-mcp",
                                "version": env!("CARGO_PKG_VERSION")
                            }
                        }
                    })
                })
            }
            "notifications/initialized" | "initialized" | "notifications/cancelled" => None,
            "ping" => req.id.clone().map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {}
                })
            }),
            "tools/list" => req.id.clone().map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": crate::tools::tool_definitions_json()
                    }
                })
            }),
            "tools/call" => {
                let name = req
                    .params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let arguments = req
                    .params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let call = crate::tools::AgentToolCall {
                    tool: name,
                    args: arguments,
                };
                let res = crate::tools::execute_tool_call(
                    engine,
                    &call,
                    crate::workflows::RuntimePermissionMode::FullAccess,
                );
                let is_err = res.tool_call.status == "failed";
                let body = if res.tool_call.detail.is_empty() || res.tool_call.detail == res.summary
                {
                    res.summary.clone()
                } else {
                    format!("{}\n{}", res.summary, res.tool_call.detail)
                };
                req.id.clone().map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": body }],
                            "isError": is_err
                        }
                    })
                })
            }
            unknown => req.id.clone().map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("MCP method not found: {unknown}")
                    }
                })
            }),
        };

        AcpTurnOutput {
            notifications: Vec::new(),
            response,
        }
    }

    fn emit_tool_step(
        &mut self,
        engine: &mut GalerEngine,
        session_id: &str,
        command_id: &str,
        payload: Value,
        notifications: &mut Vec<Value>,
    ) -> GalerResult<Value> {
        self.next_tool_call = self.next_tool_call.saturating_add(1);
        let call_id = format!("tc-{:05}", self.next_tool_call);

        notifications.push(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": call_id,
                    "title": format!("GALER `{command_id}`"),
                    "kind": "execute",
                    "status": "in_progress",
                    "rawInput": payload
                }
            }
        }));

        let res = engine.dispatch(command_id, payload);
        let (status, raw_out) = match &res {
            Ok(v) => ("completed", v.clone()),
            Err(e) => ("failed", json!({ "error": e.to_string() })),
        };

        notifications.push(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": call_id,
                    "status": status,
                    "rawOutput": raw_out
                }
            }
        }));

        res
    }

    fn execute_agent_turn(
        &mut self,
        engine: &mut GalerEngine,
        session_id: &str,
        prompt: &str,
        notifications: &mut Vec<Value>,
    ) -> (String, usize) {
        let lower = prompt.trim().to_lowercase();
        notifications.push(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {
                        "type": "text",
                        "text": format!("Routing ACP prompt through GALER CommandSpec engine: {prompt}")
                    }
                }
            }
        }));

        // Direct command invocation: `/cmd <command_id> <json>`
        if let Some(rest) = prompt.trim().strip_prefix("/cmd ") {
            let mut parts = rest.trim().splitn(2, ' ');
            let cmd = parts.next().unwrap_or("");
            let raw_json = parts.next().unwrap_or("{}");
            let payload = serde_json::from_str::<Value>(raw_json).unwrap_or_else(|_| json!({}));
            return match self.emit_tool_step(engine, session_id, cmd, payload, notifications) {
                Ok(v) => (format!("Executed `{cmd}`:\n{v}"), 1),
                Err(e) => (format!("Command `{cmd}` failed: {e}"), 1),
            };
        }

        if lower.contains("nbbo") || lower.contains("spread") || lower.contains("liquidity") {
            let nbbo = self.emit_tool_step(engine, session_id, "liquidity:nbbo", json!({}), notifications);
            let depth = self.emit_tool_step(
                engine,
                session_id,
                "liquidity:depth",
                json!({ "levels": 6 }),
                notifications,
            );
            return match (nbbo, depth) {
                (Ok(n), Ok(d)) => (
                    format!(
                        "Global Liquidity NBBO ({}): Bid {:.2} ({}) / Ask {:.2} ({}) | Spread {:.2} bps across {} venues | Book Imbalance {:+.2}%",
                        n.get("instrument").and_then(Value::as_str).unwrap_or("?"),
                        n.get("best_bid").and_then(Value::as_f64).unwrap_or(0.0),
                        n.get("best_bid_venue").and_then(Value::as_str).unwrap_or("?"),
                        n.get("best_ask").and_then(Value::as_f64).unwrap_or(0.0),
                        n.get("best_ask_venue").and_then(Value::as_str).unwrap_or("?"),
                        n.get("spread_bps").and_then(Value::as_f64).unwrap_or(0.0),
                        n.get("venue_count").and_then(Value::as_u64).unwrap_or(0),
                        d.get("imbalance").and_then(Value::as_f64).unwrap_or(0.0) * 100.0
                    ),
                    2,
                ),
                (Err(e), _) | (_, Err(e)) => (format!("Liquidity query failed: {e}"), 2),
            };
        }

        if lower.contains("route") || lower.contains("buy") || lower.contains("sell") {
            let parsed_intent = crate::tools::parse_order_intent(prompt);
            let side = parsed_intent
                .as_ref()
                .map_or_else(
                    || if lower.contains("sell") { "sell" } else { "buy" },
                    |i| i.side.as_str(),
                );
            let qty = parsed_intent
                .as_ref()
                .map(|i| i.quantity)
                .or_else(|| {
                    prompt
                        .split_whitespace()
                        .find_map(|tok| tok.parse::<f64>().ok())
                        .filter(|q| q.is_finite() && *q > 0.0)
                })
                .unwrap_or(0.5);
            let stop_loss = parsed_intent.as_ref().and_then(|i| i.stop_loss);
            let take_profit = parsed_intent.as_ref().and_then(|i| i.take_profit);
            let resolved_sym = parsed_intent
                .as_ref()
                .and_then(|i| i.symbol.as_deref())
                .and_then(|raw| crate::tools::resolve_instrument_id_opt(engine, raw));
            let mut plan_payload = json!({ "side": side, "quantity": qty });
            if let Some(ref sym_id) = resolved_sym
                && let Some(obj) = plan_payload.as_object_mut()
            {
                obj.insert("symbol".to_owned(), json!(sym_id.as_str()));
            }
            let plan = self.emit_tool_step(
                engine,
                session_id,
                "router:plan",
                plan_payload,
                notifications,
            );
            return match plan {
                Ok(p) => {
                    let legs = p
                        .get("legs")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    let mut summary = format!(
                        "Smart Route Plan {} ({} {:.4} @ VWAP {:.2}, net {:.2}, slip {:.2} bps, {} venue legs).",
                        p.get("plan_id").and_then(Value::as_str).unwrap_or("?"),
                        side.to_uppercase(),
                        qty,
                        p.get("vwap_price").and_then(Value::as_f64).unwrap_or(0.0),
                        p.get("net_vwap_price").and_then(Value::as_f64).unwrap_or(0.0),
                        p.get("estimated_slippage_bps").and_then(Value::as_f64).unwrap_or(0.0),
                        legs
                    );
                    let wants_plan_only = lower.starts_with("plan ")
                        || lower.contains("plan only")
                        || lower.contains("plan-only");
                    let should_execute = !wants_plan_only
                        && (lower.contains("execute")
                            || lower.contains("paper")
                            || crate::tools::is_imperative_order_request(prompt));
                    if should_execute {
                        let order_type = parsed_intent
                            .as_ref()
                            .map_or("market", |i| i.order_type.as_str());
                        let limit_price = parsed_intent.as_ref().and_then(|i| i.limit_price);
                        let stop_price = parsed_intent.as_ref().and_then(|i| i.stop_price);
                        let post_only = parsed_intent.as_ref().is_some_and(|i| i.post_only);
                        let reduce_only = parsed_intent.as_ref().is_some_and(|i| i.reduce_only);
                        let tif = parsed_intent.as_ref().and_then(|i| i.time_in_force.as_deref());

                        let mut exec_payload = if order_type != "market" {
                            let mut obj = json!({
                                "side": side,
                                "quantity": qty,
                                "orderType": order_type,
                            });
                            if let Some(m) = obj.as_object_mut() {
                                if let Some(ref sym_id) = resolved_sym {
                                    m.insert("symbol".to_owned(), json!(sym_id.as_str()));
                                }
                                if let Some(lp) = limit_price {
                                    m.insert("limitPrice".to_owned(), json!(lp));
                                }
                                if let Some(sp) = stop_price {
                                    m.insert("stopPrice".to_owned(), json!(sp));
                                }
                                if post_only {
                                    m.insert("postOnly".to_owned(), json!(true));
                                }
                                if reduce_only {
                                    m.insert("reduceOnly".to_owned(), json!(true));
                                }
                                if let Some(t) = tif {
                                    m.insert("timeInForce".to_owned(), json!(t));
                                }
                            }
                            obj
                        } else if let Some(pid) = p.get("plan_id").and_then(Value::as_str) {
                            json!({ "planId": pid })
                        } else {
                            json!({ "side": side, "quantity": qty, "orderType": "market" })
                        };
                        if let Some(obj) = exec_payload.as_object_mut() {
                            if let Some(sl) = stop_loss {
                                obj.insert("stopLoss".to_owned(), json!(sl));
                            }
                            if let Some(tp) = take_profit {
                                obj.insert("takeProfit".to_owned(), json!(tp));
                            }
                        }
                        if let Ok(fill) = self.emit_tool_step(
                            engine,
                            session_id,
                            "router:executePaper",
                            exec_payload,
                            notifications,
                        ) {
                            let bracket_note = match (stop_loss, take_profit) {
                                (Some(sl), Some(tp)) => format!(" | SL ${sl:.2} / TP ${tp:.2}"),
                                (Some(sl), None) => format!(" | SL ${sl:.2}"),
                                (None, Some(tp)) => format!(" | TP ${tp:.2}"),
                                (None, None) => String::new(),
                            };
                            let fill_id = fill
                                .get("receipt_id")
                                .and_then(Value::as_str)
                                .or_else(|| {
                                    fill.get("order")
                                        .and_then(|o| o.get("order_id"))
                                        .and_then(Value::as_str)
                                })
                                .unwrap_or("ok");
                            summary.push_str(&format!(
                                " Paper filled: {fill_id} (fees ${:.2}){bracket_note}.",
                                fill.get("total_fees").and_then(Value::as_f64).unwrap_or(0.0)
                            ));
                            return (summary, 2);
                        }
                    }
                    (summary, 1)
                }
                Err(e) => (format!("Route rejected by RiskPolicy: {e}"), 1),
            };
        }

        if lower.contains("backtest") {
            return match self.emit_tool_step(engine, session_id, "quant:backtest", json!({}), notifications) {
                Ok(bt) => {
                    let s = bt.get("summary");
                    (
                        format!(
                            "Backtest {} complete ({} bars): Net PnL ${:.2} | Trades {} ({}W/{}L) | Max DD {:.2}%",
                            bt.get("run_token").and_then(Value::as_str).unwrap_or("?"),
                            bt.get("bars").and_then(Value::as_u64).unwrap_or(0),
                            s.and_then(|v| v.get("net_profit")).and_then(Value::as_f64).unwrap_or(0.0),
                            s.and_then(|v| v.get("total_trades")).and_then(Value::as_u64).unwrap_or(0),
                            s.and_then(|v| v.get("wins")).and_then(Value::as_u64).unwrap_or(0),
                            s.and_then(|v| v.get("losses")).and_then(Value::as_u64).unwrap_or(0),
                            s.and_then(|v| v.get("max_drawdown")).and_then(Value::as_f64).unwrap_or(0.0) * 100.0
                        ),
                        1,
                    )
                }
                Err(e) => (format!("Backtest failed: {e}"), 1),
            };
        }

        if lower.contains("alert") {
            return match self.emit_tool_step(engine, session_id, "alerts:create", json!({}), notifications) {
                Ok(a) => (
                    format!(
                        "Alert rule created: {} ({})",
                        a.get("id").and_then(Value::as_str).unwrap_or("?"),
                        a.get("title").and_then(Value::as_str).unwrap_or("?")
                    ),
                    1,
                ),
                Err(e) => (format!("Alert creation failed: {e}"), 1),
            };
        }

        if lower.contains("light") || lower.contains("dark") {
            let mode = if lower.contains("light") { "light" } else { "dark" };
            let _ = self.emit_tool_step(
                engine,
                session_id,
                "theme:set",
                json!({ "mode": mode }),
                notifications,
            );
            return (format!("Switched GALER UI theme to {mode}."), 1);
        }

        // Real unified 18-tool market analysis & chart drawing planner (lines, trendlines, Fibs, FVG/OB, R:R setups, indicators, Pine v6, alerts)!
        let planned_tools = crate::tools::plan_algorithmic_tools_for_prompt(engine, prompt);
        if !planned_tools.is_empty() {
            let mut results = Vec::new();
            for call in &planned_tools {
                self.next_tool_call = self.next_tool_call.saturating_add(1);
                let call_id = format!("tc-{:05}", self.next_tool_call);
                notifications.push(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": session_id,
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": call_id,
                            "title": format!("GALER `{}`", call.tool),
                            "kind": "execute",
                            "status": "in_progress",
                            "rawInput": call.args
                        }
                    }
                }));
                let res = crate::tools::execute_tool_call(
                    engine,
                    call,
                    crate::workflows::RuntimePermissionMode::FullAccess,
                );
                notifications.push(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": session_id,
                        "update": {
                            "sessionUpdate": "tool_call_update",
                            "toolCallId": call_id,
                            "status": res.tool_call.status,
                            "rawOutput": {
                                "summary": res.summary,
                                "detail": res.tool_call.detail,
                                "category": res.tool_call.category,
                                "elapsedMs": res.tool_call.elapsed_ms,
                                "keyMetrics": res.tool_call.key_metrics,
                                "snapshot": res.tool_call.snapshot
                            }
                        }
                    }
                }));
                results.push(res);
            }
            let brief = crate::tools::synthesize_expert_trader_desk_brief(
                engine,
                &results,
                crate::workflows::RuntimePermissionMode::FullAccess,
            );
            return (brief, results.len());
        }

        // Default institutional desk brief grounded in live bars, indicators, pivots & NBBO
        let _ = self.emit_tool_step(engine, session_id, "diagnostics:collect", json!({}), notifications);
        let brief = crate::tools::synthesize_expert_trader_desk_brief(
            engine,
            &[],
            crate::workflows::RuntimePermissionMode::FullAccess,
        );
        (brief, 1)
    }

    /// Runs a blocking line-delimited JSON-RPC 2.0 ACP agent loop over any `BufRead` / `Write`.
    pub fn serve_stdio<R: BufRead, W: Write>(
        &mut self,
        engine: &mut GalerEngine,
        mut reader: R,
        mut writer: W,
    ) -> GalerResult<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let bytes = reader
                .read_line(&mut line)
                .map_err(|e| GalerError::Network(format!("acp stdio read error: {e}")))?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
                Ok(r) => r,
                Err(e) => {
                    let err_msg = json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": -32700, "message": format!("parse error: {e}") }
                    });
                    writeln!(writer, "{err_msg}")
                        .map_err(|w| GalerError::Network(format!("acp write error: {w}")))?;
                    let _ = writer.flush();
                    continue;
                }
            };
            let turn = self.handle_rpc(engine, &req);
            for notif in turn.notifications {
                writeln!(writer, "{notif}")
                    .map_err(|w| GalerError::Network(format!("acp notify write error: {w}")))?;
            }
            if let Some(resp) = turn.response {
                writeln!(writer, "{resp}")
                    .map_err(|w| GalerError::Network(format!("acp response write error: {w}")))?;
            }
            writer
                .flush()
                .map_err(|w| GalerError::Network(format!("acp flush error: {w}")))?;
        }
        Ok(())
    }

    /// Runs a blocking line-delimited JSON-RPC 2.0 MCP (`2024-11-05`) stdio server loop.
    pub fn serve_mcp_stdio<R: BufRead, W: Write>(
        &mut self,
        engine: &mut GalerEngine,
        mut reader: R,
        mut writer: W,
    ) -> GalerResult<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let bytes = reader
                .read_line(&mut line)
                .map_err(|e| GalerError::Network(format!("mcp stdio read error: {e}")))?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
                Ok(r) => r,
                Err(e) => {
                    let err_msg = json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": -32700, "message": format!("parse error: {e}") }
                    });
                    writeln!(writer, "{err_msg}")
                        .map_err(|w| GalerError::Network(format!("mcp write error: {w}")))?;
                    let _ = writer.flush();
                    continue;
                }
            };
            let turn = self.handle_mcp_rpc(engine, &req);
            if let Some(resp) = turn.response {
                writeln!(writer, "{resp}")
                    .map_err(|w| GalerError::Network(format!("mcp response write error: {w}")))?;
                writer
                    .flush()
                    .map_err(|w| GalerError::Network(format!("mcp flush error: {w}")))?;
            }
        }
        Ok(())
    }
}

fn extract_prompt_text(params: &Value) -> String {
    if let Some(arr) = params.get("prompt").and_then(Value::as_array) {
        let mut out = Vec::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(Value::as_str) {
                out.push(t);
            }
        }
        if !out.is_empty() {
            return out.join("\n");
        }
    }
    params
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// Metadata returned by a live ACP v1 `initialize` handshake against an external agent binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpHandshakeInfo {
    pub protocol_version: u32,
    pub agent_name: String,
    pub agent_title: String,
    pub agent_version: Option<String>,
    pub auth_methods: Vec<String>,
}

/// Permission option proposed by an external ACP agent in `session/request_permission`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpPermissionOption {
    pub option_id: String,
    pub kind: String,
    pub name: String,
}

/// Structured server-to-client `session/request_permission` payload from an ACP agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpPermissionRequest {
    pub session_id: String,
    pub tool_call_id: String,
    pub title: String,
    pub kind: String,
    pub options: Vec<AcpPermissionOption>,
}

/// Decision returned by GALER's ACP permission gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AcpPermissionDecision {
    AllowOption(String),
    Deny,
}

/// Built-in permission policy for [`AcpStdioClient`] when no custom interactive callback is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AcpPermissionPolicy {
    DenyAll,
    #[default]
    ReadOnlyOnly,
    AllowAll,
}

impl AcpPermissionPolicy {
    pub const fn from_runtime_mode(mode: crate::workflows::RuntimePermissionMode) -> Self {
        match mode {
            crate::workflows::RuntimePermissionMode::PlanOnly => Self::DenyAll,
            crate::workflows::RuntimePermissionMode::ApprovalRequired
            | crate::workflows::RuntimePermissionMode::AutoAcceptEdits => Self::ReadOnlyOnly,
            crate::workflows::RuntimePermissionMode::FullAccess => Self::AllowAll,
        }
    }
}

/// Interactive permission callback invoked on `session/request_permission`.
pub type AcpPermissionHandler =
    Arc<dyn Fn(&AcpPermissionRequest) -> AcpPermissionDecision + Send + Sync>;

/// Parses a `session/request_permission` params JSON object into [`AcpPermissionRequest`].
pub fn parse_acp_permission_request(params: &Value) -> AcpPermissionRequest {
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let tool_call = params.get("toolCall");
    let tool_call_id = tool_call
        .and_then(|tc| tc.get("toolCallId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let title = tool_call
        .and_then(|tc| tc.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let kind = tool_call
        .and_then(|tc| tc.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("other")
        .to_owned();
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let option_id = o.get("optionId").and_then(Value::as_str)?.to_owned();
                    let kind = o
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let name = o
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&option_id)
                        .to_owned();
                    Some(AcpPermissionOption {
                        option_id,
                        kind,
                        name,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    AcpPermissionRequest {
        session_id,
        tool_call_id,
        title,
        kind,
        options,
    }
}

fn pick_allow_option_id(options: &[AcpPermissionOption]) -> String {
    options
        .iter()
        .find(|o| matches!(o.kind.as_str(), "allow_once" | "allow_always"))
        .or_else(|| options.first())
        .map_or_else(|| "allow_once".to_owned(), |o| o.option_id.clone())
}

fn is_read_only_permission_request(req: &AcpPermissionRequest) -> bool {
    let kind_lower = req.kind.trim().to_ascii_lowercase();
    let title_lower = req.title.to_ascii_lowercase();
    let kind_is_read_only = matches!(
        kind_lower.as_str(),
        "read" | "search" | "fetch" | "think" | "query" | "inspect"
    );
    let title_is_mutating = [
        "write",
        "edit",
        "delete",
        "remove",
        "rm ",
        "exec",
        "shell",
        "bash",
        "powershell",
        "cmd",
        "router:execute",
        "place_paper_order",
        "place order",
        "trade",
    ]
    .iter()
    .any(|kw| title_lower.contains(kw));
    kind_is_read_only && !title_is_mutating
}

/// Evaluates an incoming ACP `session/request_permission` against an optional interactive callback
/// or built-in [`AcpPermissionPolicy`]. Never blindly approves mutating calls in `ReadOnlyOnly` or `DenyAll`.
pub fn evaluate_acp_permission(
    policy: AcpPermissionPolicy,
    handler: Option<&AcpPermissionHandler>,
    req: &AcpPermissionRequest,
) -> AcpPermissionDecision {
    if let Some(cb) = handler {
        return cb(req);
    }
    match policy {
        AcpPermissionPolicy::DenyAll => AcpPermissionDecision::Deny,
        AcpPermissionPolicy::ReadOnlyOnly => {
            if is_read_only_permission_request(req) {
                AcpPermissionDecision::AllowOption(pick_allow_option_id(&req.options))
            } else {
                AcpPermissionDecision::Deny
            }
        }
        AcpPermissionPolicy::AllowAll => {
            AcpPermissionDecision::AllowOption(pick_allow_option_id(&req.options))
        }
    }
}

/// Builds the JSON-RPC 2.0 response for a server-to-client `session/request_permission` call.
pub fn build_acp_permission_reply(
    srv_id: Value,
    params: &Value,
    policy: AcpPermissionPolicy,
    handler: Option<&AcpPermissionHandler>,
) -> Value {
    let req = parse_acp_permission_request(params);
    match evaluate_acp_permission(policy, handler, &req) {
        AcpPermissionDecision::AllowOption(opt_id) => json!({
            "jsonrpc": "2.0",
            "id": srv_id,
            "result": {
                "outcome": {
                    "outcome": "selected",
                    "optionId": opt_id
                }
            }
        }),
        AcpPermissionDecision::Deny => {
            if let Some(reject_opt) = req
                .options
                .iter()
                .find(|o| matches!(o.kind.as_str(), "reject_once" | "reject_always"))
            {
                json!({
                    "jsonrpc": "2.0",
                    "id": srv_id,
                    "result": {
                        "outcome": {
                            "outcome": "selected",
                            "optionId": reject_opt.option_id
                        }
                    }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": srv_id,
                    "result": {
                        "outcome": {
                            "outcome": "cancelled"
                        }
                    }
                })
            }
        }
    }
}

/// External ACP v1 subprocess client (connects GPUI to any ACP agent binary over JSON-RPC stdio,
/// mounts GALER's native 32-tool `galer-cli mcp` server, and enforces a configurable permission gate).
pub struct AcpStdioClient {
    child: Arc<Mutex<Option<Child>>>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    pub session_id: Option<String>,
    pub agent_name: String,
    pub agent_version: Option<String>,
    pub auth_methods: Vec<String>,
    permission_policy: AcpPermissionPolicy,
    permission_handler: Option<AcpPermissionHandler>,
}

impl std::fmt::Debug for AcpStdioClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpStdioClient")
            .field("next_id", &self.next_id)
            .field("session_id", &self.session_id)
            .field("agent_name", &self.agent_name)
            .field("agent_version", &self.agent_version)
            .field("auth_methods", &self.auth_methods)
            .field("permission_policy", &self.permission_policy)
            .field("has_permission_handler", &self.permission_handler.is_some())
            .finish()
    }
}

#[cfg(target_os = "windows")]
fn apply_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn apply_no_window(_cmd: &mut Command) {}

impl AcpStdioClient {
    pub fn spawn(program: &str, args: &[&str], cwd: &str) -> GalerResult<Self> {
        let mcp_servers: Vec<Value> = discover_galer_mcp_server().into_iter().collect();
        Self::spawn_with_mcp_and_cancel(program, args, cwd, &mcp_servers, None)
    }

    pub fn spawn_with_cancel(
        program: &str,
        args: &[&str],
        cwd: &str,
        cancel: Option<&crate::workflows::TurnCancelHandle>,
    ) -> GalerResult<Self> {
        let mcp_servers: Vec<Value> = discover_galer_mcp_server().into_iter().collect();
        Self::spawn_with_mcp_and_cancel(program, args, cwd, &mcp_servers, cancel)
    }

    pub fn spawn_with_mcp(
        program: &str,
        args: &[&str],
        cwd: &str,
        mcp_servers: &[Value],
    ) -> GalerResult<Self> {
        Self::spawn_with_mcp_and_cancel(program, args, cwd, mcp_servers, None)
    }

    pub fn spawn_with_mcp_and_cancel(
        program: &str,
        args: &[&str],
        cwd: &str,
        mcp_servers: &[Value],
        cancel: Option<&crate::workflows::TurnCancelHandle>,
    ) -> GalerResult<Self> {
        Self::spawn_with_options(
            program,
            args,
            cwd,
            mcp_servers,
            &[],
            cancel,
            AcpPermissionPolicy::ReadOnlyOnly,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_options(
        program: &str,
        args: &[&str],
        cwd: &str,
        mcp_servers: &[Value],
        env_vars: &[(String, String)],
        cancel: Option<&crate::workflows::TurnCancelHandle>,
        permission_policy: AcpPermissionPolicy,
        permission_handler: Option<AcpPermissionHandler>,
    ) -> GalerResult<Self> {
        if cancel.is_some_and(crate::workflows::TurnCancelHandle::is_cancelled) {
            return Err(GalerError::Network("ACP turn cancelled".to_owned()));
        }
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env_vars {
            if !k.trim().is_empty() {
                cmd.env(k, v);
            }
        }
        apply_no_window(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| GalerError::Network(format!("spawn ACP agent '{program}' failed: {e}")))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| GalerError::Network("ACP child stdin unavailable".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GalerError::Network("ACP child stdout unavailable".to_owned()))?;

        let child_slot = match cancel {
            Some(handle) => match handle.register_child(child) {
                Some(slot) => slot,
                None => return Err(GalerError::Network("ACP turn cancelled".to_owned())),
            },
            None => Arc::new(Mutex::new(Some(child))),
        };

        let mut client = Self {
            child: child_slot,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
            session_id: None,
            agent_name: program.to_owned(),
            agent_version: None,
            auth_methods: Vec::new(),
            permission_policy,
            permission_handler,
        };

        let init = client.request(
            "initialize",
            json!({
                "protocolVersion": ACP_PROTOCOL_VERSION,
                "clientCapabilities": {},
                "clientInfo": {
                    "name": "galer-desktop",
                    "title": "GALER GPUI Workstation",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )?;
        if let Some(info) = init.get("agentInfo") {
            if let Some(name) = info.get("name").and_then(Value::as_str) {
                client.agent_name = name.to_owned();
            }
            if let Some(ver) = info.get("version").and_then(Value::as_str) {
                client.agent_version = Some(ver.to_owned());
            }
        }
        if let Some(methods) = init.get("authMethods").and_then(Value::as_array) {
            for m in methods {
                if let Some(id) = m.get("id").and_then(Value::as_str) {
                    client.auth_methods.push(id.to_owned());
                } else if let Some(s) = m.as_str() {
                    client.auth_methods.push(s.to_owned());
                }
            }
        }
        let sess = client.request(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": mcp_servers }),
        )?;
        client.session_id = sess
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(client)
    }

    /// Performs a lightweight ACP v1 `initialize`-only probe against an external ACP stdio binary
    /// to verify liveness, protocol version, and declared `authMethods` without opening a full session.
    pub fn probe_initialize(program: &str, args: &[&str]) -> GalerResult<AcpHandshakeInfo> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        apply_no_window(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| GalerError::Network(format!("spawn ACP agent '{program}' failed: {e}")))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| GalerError::Network("ACP child stdin unavailable".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GalerError::Network("ACP child stdout unavailable".to_owned()))?;

        let mut client = Self {
            child: Arc::new(Mutex::new(Some(child))),
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
            session_id: None,
            agent_name: program.to_owned(),
            agent_version: None,
            auth_methods: Vec::new(),
            permission_policy: AcpPermissionPolicy::DenyAll,
            permission_handler: None,
        };

        let init = client.request(
            "initialize",
            json!({
                "protocolVersion": ACP_PROTOCOL_VERSION,
                "clientCapabilities": {},
                "clientInfo": {
                    "name": "galer-desktop",
                    "title": "GALER GPUI Workstation",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )?;

        let protocol_version = init
            .get("protocolVersion")
            .and_then(Value::as_u64)
            .unwrap_or(u64::from(ACP_PROTOCOL_VERSION)) as u32;
        let agent_name = init
            .get("agentInfo")
            .and_then(|i| i.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(program)
            .to_owned();
        let agent_title = init
            .get("agentInfo")
            .and_then(|i| i.get("title"))
            .and_then(Value::as_str)
            .unwrap_or(&agent_name)
            .to_owned();
        let agent_version = init
            .get("agentInfo")
            .and_then(|i| i.get("version"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let auth_methods = init
            .get("authMethods")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| {
                        m.get("id")
                            .and_then(Value::as_str)
                            .or_else(|| m.as_str())
                            .map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(AcpHandshakeInfo {
            protocol_version,
            agent_name,
            agent_title,
            agent_version,
            auth_methods,
        })
    }

    pub fn permission_policy(&self) -> AcpPermissionPolicy {
        self.permission_policy
    }

    pub fn set_permission_policy(&mut self, policy: AcpPermissionPolicy) {
        self.permission_policy = policy;
    }

    pub fn set_permission_handler(&mut self, handler: Option<AcpPermissionHandler>) {
        self.permission_handler = handler;
    }

    fn request(&mut self, method: &str, params: Value) -> GalerResult<Value> {
        let (res, _) = self.request_with_updates(method, params)?;
        Ok(res)
    }

    pub fn prompt(&mut self, text: &str) -> GalerResult<AcpChatEntry> {
        let sid = self
            .session_id
            .clone()
            .ok_or_else(|| GalerError::InvalidInput("ACP session not initialized".to_owned()))?;
        let (_, updates) = self.request_with_updates(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": text }]
            }),
        )?;
        let mut chunks = Vec::new();
        let mut tools = Vec::new();
        for u in updates {
            let upd = u.get("params").and_then(|p| p.get("update"));
            let kind = upd.and_then(|x| x.get("sessionUpdate")).and_then(Value::as_str);
            if kind == Some("agent_message_chunk") {
                if let Some(t) = upd
                    .and_then(|x| x.get("content"))
                    .and_then(|c| c.get("text"))
                    .and_then(Value::as_str)
                {
                    chunks.push(t.to_owned());
                }
            } else if kind == Some("tool_call")
                && let Some(title) = upd.and_then(|x| x.get("title")).and_then(Value::as_str) {
                    tools.push(title.to_owned());
                }
        }
        Ok(AcpChatEntry {
            role: self.agent_name.clone(),
            text: chunks.join(""),
            tool_calls: tools,
        })
    }

    fn request_with_updates(&mut self, method: &str, params: Value) -> GalerResult<(Value, Vec<Value>)> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        writeln!(self.stdin, "{msg}")
            .map_err(|e| GalerError::Network(format!("ACP write failed: {e}")))?;
        self.stdin
            .flush()
            .map_err(|e| GalerError::Network(format!("ACP flush failed: {e}")))?;

        let mut updates = Vec::new();
        let mut line = String::new();
        loop {
            line.clear();
            let n = self
                .stdout
                .read_line(&mut line)
                .map_err(|e| GalerError::Network(format!("ACP read failed: {e}")))?;
            if n == 0 {
                return Err(GalerError::Network("ACP agent exited unexpectedly".to_owned()));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.starts_with('{') {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            // Handle incoming server-to-client JSON-RPC requests (e.g. `session/request_permission`)
            if let (Some(srv_method), Some(srv_id)) = (
                val.get("method").and_then(Value::as_str),
                val.get("id").cloned(),
            ) {
                let reply = if srv_method == "session/request_permission" {
                    let params = val.get("params").unwrap_or(&Value::Null);
                    build_acp_permission_reply(
                        srv_id,
                        params,
                        self.permission_policy,
                        self.permission_handler.as_ref(),
                    )
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": srv_id,
                        "error": { "code": -32601, "message": format!("Unsupported client RPC: {srv_method}") }
                    })
                };
                let _ = writeln!(self.stdin, "{reply}");
                let _ = self.stdin.flush();
                continue;
            }
            if val.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = val.get("error") {
                    return Err(GalerError::Network(format!("ACP error: {err}")));
                }
                return Ok((val.get("result").cloned().unwrap_or(Value::Null), updates));
            }
            updates.push(val);
        }
    }
}

impl Drop for AcpStdioClient {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn acp_lifecycle_initialize_session_prompt_executes_router() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut agent = AcpAgent::new();

        let init = agent.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(1)),
                method: "initialize".to_owned(),
                params: json!({ "protocolVersion": 1 }),
            },
        );
        assert!(agent.is_initialized());
        assert_eq!(
            init.response
                .unwrap()
                .get("result")
                .unwrap()
                .get("protocolVersion")
                .unwrap(),
            &json!(1)
        );

        let sess = agent.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(2)),
                method: "session/new".to_owned(),
                params: json!({ "cwd": "." }),
            },
        );
        let sid = sess
            .response
            .unwrap()
            .get("result")
            .unwrap()
            .get("sessionId")
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();

        let turn = agent.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(3)),
                method: "session/prompt".to_owned(),
                params: json!({
                    "sessionId": sid,
                    "prompt": [{ "type": "text", "text": "route buy 0.5 paper" }]
                }),
            },
        );
        // Should emit thought + tool_call + tool_call_update + tool_call + tool_call_update + agent_message_chunk
        assert!(turn.notifications.len() >= 4);
        assert_eq!(engine.router.receipts.len(), 1);
    }

    #[test]
    fn mcp_tools_list_and_call_draws_line_and_attaches_indicator() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut agent = AcpAgent::new();

        let list = agent.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(10)),
                method: "tools/list".to_owned(),
                params: json!({}),
            },
        );
        let tools_vec = list
            .response
            .unwrap()
            .get("result")
            .unwrap()
            .get("tools")
            .unwrap()
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(tools_vec.len(), 42);
        let tool_names: Vec<&str> = tools_vec
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        for required in [
            "get_news",
            "get_fundamentals",
            "get_economic_calendar",
            "get_crypto_derivatives",
            "web_fetch",
            "web_search",
        ] {
            assert!(tool_names.contains(&required), "ACP tools/list missing {required}");
        }

        let before = engine.drawings.objects.len();
        let draw_resp = agent.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(11)),
                method: "tools/call".to_owned(),
                params: json!({
                    "name": "draw_horizontal_line",
                    "arguments": { "price": 94_250.0, "label": "MCP Resistance" }
                }),
            },
        );
        let res_obj = draw_resp.response.unwrap().get("result").unwrap().clone();
        assert_eq!(res_obj.get("isError").unwrap(), &json!(false));
        assert_eq!(res_obj.get("drawingsMutated").unwrap(), &json!(true));
        assert_eq!(engine.drawings.objects.len(), before + 1);

        let snap_resp = agent.handle_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(12)),
                method: "tools/call".to_owned(),
                params: json!({
                    "name": "capture_chart_snapshot",
                    "arguments": { "reason": "MCP verification" }
                }),
            },
        );
        let snap_res = snap_resp.response.unwrap().get("result").unwrap().clone();
        assert_eq!(snap_res.get("isError").unwrap(), &json!(false));
        assert!(snap_res.get("snapshot").is_some_and(|v| v.is_object()));
    }

    #[test]
    fn mcp_protocol_2024_11_05_initialize_notifications_ping_and_tools_work() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut agent = AcpAgent::new();

        // 1. MCP initialize returns 2024-11-05, capabilities.tools, and serverInfo.name == "galer-mcp"
        let init = agent.handle_mcp_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(1)),
                method: "initialize".to_owned(),
                params: json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "claude-code", "version": "1.0.0" }
                }),
            },
        );
        let init_res = init.response.unwrap().get("result").unwrap().clone();
        assert_eq!(init_res.get("protocolVersion").unwrap(), &json!("2024-11-05"));
        assert_eq!(
            init_res
                .get("capabilities")
                .unwrap()
                .get("tools")
                .unwrap()
                .get("listChanged")
                .unwrap(),
            &json!(false)
        );
        assert_eq!(
            init_res
                .get("serverInfo")
                .unwrap()
                .get("name")
                .unwrap(),
            &json!("galer-mcp")
        );

        // 2. notifications/initialized emits no response
        let notif = agent.handle_mcp_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: None,
                method: "notifications/initialized".to_owned(),
                params: json!({}),
            },
        );
        assert!(notif.response.is_none());

        // 3. ping returns empty result object
        let ping = agent.handle_mcp_rpc(
            &mut engine,
            &JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(2)),
                method: "ping".to_owned(),
                params: json!({}),
            },
        );
        assert_eq!(ping.response.unwrap().get("result").unwrap(), &json!({}));

        // 4. serve_mcp_stdio round-trip over in-memory BufReader / Vec<u8>
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"capture_chart_snapshot\",\"arguments\":{\"reason\":\"mcp test\"}}}\n"
        );
        let mut out = Vec::new();
        agent
            .serve_mcp_stdio(&mut engine, std::io::Cursor::new(input.as_bytes()), &mut out)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect();
        // 3 responses (notification produces no line)
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines.first().unwrap().get("result").unwrap().get("protocolVersion").unwrap(),
            &json!("2024-11-05")
        );
        let mcp_tools = lines
            .get(1)
            .unwrap()
            .get("result")
            .unwrap()
            .get("tools")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(mcp_tools.len(), 42);
        assert!(
            mcp_tools
                .iter()
                .any(|t| t.get("name").and_then(Value::as_str) == Some("web_fetch"))
        );
        assert!(
            mcp_tools
                .iter()
                .any(|t| t.get("name").and_then(Value::as_str) == Some("web_search"))
        );
        let call_res = lines.get(2).unwrap().get("result").unwrap();
        assert_eq!(call_res.get("isError").unwrap(), &json!(false));
        assert!(
            call_res
                .get("content")
                .and_then(Value::as_array)
                .is_some_and(|arr| !arr.is_empty())
        );
    }

    #[test]
    fn mcp_client_config_installer_preserves_existing_claude_cursor_and_codex_configs() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_home = std::env::temp_dir().join(format!("galer-mcp-installer-test-{unique}"));
        std::fs::create_dir_all(temp_home.join(".codex")).unwrap();
        std::fs::create_dir_all(temp_home.join(".cursor")).unwrap();

        // Seed existing Claude, Cursor, and Codex config files with unrelated user entries
        std::fs::write(
            temp_home.join(".claude.json"),
            r#"{"theme":"dark","mcpServers":{"existing":{"command":"npx","args":["foo"]}}}"#,
        )
        .unwrap();
        std::fs::write(
            temp_home.join(".cursor").join("mcp.json"),
            r#"{"mcpServers":{"other":{"command":"node","args":["srv.js"]}}}"#,
        )
        .unwrap();
        std::fs::write(
            temp_home.join(".codex").join("config.toml"),
            "model = \"gpt-5.4\"\n\n[mcp_servers.other]\ncommand = \"other-cli\"\nargs = [\"serve\"]\n",
        )
        .unwrap();

        let bin = r"C:\Program Files\GALER\galer-cli.exe";
        let before = detect_mcp_clients_in_home(&temp_home, Some(bin));
        assert_eq!(before.len(), 3);
        assert!(before.iter().all(|s| s.client_detected && !s.galer_installed));

        let prev_codex = preview_mcp_install_in_home(McpClientKind::Codex, &temp_home, Some(bin));
        assert!(!prev_codex.already_installed);
        assert!(prev_codex.snippet.contains("[mcp_servers.galer]"));
        assert!(prev_codex.snippet.contains("\\\\Program Files\\\\GALER\\\\galer-cli.exe"));

        for client in McpClientKind::ALL {
            let st = install_mcp_config_in_home(client, &temp_home, Some(bin)).unwrap();
            assert!(st.galer_installed);
        }

        // Claude JSON preserves theme + existing server and adds galer
        let claude_json: Value = serde_json::from_str(
            &std::fs::read_to_string(temp_home.join(".claude.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(claude_json.get("theme").unwrap(), &json!("dark"));
        assert!(claude_json.get("mcpServers").unwrap().get("existing").is_some());
        assert_eq!(
            claude_json
                .get("mcpServers")
                .unwrap()
                .get("galer")
                .unwrap()
                .get("command")
                .unwrap(),
            &json!(bin)
        );

        // Cursor JSON preserves other server and adds galer
        let cursor_json: Value = serde_json::from_str(
            &std::fs::read_to_string(temp_home.join(".cursor").join("mcp.json")).unwrap(),
        )
        .unwrap();
        assert!(cursor_json.get("mcpServers").unwrap().get("other").is_some());
        assert_eq!(
            cursor_json
                .get("mcpServers")
                .unwrap()
                .get("galer")
                .unwrap()
                .get("args")
                .unwrap(),
            &json!(["mcp"])
        );

        // Codex TOML preserves model + [mcp_servers.other], adds [mcp_servers.galer], and is idempotent
        let codex_first =
            std::fs::read_to_string(temp_home.join(".codex").join("config.toml")).unwrap();
        assert!(codex_first.contains("model = \"gpt-5.4\""));
        assert!(codex_first.contains("[mcp_servers.other]"));
        assert!(codex_first.contains("[mcp_servers.galer]"));
        assert_eq!(codex_first.matches("[mcp_servers.galer]").count(), 1);

        // Second install updates in place without duplicating section
        install_mcp_config_in_home(McpClientKind::Codex, &temp_home, Some("galer-cli")).unwrap();
        let codex_second =
            std::fs::read_to_string(temp_home.join(".codex").join("config.toml")).unwrap();
        assert_eq!(codex_second.matches("[mcp_servers.galer]").count(), 1);
        assert!(codex_second.contains("command = \"galer-cli\""));
        assert!(codex_second.contains("[mcp_servers.other]"));

        let after = detect_mcp_clients_in_home(&temp_home, Some(bin));
        assert!(after.iter().all(|s| s.galer_installed));

        let _ = std::fs::remove_dir_all(&temp_home);
    }

    #[test]
    fn acp_permission_policy_and_callback_do_not_blindly_auto_approve_writes() {
        let mutating_params = json!({
            "sessionId": "s-1",
            "toolCall": {
                "toolCallId": "tc-1",
                "title": "Execute shell command",
                "kind": "execute"
            },
            "options": [
                { "optionId": "allow_once", "kind": "allow_once", "name": "Allow once" },
                { "optionId": "reject_once", "kind": "reject_once", "name": "Reject once" }
            ]
        });
        let read_params = json!({
            "sessionId": "s-1",
            "toolCall": {
                "toolCallId": "tc-2",
                "title": "Read OHLCV snapshot",
                "kind": "read"
            },
            "options": [
                { "optionId": "allow_once", "kind": "allow_once", "name": "Allow once" },
                { "optionId": "reject_once", "kind": "reject_once", "name": "Reject once" }
            ]
        });

        // ReadOnlyOnly denies mutating execute, allows read
        let deny_reply = build_acp_permission_reply(
            json!(9),
            &mutating_params,
            AcpPermissionPolicy::ReadOnlyOnly,
            None,
        );
        assert_eq!(
            deny_reply.pointer("/result/outcome/optionId").unwrap(),
            &json!("reject_once")
        );

        let allow_read = build_acp_permission_reply(
            json!(10),
            &read_params,
            AcpPermissionPolicy::ReadOnlyOnly,
            None,
        );
        assert_eq!(
            allow_read.pointer("/result/outcome/optionId").unwrap(),
            &json!("allow_once")
        );

        // DenyAll denies even read calls
        let deny_all = build_acp_permission_reply(
            json!(11),
            &read_params,
            AcpPermissionPolicy::DenyAll,
            None,
        );
        assert_eq!(
            deny_all.pointer("/result/outcome/optionId").unwrap(),
            &json!("reject_once")
        );

        // AllowAll permits mutating calls
        let allow_all = build_acp_permission_reply(
            json!(12),
            &mutating_params,
            AcpPermissionPolicy::AllowAll,
            None,
        );
        assert_eq!(
            allow_all.pointer("/result/outcome/optionId").unwrap(),
            &json!("allow_once")
        );

        // Custom interactive handler overrides built-in policy
        let handler: AcpPermissionHandler = Arc::new(|req| {
            if req.tool_call_id == "tc-1" {
                AcpPermissionDecision::Deny
            } else {
                AcpPermissionDecision::AllowOption("allow_once".to_owned())
            }
        });
        let custom_deny = build_acp_permission_reply(
            json!(13),
            &mutating_params,
            AcpPermissionPolicy::AllowAll,
            Some(&handler),
        );
        assert_eq!(
            custom_deny.pointer("/result/outcome/optionId").unwrap(),
            &json!("reject_once")
        );
    }

    #[test]
    fn macos_binary_search_dirs_include_homebrew_user_bins_and_antigravity_app() {
        let home = std::path::Path::new("/Users/alice");
        let dirs = binary_search_dirs(None, Some(home), true);
        assert!(dirs.contains(&std::path::PathBuf::from("/opt/homebrew/bin")));
        assert!(dirs.contains(&std::path::PathBuf::from("/usr/local/bin")));
        assert!(dirs.contains(&home.join(".local").join("bin")));
        assert!(dirs.contains(&home.join(".bun").join("bin")));
        assert!(dirs.contains(&std::path::PathBuf::from(
            "/Applications/Antigravity.app/Contents/Resources/app/bin"
        )));
    }
}
