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

pub const ACP_PROTOCOL_VERSION: u32 = 1;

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

fn find_on_path(binary: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    let candidates: Vec<String> = if cfg!(windows) {
        vec![
            format!("{binary}.exe"),
            format!("{binary}.cmd"),
            format!("{binary}.bat"),
            binary.to_owned(),
        ]
    } else {
        vec![binary.to_owned()]
    };
    for dir in std::env::split_paths(&path_var) {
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
            let side = if lower.contains("sell") { "sell" } else { "buy" };
            let qty = prompt
                .split_whitespace()
                .find_map(|tok| tok.parse::<f64>().ok())
                .unwrap_or(0.5);
            let plan = self.emit_tool_step(
                engine,
                session_id,
                "router:plan",
                json!({ "side": side, "quantity": qty }),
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
                    if (lower.contains("execute") || lower.contains("paper"))
                        && let Some(pid) = p.get("plan_id").and_then(Value::as_str)
                            && let Ok(fill) = self.emit_tool_step(
                                engine,
                                session_id,
                                "router:executePaper",
                                json!({ "planId": pid }),
                                notifications,
                            ) {
                                summary.push_str(&format!(
                                    " Paper filled: {} (fees ${:.2}).",
                                    fill.get("receipt_id").and_then(Value::as_str).unwrap_or("?"),
                                    fill.get("total_fees").and_then(Value::as_f64).unwrap_or(0.0)
                                ));
                                return (summary, 2);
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

/// External ACP v1 subprocess client (connects GPUI to any ACP agent binary over JSON-RPC stdio,
/// mounts GALER's native 18-tool `galer-cli mcp` server, and handles server-to-client permission RPCs).
#[derive(Debug)]
pub struct AcpStdioClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    pub session_id: Option<String>,
    pub agent_name: String,
    pub agent_version: Option<String>,
    pub auth_methods: Vec<String>,
}

#[cfg(windows)]
fn apply_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn apply_no_window(_cmd: &mut Command) {}

impl AcpStdioClient {
    pub fn spawn(program: &str, args: &[&str], cwd: &str) -> GalerResult<Self> {
        let mcp_servers: Vec<Value> = discover_galer_mcp_server().into_iter().collect();
        Self::spawn_with_mcp(program, args, cwd, &mcp_servers)
    }

    pub fn spawn_with_mcp(
        program: &str,
        args: &[&str],
        cwd: &str,
        mcp_servers: &[Value],
    ) -> GalerResult<Self> {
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
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
            session_id: None,
            agent_name: program.to_owned(),
            agent_version: None,
            auth_methods: Vec::new(),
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
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
            session_id: None,
            agent_name: program.to_owned(),
            agent_version: None,
            auth_methods: Vec::new(),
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
                    let opt_id = val
                        .get("params")
                        .and_then(|p| p.get("options"))
                        .and_then(Value::as_array)
                        .and_then(|arr| {
                            arr.iter()
                                .find(|o| {
                                    matches!(
                                        o.get("kind").and_then(Value::as_str),
                                        Some("allow_once" | "allow_always")
                                    )
                                })
                                .or_else(|| arr.first())
                                .and_then(|o| o.get("optionId").and_then(Value::as_str))
                        })
                        .unwrap_or("allow_once");
                    json!({
                        "jsonrpc": "2.0",
                        "id": srv_id,
                        "result": {
                            "outcome": {
                                "outcome": "selected",
                                "optionId": opt_id
                            }
                        }
                    })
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
        let _ = self.child.kill();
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
        let tools_arr = list
            .response
            .unwrap()
            .get("result")
            .unwrap()
            .get("tools")
            .unwrap()
            .as_array()
            .unwrap()
            .len();
        assert_eq!(tools_arr, 32);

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
}
