#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use galer_engine::GalerEngine;
use galer_storage::{
    DeepLinkAction, GalerStorage, InstanceLockOutcome, WindowBounds as StoredWindowBounds,
    acquire_instance_lock, default_instance_lock_path, default_window_state_path,
    load_window_bounds, parse_deep_link, save_window_bounds,
};
use galer_ui_gpui::GalerWorkstationView;
use galer_ui_gpui::state::{AgentSetupTab, InputTarget, PopoverKind, QuantPanelView};
use gpui::{App, Bounds, TitlebarOptions, Window, WindowBounds, WindowOptions, point, prelude::*, px, size};
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

struct StartupOpts {
    persist: bool,
    allow_multiple: bool,
    offline: bool,
    popover: Option<PopoverKind>,
    focus: Option<InputTarget>,
    quant_view: Option<QuantPanelView>,
    setup_tab: Option<AgentSetupTab>,
    demo_approval: bool,
    demo_agent_prompt: Option<String>,
}

fn apply_deep_link_action(
    engine: &mut GalerEngine,
    action: DeepLinkAction,
    demo_agent_prompt: &mut Option<String>,
) {
    match action {
        DeepLinkAction::OpenChart { symbol, timeframe } => {
            if let Some(tf) = timeframe {
                let _ = engine.dispatch(
                    "chart:setSymbol",
                    json!({ "symbol": symbol, "timeframe": tf }),
                );
            } else {
                let _ = engine.dispatch("chart:setSymbol", json!({ "symbol": symbol }));
            }
        }
        DeepLinkAction::OpenPanel { tab } => {
            if tab == "none" {
                let _ = engine.dispatch("inspector:set", json!({ "open": false }));
            } else {
                let _ = engine.dispatch("inspector:set", json!({ "tab": tab, "open": true }));
            }
        }
        DeepLinkAction::OpenAlert { symbol, price } => {
            let _ = engine.dispatch("chart:setSymbol", json!({ "symbol": symbol }));
            let _ = engine.dispatch("inspector:set", json!({ "tab": "alerts", "open": true }));
            if let Some(px) = price {
                let _ = engine.dispatch(
                    "alerts:create",
                    json!({
                        "symbol": symbol,
                        "price": px,
                        "condition": "price-above",
                    }),
                );
            }
        }
        DeepLinkAction::OpenQuant { prompt } => {
            let _ = engine.dispatch("quant:toggle", json!({ "open": true }));
            if let Some(p) = prompt {
                *demo_agent_prompt = Some(p);
            }
        }
    }
}

fn extract_stored_bounds(window: &Window) -> StoredWindowBounds {
    let wb = window.window_bounds();
    let (b, maximized) = match wb {
        WindowBounds::Windowed(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, true),
    };
    StoredWindowBounds {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        width: f32::from(b.size.width),
        height: f32::from(b.size.height),
        maximized,
    }
}

fn resolve_initial_window_bounds(
    cx: &App,
    saved: Option<StoredWindowBounds>,
) -> WindowBounds {
    let (default_w, default_h) = cx.primary_display().map_or((1360.0_f32, 820.0_f32), |disp| {
        let vb = disp.visible_bounds();
        let avail_w = f32::from(vb.size.width);
        let avail_h = f32::from(vb.size.height);
        (
            (avail_w - 32.0).clamp(960.0, 1440.0),
            (avail_h - 32.0).clamp(620.0, 900.0),
        )
    });

    if let Some(s) = saved {
        let displays = cx.displays();
        let matched_disp = displays.iter().find(|d| {
            let vb = d.visible_bounds();
            let left = f32::from(vb.origin.x);
            let top = f32::from(vb.origin.y);
            let right = left + f32::from(vb.size.width);
            let bottom = top + f32::from(vb.size.height);
            s.x >= left - 64.0 && s.x <= right - 120.0 && s.y >= top - 32.0 && s.y <= bottom - 80.0
        });
        if let Some(disp) = matched_disp {
            let vb = disp.visible_bounds();
            let max_w = f32::from(vb.size.width).max(640.0);
            let max_h = f32::from(vb.size.height).max(480.0);
            let w = s.width.clamp(640.0, max_w);
            let h = s.height.clamp(480.0, max_h);
            let bounds = Bounds::new(point(px(s.x), px(s.y)), size(px(w), px(h)));
            return if s.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            };
        }
        // Saved monitor is disconnected: preserve size cleanly centered on primary display.
        let w = s.width.clamp(640.0, default_w.max(1280.0));
        let h = s.height.clamp(480.0, default_h.max(760.0));
        let centered = Bounds::centered(None, size(px(w), px(h)), cx);
        return if s.maximized {
            WindowBounds::Maximized(centered)
        } else {
            WindowBounds::Windowed(centered)
        };
    }

    let bounds = Bounds::centered(None, size(px(default_w), px(default_h)), cx);
    WindowBounds::Windowed(bounds)
}

fn persist_window_bounds_now(path: &Path, window: &Window) {
    let sb = extract_stored_bounds(window);
    if let Err(err) = save_window_bounds(path, sb) {
        eprintln!("[galer-desktop] window-state save warning: {err}");
    }
}

fn apply_startup_args(engine: &mut GalerEngine) -> StartupOpts {
    let mut persist = true;
    let mut allow_multiple = false;
    let mut offline = std::env::var("GALER_OFFLINE").is_ok();
    let mut popover = None;
    let mut focus = None;
    let mut quant_view = None;
    let mut setup_tab = None;
    let mut demo_approval = false;
    let mut demo_agent_prompt = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(action) = parse_deep_link(&arg) {
            apply_deep_link_action(engine, action, &mut demo_agent_prompt);
            continue;
        }
        match arg.as_str() {
            "--no-persist" => {
                persist = false;
                allow_multiple = true;
            }
            "--allow-multiple" => allow_multiple = true,
            "--offline" => offline = true,
            "--deep-link" => {
                if let Some(uri) = args.next()
                    && let Some(action) = parse_deep_link(&uri)
                {
                    apply_deep_link_action(engine, action, &mut demo_agent_prompt);
                }
            }
            "--indicator" => {
                if let Some(slug) = args.next() {
                    let _ = engine.dispatch("chart:addLibraryIndicator", json!({ "slug": slug }));
                }
            }
            "--quant" => {
                let _ = engine.dispatch("quant:toggle", json!({ "open": true }));
            }
            "--backtest" => {
                let _ = engine.dispatch("quant:backtest", json!({}));
                let _ = engine.dispatch("bottom:set", json!({ "open": true, "tab": "backtest" }));
            }
            "--panel" => {
                if let Some(tab) = args.next() {
                    if tab == "none" {
                        let _ = engine.dispatch("inspector:set", json!({ "open": false }));
                    } else {
                        let _ = engine.dispatch("inspector:set", json!({ "tab": tab, "open": true }));
                    }
                }
            }
            "--subtab" => {
                if let Some(sub) = args.next() {
                    let _ = engine.dispatch("orderbook:subtab", json!({ "subtab": sub }));
                }
            }
            "--bottom" => {
                if let Some(tab) = args.next() {
                    let _ = engine.dispatch("bottom:set", json!({ "open": true, "tab": tab }));
                }
            }
            "--theme" => {
                if let Some(mode) = args.next() {
                    let _ = engine.dispatch("theme:set", json!({ "mode": mode }));
                }
            }
            "--symbol" => {
                if let Some(sym) = args.next() {
                    let _ = engine.dispatch("chart:setSymbol", json!({ "symbol": sym }));
                }
            }
            "--layout" => {
                if let Some(lay) = args.next() {
                    let _ = engine.dispatch("chart:setLayout", json!({ "layout": lay }));
                }
            }
            "--style" => {
                if let Some(st) = args.next() {
                    let _ = engine.dispatch("chart:setPriceStyle", json!({ "style": st }));
                }
            }
            "--replay" => {
                let _ = engine.dispatch("replay:control", json!({ "action": "toggle" }));
            }
            "--favbar" => {
                let _ = engine.dispatch("chart:setFavoritesBar", json!({ "on": true }));
            }
            "--compare" => {
                if let Some(sym) = args.next() {
                    let _ = engine.dispatch(
                        "chart:addCompare",
                        json!({ "symbol": sym, "mode": "same-percent" }),
                    );
                }
            }
            "--demo-drawings" => {
                if let Ok(series) = engine.active_series() {
                    let bars: Vec<_> = series.iter().collect();
                    let n = bars.len();
                    if n >= 60 {
                        let (b0, b1, b2, b3) = (
                            bars.get(n.saturating_sub(55)),
                            bars.get(n.saturating_sub(32)),
                            bars.get(n.saturating_sub(28)),
                            bars.get(n.saturating_sub(10)),
                        );
                        if let (Some(a), Some(b), Some(c), Some(d)) = (b0, b1, b2, b3) {
                            let _ = engine.dispatch(
                                "chart:addDrawing",
                                json!({
                                    "type": "trendline",
                                    "points": [
                                        { "time_ms": a.time_ms, "price": a.low },
                                        { "time_ms": b.time_ms, "price": b.high }
                                    ],
                                    "colorHex": 0x0038_C0FD
                                }),
                            );
                            let _ = engine.dispatch(
                                "chart:addDrawing",
                                json!({
                                    "type": "fib-retracement",
                                    "points": [
                                        { "time_ms": b.time_ms, "price": b.high },
                                        { "time_ms": c.time_ms, "price": c.low }
                                    ],
                                    "colorHex": 0x00F5_9E0B
                                }),
                            );
                            let _ = engine.dispatch(
                                "chart:addDrawing",
                                json!({
                                    "type": "long-position",
                                    "points": [
                                        { "time_ms": c.time_ms, "price": c.close },
                                        { "time_ms": d.time_ms, "price": d.high * 1.015 }
                                    ],
                                    "colorHex": 0x0022_C55E
                                }),
                            );
                        }
                    }
                }
            }
            "--demo-approval" => {
                demo_approval = true;
                let _ = engine.dispatch("quant:toggle", json!({ "open": true }));
            }
            "--demo-agent-prompt" => {
                if let Some(p) = args.next() {
                    demo_agent_prompt = Some(p.replace('_', " "));
                    let _ = engine.dispatch("quant:toggle", json!({ "open": true }));
                }
            }
            "--quant-view" => {
                if let Some(v) = args.next() {
                    let _ = engine.dispatch("quant:toggle", json!({ "open": true }));
                    quant_view = match v.as_str() {
                        "swarm" => Some(QuantPanelView::Swarm),
                        "runs" | "workflows" => Some(QuantPanelView::Workflows),
                        _ => Some(QuantPanelView::Chat),
                    };
                }
            }
            "--setup-tab" => {
                if let Some(t) = args.next() {
                    popover = Some(PopoverKind::ConnectAgentModal);
                    setup_tab = match t.as_str() {
                        "registry" => Some(AgentSetupTab::AcpRegistry),
                        "probe" => Some(AgentSetupTab::LiveProbe),
                        _ => Some(AgentSetupTab::YourAgents),
                    };
                }
            }
            "--popover" => {
                if let Some(p) = args.next() {
                    match p.as_str() {
                        "symbol" => {
                            popover = Some(PopoverKind::SymbolSearch);
                            focus = Some(InputTarget::SymbolSearch);
                        }
                        "compare" => {
                            popover = Some(PopoverKind::CompareSymbol);
                            focus = Some(InputTarget::CompareSearch);
                        }
                        "timeframe" => {
                            popover = Some(PopoverKind::TimeframeMenu);
                            focus = Some(InputTarget::CustomTimeframe);
                        }
                        "style" => popover = Some(PopoverKind::ChartStyleMenu),
                        "layout" => popover = Some(PopoverKind::LayoutMenu),
                        "indicators" => {
                            popover = Some(PopoverKind::IndicatorsModal);
                            focus = Some(InputTarget::IndicatorSearch);
                        }
                        "settings" => popover = Some(PopoverKind::ChartSettingsModal),
                        "agents" => popover = Some(PopoverKind::ConnectAgentModal),
                        "workflows" => popover = Some(PopoverKind::WorkflowsModal),
                        "model" => popover = Some(PopoverKind::QuantModelMenu),
                        "lines" => {
                            popover = Some(PopoverKind::DrawingGroupFlyout("Lines".to_owned()));
                            focus = Some(InputTarget::DrawingFlyoutSearch);
                        }
                        "palette" => {
                            popover = Some(PopoverKind::CommandPalette);
                            focus = Some(InputTarget::CommandPaletteSearch);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    StartupOpts {
        persist,
        allow_multiple,
        offline,
        popover,
        focus,
        quant_view,
        setup_tab,
        demo_approval,
        demo_agent_prompt,
    }
}

fn main() {
    let (db_path, migration_notice) = galer_storage::prepare_default_db_path();
    let window_state_path = default_window_state_path();

    let mut engine = match GalerEngine::new_seeded() {
        Ok(e) => e,
        Err(err) => {
            eprintln!("failed to initialize GALER engine: {err}");
            return;
        }
    };

    if let Some(ref notice) = migration_notice {
        eprintln!("[galer-storage] {notice}");
        engine.set_storage_warning(notice.clone());
    }

    let opts = apply_startup_args(&mut engine);

    // Safe single-instance advisory lock (skipped for --no-persist / --allow-multiple).
    let _instance_lock = if opts.persist && !opts.allow_multiple {
        let lock_path = default_instance_lock_path();
        match acquire_instance_lock(&lock_path) {
            Ok(InstanceLockOutcome::Acquired(guard)) => Some(guard),
            Ok(InstanceLockOutcome::AlreadyRunning {
                existing_pid,
                lock_path,
            }) => {
                eprintln!(
                    "[galer-desktop] Another GALER instance is already running (pid={}, lock={}). Pass --allow-multiple to launch a second instance.",
                    existing_pid.map_or_else(|| "unknown".to_owned(), |p| p.to_string()),
                    lock_path.display()
                );
                return;
            }
            Err(err) => {
                let msg = format!("Instance lock warning: {err}");
                eprintln!("[galer-desktop] {msg}");
                engine.set_storage_warning(msg);
                None
            }
        }
    } else {
        None
    };

    if opts.persist {
        match GalerStorage::open(&db_path) {
            Ok(storage) => {
                if let Err(err) = engine.hydrate_from_storage(&storage) {
                    let msg = format!("Storage hydrate warning: {err}");
                    eprintln!("[galer-storage] {msg}");
                    engine.set_storage_warning(msg);
                } else {
                    // Re-apply explicit CLI overrides (including galer:// deep links) on top of hydrated state.
                    let _ = apply_startup_args(&mut engine);
                }
            }
            Err(err) => {
                let msg = format!("Storage lock/open warning (running in-memory): {err}");
                eprintln!("[galer-storage] {msg}");
                engine.set_storage_warning(msg);
            }
        }
    }

    let saved_window_bounds = if opts.persist {
        load_window_bounds(&window_state_path)
    } else {
        None
    };
    let persist_window_state = opts.persist;
    let ws_path_for_app = window_state_path.clone();

    gpui_platform::application().run(move |cx: &mut App| {
        let initial_bounds = resolve_initial_window_bounds(cx, saved_window_bounds);
        let options = WindowOptions {
            window_bounds: Some(initial_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("GALER — Global Agentic Liquidity & Execution Router".into()),
                appears_transparent: true,
                traffic_light_position: if cfg!(target_os = "macos") {
                    Some(point(px(12.0), px(11.0)))
                } else {
                    None
                },
            }),
            ..WindowOptions::default()
        };

        let mut engine_slot = Some(engine);
        let db_slot = if opts.persist { Some(db_path.clone()) } else { None };
        let offline_mode = opts.offline;
        let popover_slot = opts.popover.clone();
        let focus_slot = opts.focus;
        let qv_slot = opts.quant_view;
        let st_slot = opts.setup_tab;
        let demo_appr = opts.demo_approval;
        let demo_prompt = opts.demo_agent_prompt.clone();
        let ws_path_open = ws_path_for_app.clone();
        cx.open_window(options, move |window, cx| {
            if persist_window_state {
                let close_path = ws_path_open.clone();
                window.on_window_should_close(cx, move |window, _cx| {
                    persist_window_bounds_now(&close_path, window);
                    true
                });
            }
            let eng = engine_slot.take().unwrap_or_else(|| {
                GalerEngine::new_seeded().unwrap_or_else(|_| std::process::abort())
            });
            cx.new(|cx| {
                if persist_window_state {
                    let observe_path = ws_path_open.clone();
                    let mut last_write = Instant::now()
                        .checked_sub(Duration::from_secs(1))
                        .unwrap_or_else(Instant::now);
                    let mut last_saved: Option<StoredWindowBounds> = saved_window_bounds;
                    cx.observe_window_bounds(window, move |_view, window, _cx| {
                        let current = extract_stored_bounds(window);
                        let now = Instant::now();
                        if last_saved != Some(current)
                            && now.duration_since(last_write) >= Duration::from_millis(250)
                        {
                            last_write = now;
                            last_saved = Some(current);
                            let _ = save_window_bounds(&observe_path, current);
                        }
                    })
                    .detach();
                }
                let startup_warning = eng.storage_warning().map(str::to_owned);
                let mut view = GalerWorkstationView::with_storage_path(eng, db_slot);
                if let Some(warn) = startup_warning {
                    view.status_banner = warn;
                }
                view.offline_mode = offline_mode;
                view.active_popover = popover_slot;
                view.focused_input = focus_slot;
                if let Some(qv) = qv_slot {
                    view.quant_panel_view = qv;
                }
                if let Some(st) = st_slot {
                    view.agent_setup_tab = st;
                }
                if demo_appr {
                    let sid = view.acp_session_id.clone();
                    let _ = view.orchestrator.send_prompt(
                        &mut view.acp,
                        &mut view.engine,
                        &sid,
                        "route buy 0.5 paper",
                    );
                }
                view.start_live_ticker(cx);
                if let Some(prompt_text) = demo_prompt {
                    if offline_mode {
                        let sid = view.acp_session_id.clone();
                        let _ = view.orchestrator.send_prompt(
                            &mut view.acp,
                            &mut view.engine,
                            &sid,
                            &prompt_text,
                        );
                        view.materialize_pending_snapshots();
                    } else {
                        cx.spawn(async move |weak, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2200))
                                .await;
                            let _ = weak.update(cx, |this, cx| {
                                this.send_acp_prompt(&prompt_text, cx);
                            });
                        })
                        .detach();
                    }
                }
                view
            })
        })
        .detach();
        cx.activate(true);
    });
}
