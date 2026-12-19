use galer_acp::{
    AcpAgent, McpClientKind, detect_mcp_clients, discover_provider_instances,
    discover_subscription_agents, install_mcp_config, preview_mcp_install,
    probe_provider_auth_live, tool_definitions_json,
};
use galer_engine::{GalerEngine, commands::all_commands};
use galer_render_cpu::{ChartScene, render_chart_cpu};
use galer_render_wgpu::render_with_oracle_parity;
use galer_storage::{GalerStorage, default_db_path};
use galer_types::{ColorScheme, GalerError, GalerResult, InstrumentId, PriceStyle, Timeframe};
use serde_json::{Value, json};
use std::io;
use std::path::PathBuf;

fn main() {
    if let Err(err) = run() {
        eprintln!("galer-cli error: {err}");
        std::process::exit(1);
    }
}

fn run() -> GalerResult<()> {
    let args: Vec<String> = std::env::args().collect();
    let sub = args.get(1).map(String::as_str).unwrap_or("help");

    let db_path = std::env::var("GALER_DB_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| default_db_path());

    match sub {
        "commands" => {
            let list = all_commands();
            let out = serde_json::to_string_pretty(list)
                .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            println!("{out}");
            Ok(())
        }
        "providers" => {
            let providers = discover_subscription_agents();
            let out = serde_json::to_string_pretty(&json!({
                "authRequired": false,
                "protocol": "agent-client-protocol-v1",
                "providers": providers,
            }))
            .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            println!("{out}");
            Ok(())
        }
        "dispatch" => {
            let cmd = args
                .get(2)
                .ok_or_else(|| GalerError::InvalidInput("usage: galer-cli dispatch <id> [json]".to_owned()))?;
            let raw_payload = args.get(3).map(String::as_str).unwrap_or("{}");
            let payload: Value = serde_json::from_str(raw_payload)
                .map_err(|e| GalerError::InvalidPayload(format!("invalid JSON payload: {e}")))?;

            let storage = GalerStorage::open(&db_path)?;
            let mut engine = GalerEngine::new_seeded()?;
            let _ = engine.hydrate_from_storage(&storage);
            let res = engine.dispatch(cmd, payload)?;
            let _ = engine.persist_to_storage(&storage);
            let out = serde_json::to_string_pretty(&res)
                .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            println!("{out}");
            Ok(())
        }
        "snapshot" => {
            let mut out_path = PathBuf::from("galer-snapshot.png");
            let mut symbol_opt: Option<String> = None;
            let mut tf_opt: Option<String> = None;
            let mut style_opt: Option<String> = None;
            let mut scheme = ColorScheme::Dark;
            let mut width = 1280_u32;
            let mut height = 720_u32;

            let mut idx = 2_usize;
            while idx < args.len() {
                let flag = args.get(idx).map(String::as_str).unwrap_or("");
                let next = args.get(idx.saturating_add(1)).map(String::as_str);
                match (flag, next) {
                    ("--out", Some(v)) => {
                        out_path = PathBuf::from(v);
                        idx = idx.saturating_add(2);
                    }
                    ("--symbol", Some(v)) => {
                        symbol_opt = Some(v.to_owned());
                        idx = idx.saturating_add(2);
                    }
                    ("--tf", Some(v)) => {
                        tf_opt = Some(v.to_owned());
                        idx = idx.saturating_add(2);
                    }
                    ("--style", Some(v)) => {
                        style_opt = Some(v.to_owned());
                        idx = idx.saturating_add(2);
                    }
                    ("--theme", Some("light")) => {
                        scheme = ColorScheme::Light;
                        idx = idx.saturating_add(2);
                    }
                    ("--theme", Some("dark")) => {
                        scheme = ColorScheme::Dark;
                        idx = idx.saturating_add(2);
                    }
                    ("--width", Some(v)) => {
                        width = v.parse().unwrap_or(1280);
                        idx = idx.saturating_add(2);
                    }
                    ("--height", Some(v)) => {
                        height = v.parse().unwrap_or(720);
                        idx = idx.saturating_add(2);
                    }
                    _ => {
                        idx = idx.saturating_add(1);
                    }
                }
            }

            let mut engine = GalerEngine::new_seeded()?;
            if let Some(s) = symbol_opt {
                let _ = engine.dispatch("chart:setSymbol", json!({ "symbol": s }))?;
            }
            if let Some(tf) = tf_opt {
                let _ = engine.dispatch("chart:setTimeframe", json!({ "timeframe": tf }))?;
            }
            if let Some(st) = style_opt {
                let _ = engine.dispatch("chart:setPriceStyle", json!({ "style": st }))?;
            }
            let _ = engine.dispatch("chart:addDrawing", json!({ "type": "hline" }));

            let sym = engine
                .active_symbol()
                .unwrap_or(InstrumentId::new("BINANCE:BTCUSDT")?);
            let tf = engine.active_timeframe();
            let style = engine
                .workspace
                .active_cell()
                .map_or(PriceStyle::Candles, |c| c.price_style);
            let series = engine.ensure_series(&sym, tf)?.clone();
            let plots = engine.active_indicator_plots()?;
            let drawings = engine.drawings.for_instrument(&sym);
            let depth = engine.liquidity.consolidated_depth(&sym, 12).ok();

            let scene = ChartScene {
                width,
                height,
                scheme,
                style,
                visible_bars: 120,
                series: &series,
                indicators: &plots,
                drawings: &drawings,
                depth: depth.as_ref(),
                show_depth_overlay: true,
            };
            let (frame, gpu_report) = render_with_oracle_parity(&scene)?;
            frame.write_png(&out_path)?;
            println!(
                "{}",
                json!({
                    "ok": true,
                    "path": out_path.display().to_string(),
                    "symbol": sym.as_str(),
                    "timeframe": tf.label(),
                    "style": style.id(),
                    "width": frame.width,
                    "height": frame.height,
                    "checksum": format!("{:#018x}", frame.fnv1a_checksum()),
                    "gpuAdapter": gpu_report.adapter_name,
                    "gpuBackend": gpu_report.backend,
                    "wgslValidated": gpu_report.shader_validated,
                    "gpuInstances": gpu_report.instance_count,
                })
            );
            Ok(())
        }
        "auth" => {
            let instances = discover_provider_instances();
            let probes: Vec<_> = instances
                .iter()
                .map(|p| {
                    let live = probe_provider_auth_live(p);
                    let discovered_ids: Vec<&str> = live
                        .discovered_models
                        .iter()
                        .map(|m| m.id.as_str())
                        .collect();
                    let effective_models_count = if live.discovered_models.is_empty() {
                        p.models.len()
                    } else {
                        live.discovered_models.len()
                    };
                    json!({
                        "id": p.id,
                        "label": p.label,
                        "binary": p.resolved_path,
                        "cliVersion": live.cli_version,
                        "loginCommand": p.login_command,
                        "status": live.status.label(),
                        "authDetail": live.auth_detail,
                        "authMethods": live.auth_methods,
                        "modelsCount": effective_models_count,
                        "discoveredModelsCount": live.discovered_models.len(),
                        "discoveredModelIds": discovered_ids,
                    })
                })
                .collect();
            let out = serde_json::to_string_pretty(&json!({
                "protocol": "agent-client-protocol-v1",
                "credentialStorage": "delegated-to-local-cli",
                "providers": probes,
            }))
            .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            println!("{out}");
            Ok(())
        }
        "models" => {
            let filter = args.get(2).map(|s| s.trim().to_ascii_lowercase());
            let instances = discover_provider_instances();
            let providers_out: Vec<_> = instances
                .iter()
                .filter(|p| {
                    filter
                        .as_deref()
                        .is_none_or(|f| f.is_empty() || p.id.to_ascii_lowercase().contains(f) || p.label.to_ascii_lowercase().contains(f))
                })
                .map(|p| {
                    let live = probe_provider_auth_live(p);
                    let discovered_count = live.discovered_models.len();
                    let models = if live.discovered_models.is_empty() {
                        p.models.clone()
                    } else {
                        live.discovered_models
                    };
                    let default_model_id = if models.iter().any(|m| m.id == p.default_model_id) {
                        p.default_model_id.clone()
                    } else {
                        models
                            .first()
                            .map_or_else(|| p.default_model_id.clone(), |m| m.id.clone())
                    };
                    json!({
                        "id": p.id,
                        "label": p.label,
                        "status": live.status.label(),
                        "cliVersion": live.cli_version,
                        "binary": p.resolved_path,
                        "defaultModelId": default_model_id,
                        "liveDiscoveredCount": discovered_count,
                        "modelsCount": models.len(),
                        "supportedRuntimeModes": p.supported_runtime_modes,
                        "models": models,
                    })
                })
                .collect();
            let out = serde_json::to_string_pretty(&json!({
                "protocol": "t3-model-capabilities-v1",
                "providers": providers_out,
            }))
            .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            println!("{out}");
            Ok(())
        }
        "tools" => {
            let out = serde_json::to_string_pretty(&json!({
                "protocol": "mcp-acp-v1",
                "tools": tool_definitions_json(),
            }))
            .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            println!("{out}");
            Ok(())
        }
        "acp" => {
            let mut engine = GalerEngine::new_seeded()?;
            if let Ok(storage) = GalerStorage::open(&db_path) {
                let _ = engine.hydrate_from_storage(&storage);
            }
            let mut agent = AcpAgent::new();
            let stdin = io::stdin();
            let stdout = io::stdout();
            let res = agent.serve_stdio(&mut engine, stdin.lock(), stdout.lock());
            if let Ok(storage) = GalerStorage::open(&db_path) {
                let _ = engine.persist_to_storage(&storage);
            }
            res
        }
        "mcp" => {
            let mut engine = GalerEngine::new_seeded()?;
            if let Ok(storage) = GalerStorage::open(&db_path) {
                let _ = engine.hydrate_from_storage(&storage);
            }
            let mut agent = AcpAgent::new();
            let stdin = io::stdin();
            let stdout = io::stdout();
            let res = agent.serve_mcp_stdio(&mut engine, stdin.lock(), stdout.lock());
            if let Ok(storage) = GalerStorage::open(&db_path) {
                let _ = engine.persist_to_storage(&storage);
            }
            res
        }
        "mcp-install" => {
            let action = args.get(2).map(String::as_str).unwrap_or("detect");
            match action {
                "detect" | "status" => {
                    let clients = detect_mcp_clients();
                    let out = serde_json::to_string_pretty(&json!({
                        "protocol": "mcp-2024-11-05",
                        "clients": clients,
                    }))
                    .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
                    println!("{out}");
                    Ok(())
                }
                "preview" => {
                    let raw = args.get(3).map(String::as_str).ok_or_else(|| {
                        GalerError::InvalidInput(
                            "usage: galer-cli mcp-install preview <claude-code|codex|cursor>"
                                .to_owned(),
                        )
                    })?;
                    let client = McpClientKind::from_id(raw).ok_or_else(|| {
                        GalerError::InvalidInput(format!(
                            "unknown MCP client '{raw}' (expected claude-code, codex, or cursor)"
                        ))
                    })?;
                    let prev = preview_mcp_install(client);
                    let out = serde_json::to_string_pretty(&prev)
                        .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
                    println!("{out}");
                    Ok(())
                }
                "install" => {
                    let raw = args.get(3).map(String::as_str).ok_or_else(|| {
                        GalerError::InvalidInput(
                            "usage: galer-cli mcp-install install <claude-code|codex|cursor>"
                                .to_owned(),
                        )
                    })?;
                    let client = McpClientKind::from_id(raw).ok_or_else(|| {
                        GalerError::InvalidInput(format!(
                            "unknown MCP client '{raw}' (expected claude-code, codex, or cursor)"
                        ))
                    })?;
                    let status = install_mcp_config(client)?;
                    let out = serde_json::to_string_pretty(&status)
                        .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
                    println!("{out}");
                    Ok(())
                }
                other => Err(GalerError::InvalidInput(format!(
                    "unknown mcp-install action '{other}' (expected detect, preview, or install)"
                ))),
            }
        }
        "demo" => {
            let mut engine = GalerEngine::new_seeded()?;
            let nbbo = engine.dispatch("liquidity:nbbo", json!({}))?;
            let plan = engine.dispatch("router:plan", json!({ "side": "buy", "quantity": 0.5 }))?;
            let plan_id = plan
                .get("plan_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let fill = engine.dispatch("router:executePaper", json!({ "planId": plan_id }))?;
            let bt = engine.dispatch("quant:backtest", json!({}))?;
            let series = engine.active_series()?;
            let plots = engine.active_indicator_plots()?;
            let sym = engine
                .active_symbol()
                .unwrap_or(InstrumentId::new("BINANCE:BTCUSDT")?);
            let depth = engine.liquidity.consolidated_depth(&sym, 10).ok();
            let frame = render_chart_cpu(&ChartScene {
                width: 960,
                height: 540,
                scheme: ColorScheme::Dark,
                style: PriceStyle::Candles,
                visible_bars: 120,
                series: &series,
                indicators: &plots,
                drawings: &[],
                depth: depth.as_ref(),
                show_depth_overlay: true,
            })?;
            let out = serde_json::to_string_pretty(&json!({
                "service": "galer-rs",
                "commands": all_commands().len(),
                "nbbo": nbbo,
                "routePlan": plan,
                "paperFill": fill,
                "backtestSummary": bt.get("summary"),
                "oracleFrameChecksum": format!("{:#018x}", frame.fnv1a_checksum()),
                "timeframe": Timeframe::M15.label(),
            }))
            .map_err(|e| GalerError::InvalidPayload(e.to_string()))?;
            println!("{out}");
            Ok(())
        }
        _ => {
            println!("galer-cli — Global Agentic Liquidity & Execution Router CLI & ACP Agent");
            println!("Subcommands:");
            println!("  commands                 List all registered CommandSpec entries");
            println!("  providers                Detect BYO-subscription ACP agent CLIs (no auth required)");
            println!("  auth                     Probe live local CLI auth, versions & discovered models across providers");
            println!("  models [provider]        Dump live discovered models & T3 capability matrices per provider as JSON");
            println!("  dispatch <id> [json]     Dispatch one CommandSpec against persisted state");
            println!("  snapshot [--out file.png --symbol SYM --tf TF --style STYLE --theme dark|light]");
            println!("  tools                    Print all 32 MCP/ACP market analysis, snapshot & chart drawing JSON tool schemas");
            println!("  acp                      Serve ACP v1 JSON-RPC 2.0 agent over stdio");
            println!("  mcp                      Serve spec-compliant MCP (2024-11-05) tool server over stdio");
            println!("  mcp-install [detect|preview <client>|install <client>]");
            println!("                           Detect or install GALER MCP config for Claude Code, Codex, or Cursor");
            println!("  demo                     Run end-to-end NBBO, Smart Router, Backtest, and CPU Oracle demo");
            Ok(())
        }
    }
}
