//! Pure-Rust GPUI editable text input helpers (keyboard-focused via `InputTarget`).

use crate::GalerWorkstationView;
use crate::chart::to_gpui_rgba;
use crate::motion::{
    SPRING_FOCUS, blinking_caret, focus_ring_shadow, hover_tint, interactive_icon_btn,
};
use crate::state::{
    AlertConditionKind, ComposerAutocompleteItem, ComposerAutocompleteKind, InputTarget,
    PopoverKind,
};
use galer_data::default_symbol_directory;
use galer_drawings::catalog as drawing_catalog;
use galer_indicators::library_catalog;
use galer_theme::{Rgba8, ThemePalette};
use galer_types::{ColorScheme, Timeframe};
use gpui::{
    AnimationExt, AnimationPhase, ClipboardItem, Context, Div, FontWeight, IntoElement,
    KeyDownEvent, MouseButton, SharedString, SpringAnimation, SpringAnimationElement, Stateful,
    div, prelude::*, px,
};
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

/// Normalizes a user-typed symbol string into canonical `EXCHANGE:TICKER` form across all asset classes.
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
    if matches!(
        trimmed.as_str(),
        "SPX" | "NDX" | "DJI" | "VIX" | "DXY" | "RUT" | "FTSE" | "N225" | "HSI"
    ) {
        return Some(format!("INDEX:{trimmed}"));
    }
    if matches!(trimmed.as_str(), "US10Y" | "US30Y" | "US02Y" | "US13W") {
        return Some(format!("BOND:{trimmed}"));
    }
    if matches!(
        trimmed.as_str(),
        "XAUUSD" | "XAGUSD" | "GOLD" | "SILVER" | "WTI" | "USOIL" | "BRENT" | "NATGAS" | "COPPER"
    ) {
        return Some(format!("COMMODITY:{trimmed}"));
    }
    if trimmed.ends_with(".P") || trimmed.ends_with("-PERP") {
        return Some(format!("BINANCE_PERP:{trimmed}"));
    }
    if trimmed.ends_with("USDT")
        || trimmed.ends_with("USDC")
        || trimmed.ends_with("BTC")
        || trimmed.ends_with("ETH")
    {
        Some(format!("BINANCE:{trimmed}"))
    } else if trimmed.len() == 6
        && trimmed.bytes().all(|b| b.is_ascii_alphabetic())
        && (trimmed.ends_with("USD")
            || trimmed.ends_with("JPY")
            || trimmed.ends_with("EUR")
            || trimmed.ends_with("GBP")
            || trimmed.ends_with("CHF")
            || trimmed.ends_with("CAD")
            || trimmed.ends_with("AUD")
            || trimmed.ends_with("NZD")
            || trimmed.ends_with("IDR"))
    {
        Some(format!("FX:{trimmed}"))
    } else if trimmed.contains('.') {
        Some(format!("GLOBAL:{trimmed}"))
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

/// Built-in `/` slash commands advertised by the T3 Quant Composer autocomplete menu.
pub const SLASH_COMMAND_CATALOG: [(&str, &str, &str); 8] = [
    ("/swarm", "/swarm ", "Launch multi-agent TradingAgents committee"),
    ("/buy", "/buy ", "Prepare or execute a paper BUY order"),
    ("/sell", "/sell ", "Prepare or execute a paper SELL order"),
    ("/alert", "/alert ", "Create a price alert on the active symbol"),
    ("/pine", "/pine ", "Open Pine v6 editor & run strategy backtest"),
    ("/clear", "/clear", "Clear active Quant thread transcript"),
    ("/plan", "/plan ", "Switch permissions to Plan-Only & inspect route"),
    ("/snapshot", "/snapshot", "Export PNG chart snapshot & attach context"),
];

/// Detects an active `/` slash command or `@` symbol mention token ending at `caret`.
/// Returns `(token_start_byte, caret_byte, kind, query)`.
pub fn detect_composer_autocomplete(
    text: &str,
    caret: usize,
) -> Option<(usize, usize, ComposerAutocompleteKind, String)> {
    let mut safe_caret = caret.min(text.len());
    while safe_caret > 0 && !text.is_char_boundary(safe_caret) {
        safe_caret = safe_caret.saturating_sub(1);
    }
    let before = text.get(..safe_caret)?;
    let token_start = before
        .rfind(|c: char| c.is_whitespace())
        .map_or(0, |ws| ws.saturating_add(1));
    let token = before.get(token_start..)?;
    if let Some(rest) = token.strip_prefix('/') {
        // Slash commands trigger only at the start of the prompt or line
        let line_start = before
            .rfind('\n')
            .map_or(0, |nl| nl.saturating_add(1));
        if token_start == line_start && !rest.contains('/') {
            return Some((
                token_start,
                safe_caret,
                ComposerAutocompleteKind::Slash,
                rest.to_lowercase(),
            ));
        }
    } else if let Some(rest) = token.strip_prefix('@')
        && !rest.contains('@')
    {
        return Some((
            token_start,
            safe_caret,
            ComposerAutocompleteKind::Mention,
            rest.to_lowercase(),
        ));
    }
    None
}

/// Computes live autocomplete candidates for the active `/` or `@` token in `QuantPrompt`.
pub fn composer_autocomplete_items(
    view: &GalerWorkstationView,
) -> Vec<ComposerAutocompleteItem> {
    if view.composer_autocomplete_dismissed {
        return Vec::new();
    }
    let text = view.inputs.get(InputTarget::QuantPrompt);
    let caret = view.inputs.caret(InputTarget::QuantPrompt);
    let Some((_, _, kind, query)) = detect_composer_autocomplete(text, caret) else {
        return Vec::new();
    };
    match kind {
        ComposerAutocompleteKind::Slash => SLASH_COMMAND_CATALOG
            .iter()
            .filter(|(label, _, detail)| {
                query.is_empty()
                    || label.to_lowercase().contains(&query)
                    || detail.to_lowercase().contains(&query)
            })
            .map(|(label, insert, detail)| ComposerAutocompleteItem {
                kind: ComposerAutocompleteKind::Slash,
                insert: (*insert).to_owned(),
                label: (*label).to_owned(),
                detail: (*detail).to_owned(),
            })
            .collect(),
        ComposerAutocompleteKind::Mention => {
            let mut out = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for q in view.engine.quotes.values() {
                let ticker = q.id.symbol_part().to_owned();
                let full = q.id.as_str().to_owned();
                let matches = query.is_empty()
                    || ticker.to_lowercase().contains(&query)
                    || full.to_lowercase().contains(&query);
                if matches && seen.insert(ticker.clone()) {
                    out.push(ComposerAutocompleteItem {
                        kind: ComposerAutocompleteKind::Mention,
                        insert: format!("@{ticker} "),
                        label: format!("@{ticker}"),
                        detail: format!("{full} · {:.2}", q.last),
                    });
                }
            }
            if let Ok(dir) = default_symbol_directory() {
                for sym in dir {
                    let ticker = sym.ticker.clone();
                    let matches = query.is_empty()
                        || ticker.to_lowercase().contains(&query)
                        || sym.name.to_lowercase().contains(&query)
                        || sym.id.as_str().to_lowercase().contains(&query);
                    if matches && seen.insert(ticker.clone()) {
                        out.push(ComposerAutocompleteItem {
                            kind: ComposerAutocompleteKind::Mention,
                            insert: format!("@{ticker} "),
                            label: format!("@{ticker}"),
                            detail: format!("{} · {}", sym.name, sym.venue.as_str().to_uppercase()),
                        });
                    }
                    if out.len() >= 8 {
                        break;
                    }
                }
            }
            out.truncate(8);
            out
        }
    }
}

/// Applies a selected `/` or `@` autocomplete candidate at the active caret token range.
pub fn apply_composer_autocomplete(
    view: &mut GalerWorkstationView,
    item: &ComposerAutocompleteItem,
) {
    let text = view.inputs.get(InputTarget::QuantPrompt).to_owned();
    let caret = view.inputs.caret(InputTarget::QuantPrompt);
    let Some((start, end, _, _)) = detect_composer_autocomplete(&text, caret) else {
        return;
    };
    let prefix = text.get(..start).unwrap_or("");
    let suffix = text.get(end..).unwrap_or("");
    let mut next = String::with_capacity(prefix.len() + item.insert.len() + suffix.len());
    next.push_str(prefix);
    next.push_str(&item.insert);
    let new_caret = next.len();
    next.push_str(suffix);
    view.inputs.set(InputTarget::QuantPrompt, next);
    view.inputs.set_caret(InputTarget::QuantPrompt, new_caret);
    view.composer_autocomplete_idx = 0;
    view.composer_autocomplete_dismissed = false;
}

/// Default soft-wrap visual column budget for the `312px`-wide Quant Chat composer
/// (`268px` inner text area at `12.5px` UI font — prevents any horizontal clipping).
pub const QUANT_COMPOSER_WRAP_COLS: usize = 32;

/// One visual wrapped line slice `[start_byte..end_byte]` within an editable text buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrappedVisualLine {
    pub start_byte: usize,
    pub end_byte: usize,
    /// `true` when this visual row ends at a hard `'\n'` or end-of-text; `false` on a soft wrap.
    pub ends_hard: bool,
}

/// Proportional visual width weight (in hundredths of a standard Latin character) so word-wrap
/// stays comfortable across uppercase, narrow punctuation, and wide CJK/symbol glyphs.
fn char_visual_units(ch: char) -> u32 {
    if ch > '\u{2E80}' {
        180
    } else {
        match ch {
            ' ' | '\t' | 'i' | 'l' | 't' | 'f' | 'j' | 'r' | '.' | ',' | ':' | ';' | '!' | '|'
            | '\'' | '`' => 58,
            'm' | 'w' | 'M' | 'W' | '@' | '%' | '#' | '&' => 135,
            'A'..='Z' => 115,
            _ => 100,
        }
    }
}

/// Soft-wraps `text` into visual lines honoring both explicit `'\n'` breaks and word-boundary
/// wrapping within `max_cols` (with automatic character-wrap fallback for unbroken long tokens).
pub fn wrap_text_visual_lines(text: &str, max_cols: usize) -> Vec<WrappedVisualLine> {
    let max_units = (max_cols.max(4) as u32).saturating_mul(100);
    let mut out = Vec::new();
    let mut para_start = 0_usize;

    for para in text.split('\n') {
        let para_end = para_start.saturating_add(para.len());
        if para.is_empty() {
            out.push(WrappedVisualLine {
                start_byte: para_start,
                end_byte: para_end,
                ends_hard: true,
            });
            para_start = para_end.saturating_add(1);
            continue;
        }

        let mut line_start = para_start;
        let mut units = 0_u32;
        let mut last_break: Option<(usize, u32)> = None;

        for (rel_idx, ch) in para.char_indices() {
            let abs_idx = para_start.saturating_add(rel_idx);
            let next_abs = abs_idx.saturating_add(ch.len_utf8());
            let ch_units = char_visual_units(ch);

            // Keep trailing spaces at the end of the current visual row so the next word wraps cleanly.
            let is_space = matches!(ch, ' ' | '\t');
            if !is_space && units > 0 && units.saturating_add(ch_units) > max_units {
                if let Some((brk_abs, brk_units)) = last_break
                    && brk_abs > line_start
                {
                    out.push(WrappedVisualLine {
                        start_byte: line_start,
                        end_byte: brk_abs,
                        ends_hard: false,
                    });
                    line_start = brk_abs;
                    units = units.saturating_sub(brk_units);
                    last_break = None;
                    if units > 0 && units.saturating_add(ch_units) > max_units {
                        out.push(WrappedVisualLine {
                            start_byte: line_start,
                            end_byte: abs_idx,
                            ends_hard: false,
                        });
                        line_start = abs_idx;
                        units = 0;
                    }
                } else {
                    out.push(WrappedVisualLine {
                        start_byte: line_start,
                        end_byte: abs_idx,
                        ends_hard: false,
                    });
                    line_start = abs_idx;
                    units = 0;
                    last_break = None;
                }
            }

            units = units.saturating_add(ch_units);
            if matches!(ch, ' ' | '\t' | '-' | '/') {
                last_break = Some((next_abs, units));
            }
        }

        out.push(WrappedVisualLine {
            start_byte: line_start,
            end_byte: para_end,
            ends_hard: true,
        });
        para_start = para_end.saturating_add(1);
    }

    if out.is_empty() {
        out.push(WrappedVisualLine {
            start_byte: 0,
            end_byte: 0,
            ends_hard: true,
        });
    }
    out
}

/// Maps a byte offset `caret_byte` inside `text` to its exact `(visual_row, col_byte_offset)`
/// across `lines` produced by [`wrap_text_visual_lines`].
pub fn caret_visual_line_and_offset(
    lines: &[WrappedVisualLine],
    caret_byte: usize,
) -> (usize, usize) {
    for (idx, line) in lines.iter().enumerate() {
        if caret_byte < line.start_byte {
            return (idx, 0);
        }
        if caret_byte < line.end_byte {
            return (idx, caret_byte.saturating_sub(line.start_byte));
        }
        if caret_byte == line.end_byte {
            if line.ends_hard || idx + 1 >= lines.len() {
                return (idx, line.end_byte.saturating_sub(line.start_byte));
            }
            if let Some(next) = lines.get(idx + 1)
                && next.start_byte == caret_byte
            {
                return (idx + 1, 0);
            }
            return (idx, line.end_byte.saturating_sub(line.start_byte));
        }
    }
    let last_idx = lines.len().saturating_sub(1);
    let last_len = lines
        .last()
        .map_or(0, |l| l.end_byte.saturating_sub(l.start_byte));
    (last_idx, last_len)
}

/// Moves the caret vertically by `delta_rows` (`-1` up, `+1` down) across soft-wrapped visual rows,
/// preserving horizontal character column. Returns `None` when already at the top/bottom visual row.
pub fn visual_move_vertical(
    text: &str,
    caret_byte: usize,
    max_cols: usize,
    delta_rows: isize,
) -> Option<usize> {
    let lines = wrap_text_visual_lines(text, max_cols);
    let (row, col_bytes) = caret_visual_line_and_offset(&lines, caret_byte.min(text.len()));
    let target_row = if delta_rows < 0 {
        row.checked_sub(delta_rows.unsigned_abs())?
    } else {
        let next = row.checked_add(delta_rows as usize)?;
        if next >= lines.len() {
            return None;
        }
        next
    };
    let cur_line = lines.get(row)?;
    let col_chars = text
        .get(cur_line.start_byte..cur_line.start_byte.saturating_add(col_bytes))
        .map_or(0, |s| s.chars().count());
    let dst_line = lines.get(target_row)?;
    let dst_slice = text.get(dst_line.start_byte..dst_line.end_byte).unwrap_or("");
    let dst_off = dst_slice
        .char_indices()
        .nth(col_chars)
        .map_or(dst_slice.len(), |(b, _)| b);
    Some(dst_line.start_byte.saturating_add(dst_off))
}

/// Applies a zero-layout-shift hover border lift + spring-animated focus border & soft accent glow.
fn apply_input_focus_spring(
    el: Stateful<Div>,
    id: &'static str,
    focused: bool,
    pal: ThemePalette,
) -> SpringAnimationElement<Stateful<Div>> {
    let is_dark = pal.scheme == ColorScheme::Dark;
    let rest_bg = to_gpui_rgba(pal.bg);
    let focus_bg = to_gpui_rgba(pal.surface_elev);
    let rest_border = to_gpui_rgba(pal.border);
    let focus_border = to_gpui_rgba(pal.accent);
    let hover_bg = to_gpui_rgba(hover_tint(pal.bg, pal));
    let hover_border = to_gpui_rgba(pal.border_strong);
    let max_glow = if is_dark { 0.30_f32 } else { 0.20_f32 };
    let accent = pal.accent;

    el.when(!focused, move |d| {
        d.hover(move |s| s.bg(hover_bg).border_color(hover_border))
    })
    .with_spring(
        SharedString::from(format!("{id}-focus-spring")),
        SpringAnimation::new(SPRING_FOCUS)
            .to(focused)
            .with_epsilon(0.005),
        move |box_el, phase: AnimationPhase| {
            let bg = phase.interpolate_clamped(rest_bg, focus_bg);
            let border = phase.interpolate_clamped(rest_border, focus_border);
            let glow_alpha = phase.interpolate_clamped(0.0_f32, max_glow);
            box_el
                .bg(bg)
                .border_color(border)
                .shadow(focus_ring_shadow(accent, glow_alpha))
        },
    )
}

/// Visual styling parameters for an editable text line with blinking caret & selection highlight.
#[derive(Debug, Clone, Copy)]
struct EditableLineStyle {
    text_col: Rgba8,
    caret_col: Rgba8,
    sel_bg: Rgba8,
    caret_h: f32,
}

/// Renders one line of editable text with a real blinking caret split at `line_caret_opt` and optional select-all highlight.
fn render_editable_line_with_caret(
    caret_id_prefix: &'static str,
    line: &str,
    line_caret_opt: Option<usize>,
    selected_all: bool,
    style: EditableLineStyle,
) -> gpui::Div {
    let mut row = div().flex().items_center().min_w(px(0.0));
    if selected_all && !line.is_empty() {
        row = row.child(
            div()
                .rounded(px(2.0))
                .px(px(1.0))
                .bg(to_gpui_rgba(style.sel_bg))
                .text_color(to_gpui_rgba(style.text_col))
                .child(line.to_owned()),
        );
    } else if let Some(caret_off) = line_caret_opt {
        let mut safe = caret_off.min(line.len());
        while safe > 0 && !line.is_char_boundary(safe) {
            safe = safe.saturating_sub(1);
        }
        let before = line.get(..safe).unwrap_or("");
        let after = line.get(safe..).unwrap_or("");
        if !before.is_empty() {
            row = row.child(
                div()
                    .text_color(to_gpui_rgba(style.text_col))
                    .child(before.to_owned()),
            );
        }
        row = row.child(blinking_caret(
            SharedString::from(format!("{caret_id_prefix}-caret")),
            style.caret_h,
            style.caret_col,
        ));
        if !after.is_empty() {
            row = row.child(
                div()
                    .text_color(to_gpui_rgba(style.text_col))
                    .child(after.to_owned()),
            );
        }
    } else if line.is_empty() {
        row = row.child(div().text_color(to_gpui_rgba(style.text_col)).child(" "));
    } else {
        row = row.child(
            div()
                .text_color(to_gpui_rgba(style.text_col))
                .child(line.to_owned()),
        );
    }
    row
}

/// Renders a Vela-styled editable text input box (single-line or caret-navigable multiline with line numbers).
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
    let caret = view.inputs.caret(target);
    let selected_all = view.inputs.is_selected_all(target);
    let focused = view.focused_input == Some(target);
    let is_empty = text.is_empty();
    let border_col = if focused { pal.accent } else { pal.border };
    let bg_col = if focused { pal.surface_elev } else { pal.bg };
    let sel_bg = Rgba8::rgba(pal.accent.r, pal.accent.g, pal.accent.b, 85);

    if multiline {
        let mut lines_col = div()
            .id(SharedString::from(format!("{id}-scroll")))
            .flex()
            .flex_col()
            .gap(px(1.5))
            .w_full()
            .h_full()
            .overflow_y_scroll()
            .font_family(crate::MONO_FONT)
            .text_size(px(11.0));

        if is_empty {
            let mut empty_row = div().flex().items_center().gap(px(4.0));
            empty_row = empty_row.child(
                div()
                    .w(px(22.0))
                    .flex_shrink_0()
                    .text_color(to_gpui_rgba(pal.border_strong))
                    .child("1"),
            );
            if focused {
                empty_row = empty_row.child(blinking_caret(
                    SharedString::from(format!("{id}-empty-caret")),
                    13.0,
                    pal.accent_bright,
                ));
            }
            empty_row = empty_row.child(
                div()
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(placeholder),
            );
            lines_col = lines_col.child(empty_row);
        } else {
            let mut byte_cursor = 0_usize;
            for (idx, line) in text.split('\n').enumerate() {
                let line_start = byte_cursor;
                let line_end = line_start.saturating_add(line.len());
                byte_cursor = line_end.saturating_add(1);
                let line_caret = if focused && caret >= line_start && caret <= line_end {
                    Some(caret.saturating_sub(line_start))
                } else {
                    None
                };
                let is_caret_line = line_caret.is_some();
                let line_num = idx.saturating_add(1);
                let row = div()
                    .id(SharedString::from(format!("{id}-ln-{idx}")))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_h(px(15.5))
                    .rounded(px(3.0))
                    .bg(to_gpui_rgba(if is_caret_line {
                        Rgba8::rgba(pal.selected_bg.r, pal.selected_bg.g, pal.selected_bg.b, 90)
                    } else {
                        bg_col
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.focused_input = Some(target);
                            this.inputs.set_caret(target, line_end);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(24.0))
                            .flex_shrink_0()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(if is_caret_line {
                                pal.fg_soft
                            } else {
                                pal.border_strong
                            }))
                            .child(format!("{line_num:>2}")),
                    )
                    .child(render_editable_line_with_caret(
                        id,
                        line,
                        line_caret,
                        selected_all,
                        EditableLineStyle {
                            text_col: pal.fg_bright,
                            caret_col: pal.accent_bright,
                            sel_bg,
                            caret_h: 13.0,
                        },
                    ));
                lines_col = lines_col.child(row);
            }
        }

        return apply_input_focus_spring(
            div()
                .id(id)
                .w_full()
                .flex_1()
                .min_h(px(96.0))
                .px(px(8.0))
                .py(px(6.0))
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
                .child(lines_col),
            id,
            focused,
            pal,
        );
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
                blinking_caret(
                    SharedString::from(format!("{id}-empty-caret")),
                    14.0,
                    pal.accent_bright,
                )
                .map_element(|el| el.mr(px(2.0))),
            );
        }
        content = content.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(placeholder),
        );
    } else {
        content = content.child(render_editable_line_with_caret(
            id,
            &text,
            focused.then_some(caret),
            selected_all,
            EditableLineStyle {
                text_col: pal.fg_bright,
                caret_col: pal.accent_bright,
                sel_bg,
                caret_h: 14.0,
            },
        ));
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
            interactive_icon_btn(
                div()
                    .id(SharedString::from(format!("{id}-clear")))
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.inputs.clear(target);
                            sync_numeric_input(this, target);
                            this.focused_input = Some(target);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child("×"),
                false,
                pal,
            ),
        );
    }

    apply_input_focus_spring(box_el, id, focused, pal)
}

/// Borderless, transparent editable text input used inside unified T3 Code composer surfaces.
///
/// For `InputTarget::QuantPrompt`, long typed paragraphs automatically soft-wrap across multiple
/// visual rows, auto-grow vertically from 1 row up to ~6 rows (`114px`), scroll cleanly when
/// exceeding `max_h`, and render the visible caret at the exact wrapped row & column.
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
    let caret = view.inputs.caret(target);
    let selected_all = view.inputs.is_selected_all(target);
    let is_empty = text.is_empty();
    let sel_bg = Rgba8::rgba(pal.accent.r, pal.accent.g, pal.accent.b, 85);
    let is_composer = target == InputTarget::QuantPrompt;

    let wrapped = if is_composer && !is_empty {
        wrap_text_visual_lines(&text, QUANT_COMPOSER_WRAP_COLS)
    } else {
        Vec::new()
    };
    let composer_rows = wrapped.len().max(1);
    let composer_h = ((composer_rows as f32) * 19.5 + 1.0).clamp(20.5, 114.0);

    let mut content = if is_composer {
        div()
            .id(SharedString::from(format!("{id}-scroll")))
            .track_scroll(&view.quant_prompt_scroll)
            .flex()
            .flex_col()
            .gap(px(1.5))
            .flex_1()
            .min_w(px(0.0))
            .h(px(composer_h))
            .max_h(px(114.0))
            .overflow_y_scroll()
            .text_size(px(12.5))
    } else {
        div()
            .id(SharedString::from(format!("{id}-single")))
            .flex()
            .flex_col()
            .gap(px(1.5))
            .flex_1()
            .min_w(px(0.0))
            .max_h(px(24.0))
            .overflow_hidden()
            .text_size(px(12.5))
    };

    if is_empty {
        let mut row = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .w_full()
            .h(px(19.5));
        if focused {
            row = row.child(
                blinking_caret(
                    SharedString::from(format!("{id}-empty-caret")),
                    14.0,
                    pal.fg_bright,
                )
                .map_element(|el| el.mr(px(2.0))),
            );
        }
        row = row.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(placeholder),
        );
        content = content.child(row);
    } else if is_composer {
        let (caret_row, caret_col) = caret_visual_line_and_offset(&wrapped, caret);
        for (idx, vline) in wrapped.iter().enumerate() {
            let line_str = text.get(vline.start_byte..vline.end_byte).unwrap_or("");
            let line_caret = if focused && idx == caret_row {
                Some(caret_col)
            } else {
                None
            };
            let click_caret = vline.end_byte;
            content = content.child(
                div()
                    .id(SharedString::from(format!("{id}-wln-{idx}")))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .w_full()
                    .h(px(18.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.focused_input = Some(target);
                            this.inputs.set_caret(target, click_caret);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(render_editable_line_with_caret(
                        id,
                        line_str,
                        line_caret,
                        selected_all,
                        EditableLineStyle {
                            text_col: pal.fg_bright,
                            caret_col: pal.fg_bright,
                            sel_bg,
                            caret_h: 14.0,
                        },
                    )),
            );
        }
    } else {
        let mut byte_cursor = 0_usize;
        for (idx, line) in text.split('\n').enumerate() {
            let line_start = byte_cursor;
            let line_end = line_start.saturating_add(line.len());
            byte_cursor = line_end.saturating_add(1);
            let line_caret = if focused && caret >= line_start && caret <= line_end {
                Some(caret.saturating_sub(line_start))
            } else {
                None
            };
            content = content.child(
                div()
                    .id(SharedString::from(format!("{id}-ln-{idx}")))
                    .flex()
                    .items_center()
                    .min_h(px(18.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.focused_input = Some(target);
                            this.inputs.set_caret(target, line_end);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(render_editable_line_with_caret(
                        id,
                        line,
                        line_caret,
                        selected_all,
                        EditableLineStyle {
                            text_col: pal.fg_bright,
                            caret_col: pal.fg_bright,
                            sel_bg,
                            caret_h: 14.0,
                        },
                    )),
            );
        }
    }

    div()
        .id(id)
        .flex()
        .items_start()
        .w_full()
        .min_h(px(if is_composer { 24.0 } else { 22.0 }))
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
    let caret = view.inputs.caret(target);
    let selected_all = view.inputs.is_selected_all(target);
    let focused = view.focused_input == Some(target);
    let is_empty = text.is_empty();
    let border_col = if focused { pal.accent } else { pal.border };
    let bg_col = if focused { pal.surface_elev } else { pal.bg };
    let sel_bg = Rgba8::rgba(pal.accent.r, pal.accent.g, pal.accent.b, 85);

    let mut inner = div()
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(crate::MONO_FONT)
        .text_size(px(11.0));

    if is_empty {
        if focused {
            inner = inner.child(
                blinking_caret(
                    SharedString::from(format!("{id}-empty-caret")),
                    12.0,
                    pal.accent_bright,
                )
                .map_element(|el| el.mr(px(2.0))),
            );
        }
        inner = inner.child(
            div()
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(placeholder),
        );
    } else {
        inner = inner.child(render_editable_line_with_caret(
            id,
            &text,
            focused.then_some(caret),
            selected_all,
            EditableLineStyle {
                text_col: pal.fg_bright,
                caret_col: pal.accent_bright,
                sel_bg,
                caret_h: 12.0,
            },
        ));
    }

    apply_input_focus_spring(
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
            .child(inner),
        id,
        focused,
        pal,
    )
}

/// Processes keyboard input when an `InputTarget` is focused (plus Model Picker keyboard navigation).
/// Returns `true` if the event was consumed.
pub fn handle_input_keydown(
    view: &mut GalerWorkstationView,
    event: &KeyDownEvent,
    cx: &mut Context<GalerWorkstationView>,
) -> bool {
    let key = event.keystroke.key.as_str();
    let mods = event.keystroke.modifiers;
    let primary = crate::is_primary_modifier(&mods);

    // T3 Model Picker keyboard navigation (ArrowUp/ArrowDown/Enter + single-Esc close)
    if view.active_popover == Some(PopoverKind::QuantModelMenu) {
        if key == "escape" {
            view.active_popover = None;
            view.focused_input = None;
            view.model_picker_perms_open = false;
            cx.notify();
            return true;
        }
        if key == "up" {
            view.move_model_picker_cursor(-1);
            cx.notify();
            return true;
        }
        if key == "down" {
            view.move_model_picker_cursor(1);
            cx.notify();
            return true;
        }
        if (key == "enter" || key == "return") && view.activate_model_picker_cursor() {
            cx.notify();
            return true;
        }
    }

    // TradingView Symbol Search Modal full keyboard navigation (`ArrowUp`/`ArrowDown`/`Enter`/`Esc`)
    if view.active_popover == Some(PopoverKind::SymbolSearch) {
        if key == "escape" {
            view.active_popover = None;
            view.show_symbol_modal = false;
            view.focused_input = None;
            view.symbol_search_cursor = 0;
            cx.notify();
            return true;
        }
        if key == "up" {
            view.move_symbol_search_cursor(-1);
            cx.notify();
            return true;
        }
        if key == "down" {
            view.move_symbol_search_cursor(1);
            cx.notify();
            return true;
        }
        if (key == "enter" || key == "return") && view.confirm_symbol_search_selection(cx) {
            return true;
        }
    }

    let Some(target) = view.focused_input else {
        return false;
    };

    let is_multiline = matches!(target, InputTarget::QuantPrompt | InputTarget::PineEditor);

    // Quant Composer live `/` and `@` autocomplete popup keyboard interception
    if target == InputTarget::QuantPrompt {
        let items = composer_autocomplete_items(view);
        if !items.is_empty() {
            if key == "escape" {
                view.composer_autocomplete_dismissed = true;
                cx.notify();
                return true;
            }
            if key == "up" {
                let len = items.len();
                view.composer_autocomplete_idx = if view.composer_autocomplete_idx == 0 {
                    len.saturating_sub(1)
                } else {
                    view.composer_autocomplete_idx.saturating_sub(1)
                };
                cx.notify();
                return true;
            }
            if key == "down" {
                view.composer_autocomplete_idx =
                    view.composer_autocomplete_idx.saturating_add(1) % items.len();
                cx.notify();
                return true;
            }
            if key == "tab" || ((key == "enter" || key == "return") && !mods.shift) {
                let pick = view
                    .composer_autocomplete_idx
                    .min(items.len().saturating_sub(1));
                if let Some(chosen) = items.get(pick).cloned() {
                    let is_enter = key == "enter" || key == "return";
                    let cur_text = view.inputs.get(InputTarget::QuantPrompt);
                    let cur_caret = view.inputs.caret(InputTarget::QuantPrompt);
                    let already_exact = is_enter
                        && detect_composer_autocomplete(cur_text, cur_caret).is_some_and(
                            |(start, end, _, _)| cur_text.get(start..end) == Some(chosen.insert.as_str()),
                        );
                    if !already_exact {
                        apply_composer_autocomplete(view, &chosen);
                        cx.notify();
                        return true;
                    }
                }
            }
        }
    }

    if key == "escape" {
        view.focused_input = None;
        view.renaming_thread_id = None;
        if view.active_popover.is_some() || view.is_modal_open() {
            view.active_popover = None;
            view.drawing_flyout_anchor_y = None;
            view.price_axis_action = None;
            view.symbol_search_cursor = 0;
            view.inputs.clear(InputTarget::DrawingFlyoutSearch);
            view.model_picker_perms_open = false;
            view.signin_dropdown_open = false;
            view.show_settings_modal = false;
            view.show_palette_modal = false;
            view.show_tray_popover = false;
            view.show_symbol_modal = false;
            view.show_indicators_modal = false;
        }
        cx.notify();
        return true;
    }

    // Clipboard + Select-All + Undo/Redo shortcuts (`Cmd/Ctrl+A/C/X/V/Z`, `Cmd+Shift+Z`, `Ctrl+Y`)
    if crate::is_redo_shortcut(key, &mods) {
        if view.inputs.redo(target) {
            sync_numeric_input(view, target);
            maybe_trigger_live_search(view, target, cx);
            cx.notify();
        }
        return true;
    }
    if primary && !mods.alt {
        match key.to_ascii_lowercase().as_str() {
            "a" => {
                view.inputs.select_all(target);
                cx.notify();
                return true;
            }
            "c" => {
                let txt = view.inputs.get(target).to_owned();
                if !txt.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(txt));
                    view.status_banner = "Copied input text to clipboard".to_owned();
                    cx.notify();
                }
                return true;
            }
            "x" => {
                let txt = view.inputs.get(target).to_owned();
                if !txt.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(txt));
                    view.inputs.select_all(target);
                    view.inputs.backspace_at_caret(target);
                    sync_numeric_input(view, target);
                    maybe_trigger_live_search(view, target, cx);
                    cx.notify();
                }
                return true;
            }
            "v" => {
                if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let normalized = if is_multiline {
                        pasted.replace("\r\n", "\n").replace('\r', "\n")
                    } else {
                        pasted.replace(['\r', '\n'], " ")
                    };
                    view.inputs.insert_at_caret(target, &normalized);
                    if target == InputTarget::QuantPrompt {
                        view.composer_autocomplete_dismissed = false;
                        view.composer_autocomplete_idx = 0;
                        view.quant_prompt_scroll.scroll_to_bottom();
                    }
                    sync_numeric_input(view, target);
                    maybe_trigger_live_search(view, target, cx);
                    cx.notify();
                }
                return true;
            }
            "z" => {
                if view.inputs.undo(target) {
                    sync_numeric_input(view, target);
                    maybe_trigger_live_search(view, target, cx);
                    cx.notify();
                }
                return true;
            }
            _ => {}
        }
    }

    // Caret navigation keys
    match key {
        "left" => {
            view.inputs.move_left(target);
            cx.notify();
            return true;
        }
        "right" => {
            view.inputs.move_right(target);
            cx.notify();
            return true;
        }
        "home" => {
            view.inputs.move_home(target, is_multiline);
            cx.notify();
            return true;
        }
        "end" => {
            view.inputs.move_end(target, is_multiline);
            cx.notify();
            return true;
        }
        "up" => {
            if target == InputTarget::QuantPrompt {
                let text = view.inputs.get(target).to_owned();
                let cur_caret = view.inputs.caret(target);
                if let Some(next_c) =
                    visual_move_vertical(&text, cur_caret, QUANT_COMPOSER_WRAP_COLS, -1)
                {
                    view.inputs.set_caret(target, next_c);
                    cx.notify();
                    return true;
                }
                if view.inputs.history_prev() {
                    view.quant_prompt_scroll.scroll_to_bottom();
                    cx.notify();
                    return true;
                }
                return true;
            }
            if is_multiline && view.inputs.move_up(target) {
                cx.notify();
                return true;
            }
            return true;
        }
        "down" => {
            if target == InputTarget::QuantPrompt {
                let text = view.inputs.get(target).to_owned();
                let cur_caret = view.inputs.caret(target);
                if let Some(next_c) =
                    visual_move_vertical(&text, cur_caret, QUANT_COMPOSER_WRAP_COLS, 1)
                {
                    view.inputs.set_caret(target, next_c);
                    cx.notify();
                    return true;
                }
                if view.inputs.history_next() {
                    view.quant_prompt_scroll.scroll_to_bottom();
                    cx.notify();
                    return true;
                }
                return true;
            }
            if is_multiline && view.inputs.move_down(target) {
                cx.notify();
                return true;
            }
            return true;
        }
        "delete" => {
            view.inputs.delete_forward_at_caret(target);
            if target == InputTarget::QuantPrompt {
                view.composer_autocomplete_dismissed = false;
            }
            sync_numeric_input(view, target);
            maybe_trigger_live_search(view, target, cx);
            cx.notify();
            return true;
        }
        _ => {}
    }

    if key == "backspace" {
        if primary {
            view.inputs.select_all(target);
            view.inputs.backspace_at_caret(target);
        } else {
            view.inputs.backspace_at_caret(target);
        }
        if target == InputTarget::QuantPrompt {
            view.composer_autocomplete_dismissed = false;
            view.composer_autocomplete_idx = 0;
        }
        sync_numeric_input(view, target);
        maybe_trigger_live_search(view, target, cx);
        cx.notify();
        return true;
    }

    if key == "enter" || key == "return" {
        if target == InputTarget::PineEditor {
            view.inputs.insert_at_caret(target, "\n");
            cx.notify();
            return true;
        }
        if target == InputTarget::QuantPrompt && mods.shift {
            view.inputs.insert_at_caret(target, "\n");
            view.quant_prompt_scroll.scroll_to_bottom();
            cx.notify();
            return true;
        }
        submit_input(view, target, cx);
        return true;
    }

    if key == "tab" && target == InputTarget::PineEditor {
        view.inputs.insert_at_caret(target, "    ");
        cx.notify();
        return true;
    }

    if primary || mods.alt {
        return false;
    }

    if let Some(ch) = event.keystroke.key_char.as_deref()
        && !ch.is_empty()
        && !ch.chars().any(char::is_control)
    {
        view.inputs.insert_at_caret(target, ch);
        if target == InputTarget::QuantPrompt {
            view.composer_autocomplete_dismissed = false;
            view.composer_autocomplete_idx = 0;
            view.quant_prompt_scroll.scroll_to_bottom();
        }
        sync_numeric_input(view, target);
        maybe_trigger_live_search(view, target, cx);
        cx.notify();
        return true;
    }

    if key == "space" {
        view.inputs.insert_at_caret(target, " ");
        if target == InputTarget::QuantPrompt {
            view.composer_autocomplete_dismissed = false;
            view.composer_autocomplete_idx = 0;
            view.quant_prompt_scroll.scroll_to_bottom();
        }
        cx.notify();
        return true;
    }

    if key.chars().count() == 1 {
        let ch = if mods.shift {
            key.to_uppercase()
        } else {
            key.to_owned()
        };
        view.inputs.insert_at_caret(target, &ch);
        if target == InputTarget::QuantPrompt {
            view.composer_autocomplete_dismissed = false;
            view.composer_autocomplete_idx = 0;
            view.quant_prompt_scroll.scroll_to_bottom();
        }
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
    if target == InputTarget::SymbolSearch {
        view.symbol_search_cursor = 0;
        view.selected_symbol_preview.clear();
    }
    if matches!(target, InputTarget::SymbolSearch | InputTarget::CompareSearch) {
        let q = view.inputs.get(target).to_owned();
        view.trigger_live_symbol_search(q, cx);
    }
}

fn sync_numeric_input(view: &mut GalerWorkstationView, target: InputTarget) {
    match target {
        InputTarget::OrderQty => {
            view.clear_cached_route_plan();
            if let Ok(parsed) = view.inputs.get(InputTarget::OrderQty).trim().parse::<f64>()
                && parsed.is_finite()
                && parsed > 0.0
            {
                view.order_qty = parsed;
            }
        }
        InputTarget::OrderLimitPrice | InputTarget::OrderStopPrice | InputTarget::OrderTrailingBps => {
            view.clear_cached_route_plan();
        }
        _ => {}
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
            view.inputs.record_prompt_history(&prompt);
            view.inputs.clear(InputTarget::QuantPrompt);
            view.quant_prompt_scroll.scroll_to_bottom();
            view.composer_autocomplete_dismissed = false;
            view.composer_autocomplete_idx = 0;

            // Built-in instant slash command shortcuts
            if attachment.is_none() {
                let lower = prompt.to_lowercase();
                if lower == "/clear" {
                    view.clear_active_chat_thread(cx);
                    return;
                }
                if lower == "/snapshot" {
                    view.export_snapshot_png(cx);
                    let sym = view
                        .engine
                        .active_symbol()
                        .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
                    let tf = view.engine.active_timeframe().label();
                    view.quant_attachment = Some(format!("Chart Snapshot ({sym} · {tf})"));
                    cx.notify();
                    return;
                }
                if lower == "/pine" || lower.starts_with("/pine ") {
                    view.dispatch_command(
                        "inspector:set",
                        json!({ "tab": "pine", "open": true }),
                        cx,
                    );
                    view.dispatch_command("quant:backtest", json!({ "usePine": true }), cx);
                    return;
                }
                if let Some(rest) = prompt.strip_prefix("/plan") {
                    if let Some(t) = view.orchestrator.active_thread_mut() {
                        t.permission_mode = galer_acp::RuntimePermissionMode::PlanOnly;
                    }
                    view.persist_orchestrator();
                    let body = rest.trim();
                    if body.is_empty() {
                        view.status_banner = "Switched Quant permissions to Plan-Only".to_owned();
                        cx.notify();
                        return;
                    }
                    view.enqueue_or_send_acp_prompt(body, cx);
                    return;
                }
                if let Some(rest) = prompt.strip_prefix("/buy") {
                    let body = rest.trim();
                    let cmd_prompt = if body.is_empty() {
                        "buy 0.50".to_owned()
                    } else {
                        format!("buy {body}")
                    };
                    view.enqueue_or_send_acp_prompt(&cmd_prompt, cx);
                    return;
                }
                if let Some(rest) = prompt.strip_prefix("/sell") {
                    let body = rest.trim();
                    let cmd_prompt = if body.is_empty() {
                        "sell 0.50".to_owned()
                    } else {
                        format!("sell {body}")
                    };
                    view.enqueue_or_send_acp_prompt(&cmd_prompt, cx);
                    return;
                }
                if let Some(rest) = prompt.strip_prefix("/alert") {
                    let rest_t = rest.trim();
                    if let Ok(px_val) = rest_t.replace(',', "").parse::<f64>()
                        && px_val.is_finite()
                        && px_val > 0.0
                    {
                        view.dispatch_command(
                            "alerts:create",
                            json!({
                                "price": px_val,
                                "condition": "crosses-up",
                                "title": format!("Alert @ {px_val:.2}"),
                            }),
                            cx,
                        );
                        return;
                    }
                    view.dispatch_command(
                        "inspector:set",
                        json!({ "tab": "alerts", "open": true }),
                        cx,
                    );
                    return;
                }
            }

            let full = match attachment {
                Some(att) if !prompt.is_empty() => {
                    if prompt
                        .get(..6)
                        .is_some_and(|p| p.eq_ignore_ascii_case("/swarm"))
                        && prompt
                            .as_bytes()
                            .get(6)
                            .is_none_or(u8::is_ascii_whitespace)
                    {
                        let rest = prompt.get(6..).unwrap_or("").trim();
                        if rest.is_empty() {
                            format!("/swarm [{att}]")
                        } else {
                            format!("/swarm [{att}] {rest}")
                        }
                    } else {
                        format!("[{att}] {prompt}")
                    }
                }
                Some(att) => format!("Analyze attached context: {att}"),
                None => prompt,
            };
            view.enqueue_or_send_acp_prompt(&full, cx);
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
                view.flush_storage_async(cx);
                cx.notify();
            }
        }
        InputTarget::SymbolSearch => {
            if !view.confirm_symbol_search_selection(cx) {
                let q = view.inputs.get(InputTarget::SymbolSearch).trim().to_owned();
                if let Some(sym) = normalize_symbol_input(&q) {
                    view.active_popover = None;
                    view.show_symbol_modal = false;
                    view.focused_input = None;
                    view.inputs.clear(InputTarget::SymbolSearch);
                    view.symbol_search_cursor = 0;
                    view.dispatch_command("chart:setSymbol", json!({ "symbol": sym }), cx);
                }
            }
        }
        InputTarget::CompareSearch => {
            let q = view.inputs.get(InputTarget::CompareSearch).trim().to_lowercase();
            let live_pick = view
                .live_search_results
                .iter()
                .find(|s| {
                    q.is_empty()
                        || s.instrument.as_str().to_lowercase().contains(&q)
                        || s.ticker.to_lowercase().contains(&q)
                        || s.name.to_lowercase().contains(&q)
                })
                .map(|s| s.instrument.as_str().to_owned());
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
                view.drawing_flyout_anchor_y = None;
                view.focused_input = None;
                view.inputs.clear(InputTarget::DrawingFlyoutSearch);
                view.pending_drawing = None;
                view.pending_brush = None;
                view.pending_multi_points = None;
                view.dispatch_command("chart:setMode", json!({ "mode": null }), cx);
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
            view.inputs.clear(InputTarget::SwarmGoal);
            view.focused_input = None;
            view.launch_async_swarm(&goal, cx);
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
        InputTarget::ModelPickerSearch
        | InputTarget::ProviderModelFilter
        | InputTarget::ThreadSearch => {
            view.model_picker_cursor = 0;
            cx.notify();
        }
        InputTarget::ThreadRename => {
            let new_title = view.inputs.get(InputTarget::ThreadRename).trim().to_owned();
            if let Some(tid) = view.renaming_thread_id.take()
                && !new_title.is_empty()
                && let Some(t) = view.orchestrator.threads.iter_mut().find(|t| t.id == tid)
            {
                t.title = new_title.clone();
                view.persist_orchestrator();
                view.status_banner = format!("Renamed thread to '{new_title}'");
            }
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::DrawingLabelEdit => {
            let label = view
                .inputs
                .get(InputTarget::DrawingLabelEdit)
                .trim()
                .to_owned();
            if let Some(did) = view.selected_drawing_id.clone() {
                let opt = (!label.is_empty()).then_some(label);
                let _ = view.engine.set_drawing_label(&did, opt);
                view.flush_storage_async(cx);
                view.status_banner = format!("Updated label on drawing {did}");
            }
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::WatchlistNewName => {
            let name = view
                .inputs
                .get(InputTarget::WatchlistNewName)
                .trim()
                .to_owned();
            if !name.is_empty() {
                view.create_watchlist_named(&name, cx);
                view.inputs.clear(InputTarget::WatchlistNewName);
            }
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::WatchlistRename => {
            let name = view
                .inputs
                .get(InputTarget::WatchlistRename)
                .trim()
                .to_owned();
            if !name.is_empty() {
                view.rename_active_watchlist(&name, cx);
                view.inputs.clear(InputTarget::WatchlistRename);
            }
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::GoToDate => {
            let raw = view.inputs.get(InputTarget::GoToDate).trim().to_owned();
            if raw.is_empty() {
                return;
            }
            let payload = if let Ok(ts_ms) = raw.parse::<i64>() {
                json!({ "timestampMs": ts_ms })
            } else {
                json!({ "date": raw })
            };
            view.active_popover = None;
            view.focused_input = None;
            view.inputs.clear(InputTarget::GoToDate);
            view.dispatch_command("chart:goTo", payload, cx);
        }
        InputTarget::IndicatorPeriod
        | InputTarget::IndicatorFastPeriod
        | InputTarget::IndicatorSlowPeriod
        | InputTarget::IndicatorSignalPeriod
        | InputTarget::IndicatorStdDev => {
            view.apply_indicator_params_from_inputs(cx);
            view.focused_input = None;
            cx.notify();
        }
        InputTarget::OrderLimitPrice
        | InputTarget::OrderStopLoss
        | InputTarget::OrderTakeProfit
        | InputTarget::OrderStopPrice
        | InputTarget::OrderTrailingBps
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

    #[test]
    fn detects_composer_slash_and_mention_autocomplete_tokens() {
        let slash = detect_composer_autocomplete("/sw", 3);
        assert_eq!(
            slash,
            Some((0, 3, ComposerAutocompleteKind::Slash, "sw".to_owned()))
        );
        let mention = detect_composer_autocomplete("analyze @btc", 12);
        assert_eq!(
            mention,
            Some((8, 12, ComposerAutocompleteKind::Mention, "btc".to_owned()))
        );
        let none_after_space = detect_composer_autocomplete("/swarm ", 7);
        assert_eq!(none_after_space, None);
    }

    #[test]
    fn composer_soft_wraps_long_single_paragraph_and_tracks_caret_row_col() {
        let long_prompt = "Analyze BTCUSDT 15m orderflow imbalance across Binance OKX Bybit and summarize liquidity sweeps with stop loss targets";
        let lines = wrap_text_visual_lines(long_prompt, QUANT_COMPOSER_WRAP_COLS);
        assert!(
            lines.len() >= 3,
            "long single-paragraph prompt must wrap across >= 3 visual rows, got {}",
            lines.len()
        );

        // Reconstructing all slices must recover the exact original paragraph with zero dropped bytes.
        let mut rebuilt = String::new();
        for (i, ln) in lines.iter().enumerate() {
            assert!(ln.start_byte <= ln.end_byte);
            assert!(long_prompt.is_char_boundary(ln.start_byte));
            assert!(long_prompt.is_char_boundary(ln.end_byte));
            rebuilt.push_str(long_prompt.get(ln.start_byte..ln.end_byte).unwrap_or(""));
            if i + 1 < lines.len() {
                assert!(!ln.ends_hard, "soft-wrapped intermediate row should have ends_hard=false");
            } else {
                assert!(ln.ends_hard, "final row should have ends_hard=true");
            }
        }
        assert_eq!(rebuilt, long_prompt);

        // Caret at start, soft-wrap boundary, and end
        assert_eq!(caret_visual_line_and_offset(&lines, 0), (0, 0));
        let wrap_boundary = lines.first().map_or(0, |l| l.end_byte);
        assert_eq!(caret_visual_line_and_offset(&lines, wrap_boundary), (1, 0));
        let last_row = lines.len().saturating_sub(1);
        let last_len = lines
            .last()
            .map_or(0, |l| l.end_byte.saturating_sub(l.start_byte));
        assert_eq!(
            caret_visual_line_and_offset(&lines, long_prompt.len()),
            (last_row, last_len)
        );

        // Vertical arrow movement across wrapped visual rows
        let up_from_end =
            visual_move_vertical(long_prompt, long_prompt.len(), QUANT_COMPOSER_WRAP_COLS, -1);
        assert!(up_from_end.is_some());
        let (up_row, _) = caret_visual_line_and_offset(&lines, up_from_end.unwrap_or(0));
        assert_eq!(up_row, last_row.saturating_sub(1));
        assert_eq!(
            visual_move_vertical(long_prompt, 0, QUANT_COMPOSER_WRAP_COLS, -1),
            None
        );

        // Ultra-long unbroken token char-wraps safely without panic or horizontal overflow
        let unbroken = "https://example.com/very-long-unbroken-symbol-token-without-any-spaces-1234567890";
        let broken_lines = wrap_text_visual_lines(unbroken, 16);
        assert!(broken_lines.len() >= 4);
        let mut rebuilt_tok = String::new();
        for ln in &broken_lines {
            rebuilt_tok.push_str(unbroken.get(ln.start_byte..ln.end_byte).unwrap_or(""));
        }
        assert_eq!(rebuilt_tok, unbroken);

        // Explicit Shift+Enter newlines combine cleanly with soft wrapping
        let multi = "First line\nSecond line that is definitely long enough to wrap onto another visual row cleanly";
        let multi_lines = wrap_text_visual_lines(multi, 28);
        assert!(multi_lines.len() >= 4);
        assert!(multi_lines.first().is_some_and(|l| l.ends_hard));
    }

    #[test]
    fn normalizes_global_multi_market_tickers() {
        assert_eq!(normalize_symbol_input("AMD"), Some("NASDAQ:AMD".to_owned()));
        assert_eq!(normalize_symbol_input("PLTR"), Some("NASDAQ:PLTR".to_owned()));
        assert_eq!(normalize_symbol_input("SOLUSDT"), Some("BINANCE:SOLUSDT".to_owned()));
        assert_eq!(normalize_symbol_input("XAUUSD"), Some("COMMODITY:XAUUSD".to_owned()));
        assert_eq!(normalize_symbol_input("EURJPY"), Some("FX:EURJPY".to_owned()));
        assert_eq!(normalize_symbol_input("BBRI.JK"), Some("GLOBAL:BBRI.JK".to_owned()));
        assert_eq!(normalize_symbol_input("SPX"), Some("INDEX:SPX".to_owned()));
        assert_eq!(normalize_symbol_input("US10Y"), Some("BOND:US10Y".to_owned()));
        assert_eq!(normalize_symbol_input("BTCUSDT.P"), Some("BINANCE_PERP:BTCUSDT.P".to_owned()));
    }
}
