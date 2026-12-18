//! Pure-Rust GPUI editable text input helpers (keyboard-focused via `InputTarget`).

use crate::GalerWorkstationView;
use crate::chart::to_gpui_rgba;
use crate::state::{AlertConditionKind, InputTarget, PopoverKind, SymbolClassTab};
use galer_data::default_symbol_directory;
use galer_drawings::catalog as drawing_catalog;
use galer_indicators::library_catalog;
use galer_theme::ThemePalette;
use galer_types::{AssetClass, Timeframe};
use gpui::{Context, FontWeight, IntoElement, KeyDownEvent, MouseButton, SharedString, div, prelude::*, px};
use serde_json::json;

/// Maps `AlertConditionKind` to the exact payload string expected by `galer-engine`'s `alerts:create`.
pub const fn alert_condition_engine_str(kind: AlertConditionKind) -> &'static str {
    match kind {
        AlertConditionKind::CrossingUp => "crosses-up",
        AlertConditionKind::CrossingDown => "crosses-down",
        AlertConditionKind::PriceAbove => "price-above",
        AlertConditionKind::PriceBelow => "price-below",
    }
}

/// Normalizes a user-typed timeframe string (e.g. `"5"` -> `"5m"`, `"22m"`, `"3h"`, `"2D"`).
pub fn normalize_custom_timeframe(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.chars().all(|c| c.is_ascii_digit()) {
        format!("{trimmed}m")
    } else {
        trimmed.to_owned()
    };
    Timeframe::parse(&candidate).ok().map(|tf| tf.label())
}

/// Normalizes a user-typed symbol string into `EXCHANGE:TICKER` form.
pub fn normalize_symbol_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_uppercase();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(':') {
        return Some(trimmed);
    }
    if let Ok(dir) = default_symbol_directory()
        && let Some(found) = dir.iter().find(|s| s.ticker.eq_ignore_ascii_case(&trimmed))
    {
        return Some(found.id.as_str().to_owned());
    }
    if trimmed.ends_with("USDT")
        || trimmed.ends_with("USDC")
        || trimmed.ends_with("BTC")
        || trimmed.ends_with("ETH")
    {
        Some(format!("BINANCE:{trimmed}"))
    } else if trimmed.len() == 6
        && (trimmed.ends_with("USD") || trimmed.ends_with("JPY") || trimmed.ends_with("EUR"))
    {
        Some(format!("FX:{trimmed}"))
    } else {
        Some(format!("NASDAQ:{trimmed}"))
    }
}

/// Executes any registered command ID from the Command Palette with safe default arguments.
pub fn execute_palette_command(
    view: &mut GalerWorkstationView,
    cid: &str,
    cx: &mut Context<GalerWorkstationView>,
) {
    match cid {
        "chart:setSymbol" => {
            view.dispatch_command("chart:setSymbol", json!({ "symbol": "NASDAQ:NVDA" }), cx);
        }
        "chart:setTimeframe" => {
            view.dispatch_command("chart:setTimeframe", json!({ "timeframe": "1h" }), cx);
        }
        "chart:setLayout" => {
            view.dispatch_command("chart:setLayout", json!({ "layout": "2x2" }), cx);
        }
        "chart:setPriceStyle" => {
            view.dispatch_command("chart:setPriceStyle", json!({ "style": "heikin-ashi" }), cx);
        }
        "chart:addLibraryIndicator" => {
            view.dispatch_command("chart:addLibraryIndicator", json!({ "slug": "vwap" }), cx);
        }
        "chart:removeIndicator" => {
            view.dispatch_command("chart:removeIndicator", json!({ "slug": "ema-50" }), cx);
        }
        "chart:setTool" => {
            view.dispatch_command("chart:setTool", json!({ "type": "trendline" }), cx);
        }
        "chart:setSnap" => {
            view.dispatch_command("chart:setSnap", json!({ "mode": "weak" }), cx);
        }
        "chart:setStay" => {
            let next = !view.engine.workspace.stay_in_drawing;
            view.dispatch_command("chart:setStay", json!({ "on": next }), cx);
        }
        "chart:setMode" => {
            view.dispatch_command("chart:setMode", json!({ "mode": "measure" }), cx);
        }
        "chart:setFavoritesBar" => {
            let next = !view.engine.workspace.settings.favorites_bar;
            view.dispatch_command("chart:setFavoritesBar", json!({ "on": next }), cx);
        }
        "chart:openSettings" => {
            view.active_popover = Some(PopoverKind::ChartSettingsModal);
            view.dispatch_command("chart:openSettings", json!({ "section": "symbol" }), cx);
        }
        "chart:snapshot" => {
            view.export_snapshot_png(cx);
        }
        "theme:set" => {
            let next = if view.engine.workspace.settings.color_scheme
                == galer_types::ColorScheme::Dark
            {
                "light"
            } else {
                "dark"
            };
            view.dispatch_command("theme:set", json!({ "mode": next }), cx);
        }
        "quant:toggle" => {
            let next = !view.engine.workspace.quant_chat_open;
            view.dispatch_command("quant:toggle", json!({ "open": next }), cx);
        }
        "replay:control" => {
            view.dispatch_command("replay:control", json!({ "action": "toggle" }), cx);
        }
        "chart:addCompare" => {
            view.dispatch_command(
                "chart:addCompare",
                json!({ "symbol": "BINANCE:ETHUSDT", "mode": "same-percent" }),
                cx,
            );
        }
        "chart:saveTemplate" => {
            view.dispatch_command("chart:saveTemplate", json!({ "name": "Quick Setup" }), cx);
        }
        "chart:toggleFavoriteTf" => {
            view.dispatch_command("chart:toggleFavoriteTf", json!({ "timeframe": "30m" }), cx);
        }
        "chart:toggleFavoriteIndicator" => {
            view.dispatch_command("chart:toggleFavoriteIndicator", json!({ "slug": "vwap" }), cx);
        }
        "chart:toggleIndicatorVisibility" => {
            view.dispatch_command(
                "chart:toggleIndicatorVisibility",
                json!({ "slug": "ema-20" }),
                cx,
            );
        }
        "chart:updateSettings" => {
            let next = !view.engine.workspace.chart_settings.show_watermark;
            view.dispatch_command(
                "chart:updateSettings",
                json!({ "key": "showWatermark", "value": next }),
                cx,
            );
        }
        "settings:set" => {
            let next = !view.engine.workspace.settings.show_depth_overlay;
            view.dispatch_command(
                "settings:set",
                json!({ "key": "depthOverlay", "value": next }),
                cx,
            );
        }
        "journal:add" => {
            view.dispatch_command(
                "journal:add",
                json!({ "note": "Command palette session checkpoint", "tag": "Execution" }),
                cx,
            );
        }
        _ => {
            view.dispatch_command(cid, json!({}), cx);
        }
    }
}

/// Renders a Vela-styled editable text input box (single-line or multiline) wired to `focused_input`.
pub fn render_text_input(
    view: &GalerWorkstationView,
    id: &'static str,
    target: InputTarget,
    placeholder: &'static str,
    pal: ThemePalette,
    multiline: bool,
    cx: &mut Context<GalerWorkstationView>,
) -> impl IntoElement + use<> {
    let text = view.inputs.get(target).to_owned();
    let focused = view.focused_input == Some(target);
    let is_empty = text.is_empty();
    let border_col = if focused { pal.accent } else { pal.border };
    let bg_col = if focused { pal.surface_elev } else { pal.bg };

    if multiline {
        let mut lines_col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .w_full()
            .font_family("Consolas")
            .text_size(px(11.0));

        if is_empty {
            let mut empty_row = div().flex().items_center().gap(px(2.0));
            if focused {
                empty_row = empty_row.child(
                    div()
                        .w(px(1.5))
                        .h(px(13.0))
                        .bg(to_gpui_rgba(pal.accent_bright)),
                );
            }
            empty_row = empty_row.child(
                div()
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(placeholder),
            );
            lines_col = lines_col.child(empty_row);
        } else {
            let parts: Vec<&str> = text.split('\n').collect();
            let last_idx = parts.len().saturating_sub(1);
            for (idx, line) in parts.into_iter().enumerate() {
                let mut row = div().flex().items_center().min_h(px(15.0));
                if line.is_empty() && !(focused && idx == last_idx) {
                    row = row.child(div().text_color(to_gpui_rgba(pal.fg_bright)).child(" "));
                } else {
                    row = row.child(
                        div()
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(line.to_owned()),
                    );
                }
                if focused && idx == last_idx {
                    row = row.child(
                        div()
                            .w(px(1.5))
                            .h(px(13.0))
                            .ml(px(1.0))
                            .bg(to_gpui_rgba(pal.accent_bright)),
                    );
                }
                lines_col = lines_col.child(row);
            }
        }

        return div()
            .id(id)
            .w_full()
            .min_h(px(96.0))
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(7.0))
            .bg(to_gpui_rgba(bg_col))
            .border_1()
            .border_color(to_gpui_rgba(border_col))
            .cursor_text()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.focused_input = Some(target);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(lines_col);
    }

    let mut content = div()
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(12.0));

    if is_empty {
        if focused {
            content = content.child(
                div()
                    .w(px(1.5))
                    .h(px(14.0))
                    .mr(px(2.0))
                    .bg(to_gpui_rgba(pal.accent_bright)),
            );
        }
        content = content.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(placeholder),
        );
    } else {
        content = content.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_bright))
                .child(text),
        );
        if focused {
            content = content.child(
                div()
                    .w(px(1.5))
                    .h(px(14.0))
                    .ml(px(1.0))
                    .bg(to_gpui_rgba(pal.accent_bright)),
            );
        }
    }

    let mut box_el = div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .w_full()
        .h(px(32.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .bg(to_gpui_rgba(bg_col))
        .border_1()
        .border_color(to_gpui_rgba(border_col))
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.focused_input = Some(target);
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(content);

    if !is_empty {
        box_el = box_el.child(
            div()
                .id(SharedString::from(format!("{id}-clear")))
                .px(px(3.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_gpui_rgba(pal.fg_muted))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.inputs.clear(target);
                        this.focused_input = Some(target);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child("×"),
        );
    }

    box_el
}

/// Borderless, transparent editable text input used inside unified T3 Code composer surfaces
/// (no nested box-in-box borders).
pub fn render_borderless_input(
    view: &GalerWorkstationView,
    id: &'static str,
    target: InputTarget,
    placeholder: &'static str,
    pal: ThemePalette,
    cx: &mut Context<GalerWorkstationView>,
) -> impl IntoElement + use<> {
    let focused = view.focused_input == Some(target);
    let text = view.inputs.get(target).to_owned();
    let is_empty = text.is_empty();

    let mut content = div()
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(12.5));

    if is_empty {
        if focused {
            content = content.child(
                div()
                    .w(px(1.5))
                    .h(px(14.0))
                    .mr(px(2.0))
                    .bg(to_gpui_rgba(pal.fg_bright)),
            );
        }
        content = content.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(placeholder),
        );
    } else {
        content = content.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_bright))
                .child(text),
        );
        if focused {
            content = content.child(
                div()
                    .w(px(1.5))
                    .h(px(14.0))
                    .ml(px(1.0))
                    .bg(to_gpui_rgba(pal.fg_bright)),
            );
        }
    }

    div()
        .id(id)
        .flex()
        .items_center()
        .w_full()
        .min_h(px(26.0))
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.focused_input = Some(target);
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(content)
}

/// Renders a compact single-line monospace numeric/inline input (Qty, Limit Price, SL/TP, Alert, TF).
pub fn render_compact_input(
    view: &GalerWorkstationView,
    id: &'static str,
    target: InputTarget,
    placeholder: &'static str,
    pal: ThemePalette,
    cx: &mut Context<GalerWorkstationView>,
) -> impl IntoElement + use<> {
    let text = view.inputs.get(target).to_owned();
    let focused = view.focused_input == Some(target);
    let is_empty = text.is_empty();
    let border_col = if focused { pal.accent } else { pal.border };
    let bg_col = if focused { pal.surface_elev } else { pal.bg };

    let mut inner = div()
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family("Consolas")
        .text_size(px(11.0));

    if is_empty {
        if focused {
            inner = inner.child(
                div()
                    .w(px(1.5))
                    .h(px(12.0))
                    .mr(px(2.0))
                    .bg(to_gpui_rgba(pal.accent_bright)),
            );
        }
        inner = inner.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(placeholder),
        );
    } else {
        inner = inner.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_bright))
                .child(text),
        );
        if focused {
            inner = inner.child(
                div()
                    .w(px(1.5))
                    .h(px(12.0))
                    .ml(px(1.0))
                    .bg(to_gpui_rgba(pal.accent_bright)),
            );
        }
    }

    div()
        .id(id)
        .flex()
        .items_center()
        .flex_1()
        .h(px(26.0))
        .px(px(7.0))
        .rounded(px(5.0))
        .bg(to_gpui_rgba(bg_col))
        .border_1()
        .border_color(to_gpui_rgba(border_col))
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.focused_input = Some(target);
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(inner)
}

/// Processes keyboard input when an `InputTarget` is focused. Returns `true` if the event was consumed.
pub fn handle_input_keydown(
    view: &mut GalerWorkstationView,
    event: &KeyDownEvent,
    cx: &mut Context<GalerWorkstationView>,
) -> bool {
    let Some(target) = view.focused_input else {
        return false;
    };

    let key = event.keystroke.key.as_str();
    let mods = event.keystroke.modifiers;

    if key == "escape" {
        view.focused_input = None;
        cx.notify();
        return true;
    }

    if key == "backspace" {
        if mods.control || mods.platform {
            view.inputs.clear(target);
        } else {
            view.inputs.pop_char(target);
        }
        sync_numeric_input(view, target);
        maybe_trigger_live_search(view, target, cx);
        cx.notify();
        return true;
    }

    if key == "enter" || key == "return" {
        if target == InputTarget::PineEditor {
            view.inputs.push_str(target, "\n");
            cx.notify();
            return true;
        }
        submit_input(view, target, cx);
        return true;
    }

    if key == "tab" && target == InputTarget::PineEditor {
        view.inputs.push_str(target, "    ");
        cx.notify();
        return true;
    }

    if mods.control || mods.alt || mods.platform {
        return false;
    }

    if let Some(ch) = event.keystroke.key_char.as_deref()
        && !ch.is_empty()
        && !ch.chars().any(char::is_control)
    {
        view.inputs.push_str(target, ch);
        sync_numeric_input(view, target);
        maybe_trigger_live_search(view, target, cx);
        cx.notify();
        return true;
    }

    if key == "space" {
        view.inputs.push_str(target, " ");
        cx.notify();
        return true;
    }

    if key.chars().count() == 1 {
        let ch = if mods.shift {
            key.to_uppercase()
        } else {
            key.to_owned()
        };
        view.inputs.push_str(target, &ch);
        sync_numeric_input(view, target);
        maybe_trigger_live_search(view, target, cx);
        cx.notify();
        return true;
    }

    false
}

fn maybe_trigger_live_search(
    view: &mut GalerWorkstationView,
    target: InputTarget,
    cx: &mut Context<GalerWorkstationView>,
) {
    if matches!(target, InputTarget::SymbolSearch | InputTarget::CompareSearch) {
        let q = view.inputs.get(target).to_owned();
        view.trigger_live_symbol_search(q, cx);
    }
}

fn sync_numeric_input(view: &mut GalerWorkstationView, target: InputTarget) {
    if target == InputTarget::OrderQty
        && let Ok(parsed) = view.inputs.get(InputTarget::OrderQty).trim().parse::<f64>()
        && parsed.is_finite()
        && parsed > 0.0
    {
        view.order_qty = parsed;
    }
}

/// Executes the real submit action when pressing Enter inside `target` (or clicking its submit button).
pub fn submit_input(
    view: &mut GalerWorkstationView,
    target: InputTarget,
    cx: &mut Context<GalerWorkstationView>,
) {
    match target {
        InputTarget::QuantPrompt => {
            let prompt = view.inputs.get(InputTarget::QuantPrompt).trim().to_owned();
            let attachment = view.quant_attachment.take();
            if prompt.is_empty() && attachment.is_none() {
                return;
            }
            let full = match attachment {
                Some(att) if !prompt.is_empty() => format!("[{att}] {prompt}"),
                Some(att) => format!("Analyze attached context: {att}"),
                None => prompt,
            };
            view.inputs.clear(InputTarget::QuantPrompt);
            view.send_acp_prompt(&full, cx);
        }
        InputTarget::CustomTimeframe => {
            let raw = view.inputs.get(InputTarget::CustomTimeframe).to_owned();
            if let Some(tf) = normalize_custom_timeframe(&raw) {
                view.inputs.clear(InputTarget::CustomTimeframe);
                view.active_popover = None;
                view.focused_input = None;
                view.dispatch_command("chart:setTimeframe", json!({ "timeframe": tf }), cx);
            } else {
                view.status_banner =
                    format!("Invalid timeframe '{}' (examples: 22m, 3h, 2D, 1W, 1M)", raw.trim());
                cx.notify();
            }
        }
        InputTarget::WatchlistAddSymbol => {
            let raw = view.inputs.get(InputTarget::WatchlistAddSymbol).to_owned();
            if let Some(sym) = normalize_symbol_input(&raw) {
                view.inputs.clear(InputTarget::WatchlistAddSymbol);
                view.focused_input = None;
                view.dispatch_command("watchlist:config", json!({ "addSymbol": sym }), cx);
            }
        }
        InputTarget::AlertPrice | InputTarget::AlertMessage => {
            let sym_opt = view.engine.active_symbol();
            let fallback_px = sym_opt
                .as_ref()
                .and_then(|s| view.engine.quotes.get(s.as_str()))
                .map_or(100.0, |q| q.last);
            let parsed_px = view
                .inputs
                .get(InputTarget::AlertPrice)
                .trim()
                .replace(',', "")
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(fallback_px);
            let msg = view.inputs.get(InputTarget::AlertMessage).trim().to_owned();
            let title = if msg.is_empty() {
                format!(
                    "{} @ {:.2}",
                    sym_opt.as_ref().map_or("SYMBOL", |s| s.symbol_part()),
                    parsed_px
                )
            } else {
                msg
            };
            let cond = alert_condition_engine_str(view.alert_condition);
            view.inputs.clear(InputTarget::AlertPrice);
            view.dispatch_command(
                "alerts:create",
                json!({
                    "price": parsed_px,
                    "condition": cond,
                    "title": title,
                }),
                cx,
            );
        }
        InputTarget::JournalNote => {
            let note = view.inputs.get(InputTarget::JournalNote).trim().to_owned();
            if note.is_empty() {
                return;
            }
            let tag = view.journal_tag.clone();
            view.inputs.clear(InputTarget::JournalNote);
            view.dispatch_command("journal:add", json!({ "note": note, "tag": tag }), cx);
        }
        InputTarget::TemplateName => {
            let raw = view.inputs.get(InputTarget::TemplateName).trim().to_owned();
            let name = if raw.is_empty() {
                "Custom Setup".to_owned()
            } else {
                raw
            };
            view.inputs.clear(InputTarget::TemplateName);
            view.dispatch_command("chart:saveTemplate", json!({ "name": name }), cx);
        }
        InputTarget::WorkspaceName => {
            let custom_title = view.inputs.get(InputTarget::WorkspaceName).trim().to_owned();
            view.inputs.clear(InputTarget::WorkspaceName);
            view.active_popover = None;
            view.focused_input = None;
            view.dispatch_command("workspace:newTab", json!({}), cx);
            if !custom_title.is_empty()
                && let Some(tab) = view.engine.workspace.active_tab_mut()
            {
                tab.title = custom_title;
                cx.notify();
            }
        }
        InputTarget::SymbolSearch => {
            let q = view.inputs.get(InputTarget::SymbolSearch).trim().to_lowercase();
            let tab = view.symbol_tab;
            let live_pick = view
                .live_search_results
                .iter()
                .find(|s| {
                    q.is_empty()
                        || s.id.as_str().to_lowercase().contains(&q)
                        || s.ticker.to_lowercase().contains(&q)
                        || s.name.to_lowercase().contains(&q)
                })
                .map(|s| s.id.as_str().to_owned());
            let picked = live_pick
                .or_else(|| {
                    default_symbol_directory()
                        .unwrap_or_default()
                        .into_iter()
                        .find(|s| {
                            let class_ok = match tab {
                                SymbolClassTab::All => true,
                                SymbolClassTab::Stocks => s.asset_class == AssetClass::Stocks,
                                SymbolClassTab::Etfs | SymbolClassTab::Indices => {
                                    s.asset_class == AssetClass::Etfs
                                }
                                SymbolClassTab::Crypto | SymbolClassTab::Memecoins => {
                                    s.asset_class == AssetClass::Crypto
                                }
                                SymbolClassTab::Forex | SymbolClassTab::Economy => {
                                    s.asset_class == AssetClass::Forex
                                }
                                SymbolClassTab::Commodities | SymbolClassTab::Futures => {
                                    s.asset_class == AssetClass::Commodities
                                }
                            };
                            class_ok
                                && (q.is_empty()
                                    || s.id.as_str().to_lowercase().contains(&q)
                                    || s.ticker.to_lowercase().contains(&q)
                                    || s.name.to_lowercase().contains(&q))
                        })
                        .map(|s| s.id.as_str().to_owned())
                })
                .or_else(|| normalize_symbol_input(&q));

            if let Some(sym) = picked {
                view.active_popover = None;
                view.show_symbol_modal = false;
                view.focused_input = None;
                view.inputs.clear(InputTarget::SymbolSearch);
                view.dispatch_command("chart:setSymbol", json!({ "symbol": sym }), cx);
            }
        }
        InputTarget::CompareSearch => {
            let q = view.inputs.get(InputTarget::CompareSearch).trim().to_lowercase();
            let live_pick = view
                .live_search_results
                .iter()
                .find(|s| {
                    q.is_empty()
                        || s.id.as_str().to_lowercase().contains(&q)
                        || s.ticker.to_lowercase().contains(&q)
                        || s.name.to_lowercase().contains(&q)
                })
                .map(|s| s.id.as_str().to_owned());
            let picked = live_pick
                .or_else(|| {
                    default_symbol_directory()
                        .unwrap_or_default()
                        .into_iter()
                        .find(|s| {
                            q.is_empty()
                                || s.id.as_str().to_lowercase().contains(&q)
                                || s.ticker.to_lowercase().contains(&q)
                                || s.name.to_lowercase().contains(&q)
                        })
                        .map(|s| s.id.as_str().to_owned())
                })
                .or_else(|| normalize_symbol_input(&q));

            if let Some(sym) = picked {
                view.active_popover = None;
                view.focused_input = None;
                view.inputs.clear(InputTarget::CompareSearch);
                view.dispatch_command(
                    "chart:addCompare",
                    json!({ "symbol": sym, "mode": "same-percent" }),
                    cx,
                );
            }
        }
        InputTarget::CommandPaletteSearch => {
            let q = view
                .inputs
                .get(InputTarget::CommandPaletteSearch)
                .trim()
                .to_lowercase();
            let matched = galer_engine::commands::all_commands().iter().find(|c| {
                q.is_empty()
                    || c.id.to_lowercase().contains(&q)
                    || c.label.to_lowercase().contains(&q)
                    || c.category.to_lowercase().contains(&q)
            });
            if let Some(cmd) = matched {
                let cid = cmd.id;
                view.active_popover = None;
                view.show_palette_modal = false;
                view.focused_input = None;
                view.inputs.clear(InputTarget::CommandPaletteSearch);
                execute_palette_command(view, cid, cx);
            }
        }
        InputTarget::IndicatorSearch => {
            let q = view.inputs.get(InputTarget::IndicatorSearch).trim().to_lowercase();
            if let Some(meta) = library_catalog().into_iter().find(|m| {
                q.is_empty()
                    || m.slug.to_lowercase().contains(&q)
                    || m.name.to_lowercase().contains(&q)
                    || m.category.to_lowercase().contains(&q)
            }) {
                let attached = view
                    .engine
                    .workspace
                    .active_cell()
                    .is_some_and(|c| c.indicators.iter().any(|s| s == &meta.slug));
                if attached {
                    view.dispatch_command("chart:removeIndicator", json!({ "slug": meta.slug }), cx);
                } else {
                    view.dispatch_command(
                        "chart:addLibraryIndicator",
                        json!({ "slug": meta.slug }),
                        cx,
                    );
                }
            }
        }
        InputTarget::DrawingFlyoutSearch => {
            let q = view
                .inputs
                .get(InputTarget::DrawingFlyoutSearch)
                .trim()
                .to_lowercase();
            let group_filter = match &view.active_popover {
                Some(PopoverKind::DrawingGroupFlyout(g)) => Some(g.clone()),
                _ => None,
            };
            if let Some(tool) = drawing_catalog().into_iter().find(|t| {
                let in_group = group_filter
                    .as_deref()
                    .is_none_or(|g| !q.is_empty() || t.group.eq_ignore_ascii_case(g));
                in_group
                    && (q.is_empty()
                        || t.label.to_lowercase().contains(&q)
                        || t.id.to_lowercase().contains(&q))
            }) {
                view.active_popover = None;
                view.focused_input = None;
                view.inputs.clear(InputTarget::DrawingFlyoutSearch);
                view.dispatch_command("chart:setTool", json!({ "type": tool.id }), cx);
            }
        }
        InputTarget::OrderQty => {
            sync_numeric_input(view, InputTarget::OrderQty);
            view.status_banner = format!("Order quantity updated to {:.4}", view.order_qty);
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::WorkflowReason => {
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::AcpRegistrySearch => {
            let q = view
                .inputs
                .get(InputTarget::AcpRegistrySearch)
                .trim()
                .to_lowercase();
            let first_unadded = view
                .orchestrator
                .registry
                .iter()
                .find(|e| {
                    !e.added
                        && (q.is_empty()
                            || e.name.to_lowercase().contains(&q)
                            || e.id.to_lowercase().contains(&q)
                            || e.description.to_lowercase().contains(&q)
                            || e.command.to_lowercase().contains(&q)
                            || e.distribution.to_lowercase().contains(&q))
                })
                .map(|e| e.id.clone());
            if let Some(entry_id) = first_unadded
                && let Some(msg) = view.orchestrator.add_registry_agent(&entry_id)
            {
                view.status_banner = msg;
            } else {
                view.status_banner = if q.is_empty() {
                    "All ACP Registry agents are already added".to_owned()
                } else {
                    format!("No unadded ACP Registry match for '{q}'")
                };
            }
            cx.notify();
        }
        InputTarget::CustomAcpCmd => {
            let val = view.inputs.get(InputTarget::CustomAcpCmd).trim().to_owned();
            if val.is_empty() {
                return;
            }
            if let Some(msg) = view.orchestrator.add_custom_stdio_agent(&val) {
                view.inputs.clear(InputTarget::CustomAcpCmd);
                view.focused_input = None;
                view.status_banner = msg;
            } else {
                view.status_banner =
                    "Enter a valid local ACP stdio command (e.g. goose acp)".to_owned();
            }
            cx.notify();
        }
        InputTarget::SwarmGoal => {
            let raw = view.inputs.get(InputTarget::SwarmGoal).trim().to_owned();
            let goal = if raw.is_empty() {
                "Audit active chart structure, 4-venue NBBO depth & paper risk".to_owned()
            } else {
                raw
            };
            let status = view.orchestrator.spawn_swarm(
                &mut view.acp,
                &mut view.engine,
                &view.acp_session_id,
                &goal,
            );
            view.materialize_pending_snapshots();
            if let Some(newest) = view.orchestrator.runs.first() {
                view.selected_workflow_run_id = newest.run_id.clone();
            }
            view.persist_orchestrator();
            view.inputs.clear(InputTarget::SwarmGoal);
            view.focused_input = None;
            view.status_banner = status;
            cx.notify();
        }
        InputTarget::ProviderDisplayName => {
            let new_name = view
                .inputs
                .get(InputTarget::ProviderDisplayName)
                .trim()
                .to_owned();
            if !new_name.is_empty() {
                let pid = view.selected_agent_settings_id.clone();
                view.orchestrator.rename_provider(&pid, &new_name);
                view.persist_orchestrator();
                view.status_banner = format!("Renamed provider to {new_name}");
            }
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::ProviderBinaryPath => {
            let val = view
                .inputs
                .get(InputTarget::ProviderBinaryPath)
                .trim()
                .to_owned();
            let pid = view.selected_agent_settings_id.clone();
            view.orchestrator.set_provider_binary_path(&pid, &val);
            view.persist_orchestrator();
            view.status_banner = if val.is_empty() {
                format!("Reset binary path override for {pid}")
            } else {
                format!("Updated binary path for {pid}: {val}")
            };
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::ProviderLaunchArgs => {
            let val = view
                .inputs
                .get(InputTarget::ProviderLaunchArgs)
                .trim()
                .to_owned();
            let pid = view.selected_agent_settings_id.clone();
            view.orchestrator.set_provider_launch_args(&pid, &val);
            view.persist_orchestrator();
            view.status_banner = if val.is_empty() {
                format!("Cleared launch args for {pid}")
            } else {
                format!("Updated launch args for {pid}")
            };
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::ProviderCustomModelSlug => {
            let val = view
                .inputs
                .get(InputTarget::ProviderCustomModelSlug)
                .trim()
                .to_owned();
            if val.is_empty() {
                return;
            }
            let pid = view.selected_agent_settings_id.clone();
            match view.orchestrator.add_custom_model(&pid, &val, None) {
                Ok(slug) => {
                    view.inputs.clear(InputTarget::ProviderCustomModelSlug);
                    view.show_add_custom_model = false;
                    view.persist_orchestrator();
                    view.status_banner = format!("Added custom model `{slug}` to {pid}");
                }
                Err(err) => {
                    view.status_banner = err;
                }
            }
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::ProviderEnvKey => {
            let key = view.inputs.get(InputTarget::ProviderEnvKey).trim().to_owned();
            if key.is_empty() {
                view.focused_input = None;
            } else {
                view.focused_input = Some(InputTarget::ProviderEnvValue);
            }
            cx.notify();
        }
        InputTarget::ProviderEnvValue => {
            let key = view.inputs.get(InputTarget::ProviderEnvKey).trim().to_owned();
            let val = view.inputs.get(InputTarget::ProviderEnvValue).to_owned();
            if key.is_empty() {
                view.status_banner = "Enter an environment variable key first".to_owned();
                view.focused_input = Some(InputTarget::ProviderEnvKey);
                cx.notify();
                return;
            }
            let pid = view.selected_agent_settings_id.clone();
            let sensitive = view.provider_env_sensitive;
            match view
                .orchestrator
                .upsert_provider_env_var(&pid, &key, &val, sensitive)
            {
                Ok(saved_key) => {
                    view.inputs.clear(InputTarget::ProviderEnvKey);
                    view.inputs.clear(InputTarget::ProviderEnvValue);
                    view.show_add_env_var = false;
                    view.persist_orchestrator();
                    view.status_banner = format!("Saved env var `{saved_key}` for {pid}");
                }
                Err(err) => {
                    view.status_banner = err;
                }
            }
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::ModelPickerSearch | InputTarget::ProviderModelFilter => {
            cx.notify();
        }
        InputTarget::OrderLimitPrice
        | InputTarget::OrderStopLoss
        | InputTarget::OrderTakeProfit
        | InputTarget::WatchlistSearch
        | InputTarget::PineEditor => {
            view.focused_input = None;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_custom_timeframes() {
        assert_eq!(normalize_custom_timeframe("5").as_deref(), Some("5m"));
        assert_eq!(normalize_custom_timeframe("22m").as_deref(), Some("22m"));
        assert_eq!(normalize_custom_timeframe("3h").as_deref(), Some("3h"));
        assert_eq!(normalize_custom_timeframe("2D").as_deref(), Some("2D"));
        assert_eq!(normalize_custom_timeframe("1W").as_deref(), Some("1W"));
        assert_eq!(normalize_custom_timeframe("1M").as_deref(), Some("1M"));
        assert_eq!(normalize_custom_timeframe("0m"), None);
        assert_eq!(normalize_custom_timeframe("invalid"), None);
    }

    #[test]
    fn normalizes_watchlist_symbols() {
        assert_eq!(
            normalize_symbol_input("dogeusdt").as_deref(),
            Some("BINANCE:DOGEUSDT")
        );
        assert_eq!(
            normalize_symbol_input("nvda").as_deref(),
            Some("NASDAQ:NVDA")
        );
        assert_eq!(
            normalize_symbol_input("eurusd").as_deref(),
            Some("FX:EURUSD")
        );
        assert_eq!(
            normalize_symbol_input("COINBASE:BTCUSDT").as_deref(),
            Some("COINBASE:BTCUSDT")
        );
    }

    #[test]
    fn maps_alert_conditions_to_engine_payloads() {
        assert_eq!(
            alert_condition_engine_str(AlertConditionKind::CrossingUp),
            "crosses-up"
        );
        assert_eq!(
            alert_condition_engine_str(AlertConditionKind::CrossingDown),
            "crosses-down"
        );
        assert_eq!(
            alert_condition_engine_str(AlertConditionKind::PriceAbove),
            "price-above"
        );
        assert_eq!(
            alert_condition_engine_str(AlertConditionKind::PriceBelow),
            "price-below"
        );
    }
}
