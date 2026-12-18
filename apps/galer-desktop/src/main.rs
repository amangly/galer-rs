#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use galer_engine::GalerEngine;
use galer_storage::GalerStorage;
use galer_ui_gpui::GalerWorkstationView;
use galer_ui_gpui::state::{AgentSetupTab, InputTarget, PopoverKind, QuantPanelView};
use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use serde_json::json;
use std::path::PathBuf;

struct StartupOpts {
    persist: bool,
    offline: bool,
    popover: Option<PopoverKind>,
    focus: Option<InputTarget>,
    quant_view: Option<QuantPanelView>,
    setup_tab: Option<AgentSetupTab>,
    demo_approval: bool,
    demo_agent_prompt: Option<String>,
}

fn apply_startup_args(engine: &mut GalerEngine) -> StartupOpts {
    let mut persist = true;
    let mut offline = std::env::var("GALER_OFFLINE").is_ok();
    let mut popover = None;
    let mut focus = None;
    let mut quant_view = None;
    let mut setup_tab = None;
    let mut demo_approval = false;
    let mut demo_agent_prompt = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-persist" => persist = false,
            "--offline" => offline = true,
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
    let db_path = std::env::var("GALER_DB_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("galer-rs").join("galer.redb"));

    let mut engine = match GalerEngine::new_seeded() {
        Ok(e) => e,
        Err(err) => {
            eprintln!("failed to initialize GALER engine: {err}");
            return;
        }
    };

    let opts = apply_startup_args(&mut engine);
    if opts.persist && let Ok(storage) = GalerStorage::open(&db_path) {
        let _ = engine.hydrate_from_storage(&storage);
        // Re-apply explicit CLI overrides on top of hydrated state.
        let _ = apply_startup_args(&mut engine);
    }

    gpui_platform::application().run(move |cx: &mut App| {
        let (win_w, win_h) = cx.primary_display().map_or((1360.0_f32, 820.0_f32), |disp| {
            let vb = disp.visible_bounds();
            let avail_w = f32::from(vb.size.width);
            let avail_h = f32::from(vb.size.height);
            (
                (avail_w - 32.0).clamp(960.0, 1440.0),
                (avail_h - 32.0).clamp(620.0, 900.0),
            )
        });
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("GALER — Global Agentic Liquidity & Execution Router".into()),
                appears_transparent: true,
                traffic_light_position: None,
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
        cx.open_window(options, move |_window, cx| {
            let eng = engine_slot.take().unwrap_or_else(|| {
                GalerEngine::new_seeded().unwrap_or_else(|_| std::process::abort())
            });
            cx.new(|cx| {
                let mut view = GalerWorkstationView::with_storage_path(eng, db_slot);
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
