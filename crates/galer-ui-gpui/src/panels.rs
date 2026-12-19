//! Right-dock `#quant-widgets` panels (all 9 Vela rail panels), Left `#quant-chat` ACP BYOS column,
//! Bottom Trading/Backtest drawer, and modal/popover overlays.

use crate::GalerWorkstationView;
use crate::chart::{
    EquityPaintData, PriceScaleMode, bar_index_for_x_frac, effective_right_margin_frac,
    format_price, hex_color, paint_equity_curve_with_benchmark, split_base_quote, to_gpui_rgba,
};
use crate::icons::{IconKind, icon, provider_logo};
use crate::input::{
    apply_composer_autocomplete, composer_autocomplete_items, render_borderless_input,
    render_compact_input, render_text_input, submit_input,
};
use crate::motion;
use crate::state::{
    AlertConditionKind, CalendarImpactFilter, ComposerAutocompleteKind, InputTarget, PopoverKind,
    QuantPanelView, ScreenerAssetFilter, ScreenerSortField, StrategyTesterTab, TablesDockTab,
    WatchlistDockTab,
};
use galer_acp::{
    AgentOrchestrator, AgentThread, ApprovalDecision, CalibrationSummary, ChatQuiz,
    PendingApproval, QuantDecisionMeta, ReasoningEffort, RuntimePermissionMode, ThreadStatus,
    ToolCategory, ToolMetricBadge, ToolPreviewTable, TurnToolCall, WorkflowRun, WorkflowRunStatus,
    WorkflowStepStatus, WorkflowTone,
};
use galer_data::{
    MarketSession, classify_instrument_asset_class, default_symbol_directory, is_crypto_instrument,
};
use galer_indicators::{ema, evaluate_slug, rsi};
use galer_router::shadow::{ShadowScorecard, ShadowVariantMetrics};
use galer_theme::{Rgba8, ThemePalette};
use galer_types::{Bar, ColorScheme, InstrumentId, OrderKind};
use galer_workspace::{BottomTab, InspectorTab, OrderBookSubTab, WatchlistFilter};
use gpui::{
    Animation, AnimationExt, AnimationPhase, AnyElement, Bounds, ClipboardItem, Context,
    FontWeight, IntoElement, MouseButton, Pixels, SharedString, SpringAnimation, Window, canvas,
    div, prelude::*, px, relative,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PAPER_STARTING_EQUITY: f64 = 100_000.0;

#[derive(Clone)]
struct GroupedLevel {
    price: f64,
    qty: f64,
    venue: String,
}

struct FilteredBookView {
    venue_label: String,
    asks: Vec<GroupedLevel>,
    bids: Vec<GroupedLevel>,
    mid_price: f64,
    spread_abs: f64,
    spread_bps: f64,
    crossed: bool,
    imbalance: f64,
}

/// Computes `(mid_price, signed_spread_abs, signed_spread_bps, crossed)` from top-of-book
/// quotes without ever using `.abs()` to hide a negative/crossed spread.
pub(crate) fn compute_signed_spread(best_bid: f64, best_ask: f64) -> (f64, f64, f64, bool) {
    let mid_price = (best_bid + best_ask) * 0.5;
    let spread_abs = best_ask - best_bid;
    let crossed = spread_abs < 0.0;
    let spread_bps = if mid_price > 0.0 {
        (spread_abs / mid_price) * 10_000.0
    } else {
        0.0
    };
    (mid_price, spread_abs, spread_bps, crossed)
}

struct PaperAccountMetrics {
    equity: f64,
    realized_pnl: f64,
    unrealized_pnl: f64,
    total_fees: f64,
    open_positions: usize,
}

fn compute_paper_account(view: &GalerWorkstationView) -> PaperAccountMetrics {
    let marks = view.engine.current_mark_prices();
    let sum = view.engine.router.summary(&marks);
    PaperAccountMetrics {
        equity: sum.paper_equity,
        realized_pnl: sum.realized_pnl,
        unrealized_pnl: sum.unrealized_pnl,
        total_fees: sum.total_fees + sum.total_funding,
        open_positions: sum.open_positions,
    }
}

fn format_tick_chip(tick: f64) -> String {
    if tick >= 1.0 && (tick - tick.round()).abs() < 1e-6 {
        format!("{tick:.0}")
    } else if tick >= 0.1 && ((tick * 10.0) - (tick * 10.0).round()).abs() < 1e-6 {
        format!("{tick:.1}")
    } else {
        format!("{tick:.2}")
    }
}

fn format_limit_input(px_val: f64) -> String {
    if px_val >= 10.0 {
        format!("{px_val:.2}")
    } else {
        format!("{px_val:.4}")
    }
}

fn format_qty(qty: f64, price: f64, in_quote: bool) -> String {
    if in_quote {
        let notional = qty * price;
        if notional >= 1_000_000.0 {
            format!("{:.2}M", notional / 1_000_000.0)
        } else if notional >= 1_000.0 {
            format!("{:.1}K", notional / 1_000.0)
        } else {
            format!("{notional:.0}")
        }
    } else if qty >= 100.0 {
        format!("{qty:.2}")
    } else {
        format!("{qty:.4}")
    }
}

fn now_wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn format_compact_usd(val: f64) -> String {
    if !val.is_finite() || val <= 0.0 {
        return "—".to_owned();
    }
    if val >= 1e12 {
        format!("${:.2}T", val / 1e12)
    } else if val >= 1e9 {
        format!("${:.2}B", val / 1e9)
    } else if val >= 1e6 {
        format!("${:.2}M", val / 1e6)
    } else if val >= 1e3 {
        format!("${:.1}K", val / 1e3)
    } else {
        format!("${val:.2}")
    }
}

fn format_compact_num(val: f64) -> String {
    if !val.is_finite() || val <= 0.0 {
        return "—".to_owned();
    }
    if val >= 1e12 {
        format!("{:.2}T", val / 1e12)
    } else if val >= 1e9 {
        format!("{:.2}B", val / 1e9)
    } else if val >= 1e6 {
        format!("{:.2}M", val / 1e6)
    } else if val >= 1e3 {
        format!("{:.1}K", val / 1e3)
    } else {
        format!("{val:.1}")
    }
}

fn session_badge_colors(session: MarketSession, pal: ThemePalette) -> (Rgba8, Rgba8) {
    match session {
        MarketSession::Crypto24x7 | MarketSession::Regular => {
            (Rgba8::rgba(52, 211, 153, 24), t3_soft_emerald(pal))
        }
        MarketSession::PreMarket => (Rgba8::rgba(234, 179, 8, 28), t3_soft_amber(pal)),
        MarketSession::PostMarket => (Rgba8::rgba(59, 130, 246, 28), t3_calm_blue(pal)),
        MarketSession::Closed => (pal.surface_elev, pal.fg_muted),
    }
}

fn tick_flash_bg(base: Rgba8, tick_dir: i8, updated_at_ms: i64, now_ms: i64, pal: ThemePalette) -> Rgba8 {
    let recent = updated_at_ms > 0 && now_ms.saturating_sub(updated_at_ms) <= 1_500;
    if !recent || tick_dir == 0 {
        return base;
    }
    if tick_dir > 0 {
        motion::lerp_rgba8(base, pal.up, 0.14)
    } else {
        motion::lerp_rgba8(base, pal.down, 0.14)
    }
}

/// Deterministic canonical priority when deduplicating multi-venue Screener aliases
/// (e.g. `BINANCE:BTCUSDT` vs `BYBIT:BTCUSDT` vs `OKX:BTCUSDT`): prefers hydrated live quotes,
/// then primary exchange (`BINANCE` / `NASDAQ` / `NYSE` / `FX` / `INDEX` / `COMMODITY` / `BOND`),
/// then freshest timestamp.
fn screener_venue_priority(inst: &InstrumentId, has_quote: bool, updated_at_ms: i64) -> (u8, u8, i64) {
    let exch_rank = match inst.exchange_part().unwrap_or("") {
        "BINANCE" => 6,
        "NASDAQ" | "NYSE" | "FX" | "INDEX" | "COMMODITY" | "BOND" => 5,
        "COINBASE" => 4,
        "BYBIT" => 3,
        "OKX" => 2,
        "KRAKEN" => 1,
        _ => 0,
    };
    (u8::from(has_quote), exch_rank, updated_at_ms)
}

fn compute_rsi_ema_signal(bars: &[Bar]) -> (Option<f64>, Option<f64>, Option<f64>, &'static str, f32) {
    let rsi_vals = rsi(bars, 14);
    let ema20_vals = ema(bars, 20);
    let ema50_vals = ema(bars, 50);

    let last_rsi = rsi_vals.last().copied().flatten();
    let last_e20 = ema20_vals.last().copied().flatten();
    let last_e50 = ema50_vals.last().copied().flatten();
    let last_close = bars.last().map(|b| b.close);

    let mut score = 0.0_f32;
    if let Some(r) = last_rsi {
        if r >= 60.0 {
            score += 0.35;
        } else if r <= 40.0 {
            score -= 0.35;
        }
    }
    if let (Some(e20), Some(e50)) = (last_e20, last_e50) {
        if e20 > e50 {
            score += 0.4;
        } else if e20 < e50 {
            score -= 0.4;
        }
    }
    if let (Some(c), Some(e20)) = (last_close, last_e20) {
        if c > e20 {
            score += 0.25;
        } else if c < e20 {
            score -= 0.25;
        }
    }

    let label = if score >= 0.65 {
        "Strong Buy"
    } else if score >= 0.2 {
        "Buy"
    } else if score <= -0.65 {
        "Strong Sell"
    } else if score <= -0.2 {
        "Sell"
    } else {
        "Neutral"
    };
    let norm = ((score + 1.0) * 0.5).clamp(0.05, 0.95);
    (last_rsi, last_e20, last_e50, label, norm)
}

fn toggle_popover(this: &mut GalerWorkstationView, target: PopoverKind, cx: &mut Context<GalerWorkstationView>) {
    if this.active_popover.as_ref() == Some(&target) {
        this.active_popover = None;
    } else {
        this.active_popover = Some(target);
    }
    cx.notify();
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn t3_hairline(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgba(255, 255, 255, 16)
    } else {
        pal.border
    }
}

fn t3_soft_emerald(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgb(52, 211, 153)
    } else {
        pal.up_text
    }
}

fn t3_soft_amber(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgb(234, 179, 8)
    } else {
        pal.warning
    }
}

fn t3_soft_rose(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgb(248, 113, 113)
    } else {
        pal.down_text
    }
}

fn t3_calm_blue(pal: ThemePalette) -> Rgba8 {
    if pal.scheme == ColorScheme::Dark {
        Rgba8::rgb(59, 130, 246)
    } else {
        pal.accent
    }
}

fn short_thread_label(thread: &AgentThread) -> String {
    match thread.role.as_str() {
        "Coordinator" => "Coordinator".to_owned(),
        "Quant Research" => "Quant Research".to_owned(),
        "Macro & Liquidity" => "Macro & Liquidity".to_owned(),
        "Bull vs Bear · Devil's Advocate" => "Bull vs Bear".to_owned(),
        "Structure Scanner" => "Structure".to_owned(),
        "NBBO Liquidity Analyst" => "Liquidity".to_owned(),
        "Risk & Sizing Guard" => "Risk & Sizing".to_owned(),
        other if !other.is_empty() => truncate_chars(other, 18),
        _ => truncate_chars(&thread.title, 18),
    }
}

fn short_provider_name(provider_id: &str) -> &str {
    match galer_acp::provider_driver_family(provider_id) {
        "antigravity" => "antigravity",
        "claude-code" => "claude",
        "codex" => "codex",
        "gemini-cli" => "gemini",
        "opencode" => "opencode",
        other => other,
    }
}

fn effort_display_label(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Minimal => "Minimal",
        ReasoningEffort::Low => "Low",
        ReasoningEffort::Medium => "Medium",
        ReasoningEffort::High => "High",
        ReasoningEffort::XHigh => "Extra High",
        ReasoningEffort::Max => "Max",
        ReasoningEffort::Ultrathink => "Ultrathink",
    }
}

fn render_effort_indicator(effort: ReasoningEffort, pal: ThemePalette) -> AnyElement {
    let (lit_count, lit_col) = match effort {
        ReasoningEffort::Max => {
            return div()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_gpui_rgba(t3_soft_amber(pal)))
                .child("Max")
                .into_any_element();
        }
        ReasoningEffort::Ultrathink => {
            return div()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgba(t3_calm_blue(pal)))
                .child("Ultra")
                .into_any_element();
        }
        ReasoningEffort::Minimal => (1_usize, pal.fg_muted),
        ReasoningEffort::Low => (1_usize, pal.fg),
        ReasoningEffort::Medium => (2_usize, pal.fg),
        ReasoningEffort::High => (3_usize, pal.fg),
        ReasoningEffort::XHigh => (4_usize, t3_calm_blue(pal)),
    };
    let mut bars = div().flex().items_end().gap(px(1.5)).h(px(11.0));
    for (idx, bar_h) in [4.0_f32, 6.2, 8.4, 10.6].into_iter().enumerate() {
        let col = if idx < lit_count {
            lit_col
        } else {
            pal.border_strong
        };
        bars = bars.child(
            div()
                .w(px(2.0))
                .h(px(bar_h))
                .rounded(px(1.0))
                .bg(to_gpui_rgba(col)),
        );
    }
    bars.into_any_element()
}

fn format_worked_duration(elapsed_ms: u64) -> String {
    if elapsed_ms == 0 {
        "Worked ›".to_owned()
    } else if elapsed_ms < 1_000 {
        format!("Worked for {elapsed_ms}ms ›")
    } else if elapsed_ms < 60_000 {
        let secs = elapsed_ms / 1_000;
        let tenths = (elapsed_ms % 1_000) / 100;
        if tenths == 0 {
            format!("Worked for {secs}s ›")
        } else {
            format!("Worked for {secs}.{tenths}s ›")
        }
    } else {
        let mins = elapsed_ms / 60_000;
        let secs = (elapsed_ms % 60_000) / 1_000;
        format!("Worked for {mins}m {secs}s ›")
    }
}

fn thread_status_dot_color(
    status: ThreadStatus,
    has_approval: bool,
    pal: ThemePalette,
) -> Rgba8 {
    if has_approval || status == ThreadStatus::NeedsApproval {
        t3_soft_amber(pal)
    } else {
        match status {
            ThreadStatus::Completed => t3_soft_emerald(pal),
            ThreadStatus::Working => t3_calm_blue(pal),
            ThreadStatus::NeedsApproval | ThreadStatus::Paused => t3_soft_amber(pal),
            ThreadStatus::Idle => pal.fg_muted,
        }
    }
}

fn tool_status_dot_color(tc: &TurnToolCall, pal: ThemePalette) -> Rgba8 {
    if tc.error.is_some()
        || matches!(
            tc.status.as_str(),
            "failed" | "error" | "denied" | "declined" | "rejected"
        )
    {
        t3_soft_rose(pal)
    } else if matches!(tc.status.as_str(), "completed" | "ok" | "done" | "success") {
        t3_soft_emerald(pal)
    } else {
        t3_soft_amber(pal)
    }
}

fn metric_badge_colors(tone: &str, pal: ThemePalette) -> (Rgba8, Rgba8) {
    let is_dark = pal.scheme == ColorScheme::Dark;
    match tone {
        "positive" => (
            if is_dark {
                Rgba8::rgba(52, 211, 153, 24)
            } else {
                Rgba8::rgba(22, 163, 74, 22)
            },
            t3_soft_emerald(pal),
        ),
        "negative" => (
            if is_dark {
                Rgba8::rgba(248, 113, 113, 24)
            } else {
                Rgba8::rgba(220, 38, 38, 22)
            },
            t3_soft_rose(pal),
        ),
        "warn" => (
            if is_dark {
                Rgba8::rgba(234, 179, 8, 24)
            } else {
                Rgba8::rgba(202, 138, 4, 22)
            },
            t3_soft_amber(pal),
        ),
        "accent" => (
            if is_dark {
                Rgba8::rgba(59, 130, 246, 26)
            } else {
                Rgba8::rgba(37, 99, 235, 22)
            },
            t3_calm_blue(pal),
        ),
        _ => (pal.surface_elev, pal.fg_muted),
    }
}

fn tool_category_colors(category: ToolCategory, pal: ThemePalette) -> (Rgba8, Rgba8) {
    let is_dark = pal.scheme == ColorScheme::Dark;
    match category {
        ToolCategory::Snapshot => (
            if is_dark {
                Rgba8::rgba(59, 130, 246, 28)
            } else {
                Rgba8::rgba(37, 99, 235, 22)
            },
            t3_calm_blue(pal),
        ),
        ToolCategory::Charting | ToolCategory::Indicator => (
            if is_dark {
                Rgba8::rgba(52, 211, 153, 22)
            } else {
                Rgba8::rgba(22, 163, 74, 20)
            },
            t3_soft_emerald(pal),
        ),
        ToolCategory::Execution | ToolCategory::Alert => (
            if is_dark {
                Rgba8::rgba(234, 179, 8, 22)
            } else {
                Rgba8::rgba(202, 138, 4, 20)
            },
            t3_soft_amber(pal),
        ),
        ToolCategory::MarketData
        | ToolCategory::Compute
        | ToolCategory::PineScript
        | ToolCategory::Agent
        | ToolCategory::Control => (pal.surface_elev, pal.fg_muted),
    }
}

fn render_metric_pill(metric: &ToolMetricBadge, pal: ThemePalette) -> AnyElement {
    let (bg, fg) = metric_badge_colors(&metric.tone, pal);
    div()
        .px(px(5.5))
        .py(px(2.5))
        .rounded(px(4.0))
        .bg(to_gpui_rgba(bg))
        .font_family(crate::MONO_FONT)
        .text_size(px(9.5))
        .line_height(px(13.0))
        .text_color(to_gpui_rgba(fg))
        .whitespace_nowrap()
        .child(format!("{}: {}", metric.label, truncate_chars(&metric.value, 14)))
        .into_any_element()
}

fn t3_shimmer_colors(pal: ThemePalette) -> (Rgba8, Rgba8) {
    if pal.scheme == ColorScheme::Dark {
        (
            Rgba8::rgba(255, 255, 255, 16),
            Rgba8::rgba(147, 197, 253, 180),
        )
    } else {
        (
            Rgba8::rgba(15, 23, 42, 18),
            Rgba8::rgba(59, 130, 246, 155),
        )
    }
}

fn render_tool_preview_table(table: &ToolPreviewTable, pal: ThemePalette) -> AnyElement {
    let hairline = t3_hairline(pal);
    let mut wrap = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .w_full()
        .rounded(px(5.0))
        .bg(to_gpui_rgba(pal.bg))
        .border_1()
        .border_color(to_gpui_rgba(hairline))
        .px(px(6.0))
        .py(px(5.0));

    if !table.columns.is_empty() {
        let mut hdr = div()
            .flex()
            .items_center()
            .w_full()
            .gap(px(6.0))
            .pb(px(3.0))
            .border_b_1()
            .border_color(to_gpui_rgba(hairline));
        for (col_idx, col_name) in table.columns.iter().enumerate() {
            let right_align = table.right_align_cols.contains(&col_idx);
            let mut cell = div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(crate::MONO_FONT)
                .text_size(px(9.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgba(pal.fg_muted));
            if right_align {
                cell = cell.flex().justify_end();
            }
            hdr = hdr.child(cell.child(truncate_chars(col_name, 14)));
        }
        wrap = wrap.child(hdr);
    }

    for row in table.rows.iter().take(6) {
        let mut row_el = div()
            .flex()
            .items_center()
            .w_full()
            .gap(px(6.0))
            .py(px(1.5));
        for (col_idx, val) in row.iter().enumerate() {
            let right_align = table.right_align_cols.contains(&col_idx);
            let mut cell = div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(crate::MONO_FONT)
                .text_size(px(9.5))
                .text_color(to_gpui_rgba(if col_idx == 0 {
                    pal.fg
                } else {
                    pal.fg_soft
                }));
            if right_align {
                cell = cell.flex().justify_end();
            }
            row_el = row_el.child(cell.child(truncate_chars(val, 18)));
        }
        wrap = wrap.child(row_el);
    }

    let hidden_rows = table
        .more_rows
        .unwrap_or_else(|| table.rows.len().saturating_sub(6));
    if hidden_rows > 0 {
        wrap = wrap.child(
            div()
                .pt(px(2.0))
                .font_family(crate::MONO_FONT)
                .text_size(px(9.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(format!("+{hidden_rows} more rows")),
        );
    }

    wrap.into_any_element()
}

fn render_tool_call_card(
    tc: &TurnToolCall,
    tc_key: String,
    expanded: bool,
    pal: ThemePalette,
    cx: &mut Context<GalerWorkstationView>,
) -> AnyElement {
    let left_label = if tc.title.is_empty() {
        tc.command_id.clone()
    } else {
        tc.title.clone()
    };
    let (cat_bg, cat_fg) = tool_category_colors(tc.category, pal);
    let dot_col = tool_status_dot_color(tc, pal);
    let is_live_tool = tc.status == "running" || tc.status == "pending";
    let toggle_key = tc_key.clone();

    let mut left_cluster = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .flex_shrink_0()
                .w(px(8.0))
                .text_size(px(11.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(if expanded { "⌄" } else { "›" }),
        )
        .child(
            div()
                .flex_shrink_0()
                .px(px(4.5))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(cat_bg))
                .text_size(px(9.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_gpui_rgba(cat_fg))
                .whitespace_nowrap()
                .child(tc.category.label()),
        )
        .child(
            div()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(11.0))
                .text_color(to_gpui_rgba(if expanded { pal.fg_bright } else { pal.fg_soft }))
                .child(left_label),
        );

    if let Some(ref ev_id) = tc.evidence_id
        && !ev_id.is_empty()
    {
        let ev_tag = if ev_id.starts_with('[') {
            ev_id.clone()
        } else {
            format!("[{ev_id}]")
        };
        left_cluster = left_cluster.child(
            div()
                .flex_shrink_0()
                .px(px(3.5))
                .py(px(0.5))
                .rounded(px(3.5))
                .bg(to_gpui_rgba(pal.surface_elev))
                .font_family(crate::MONO_FONT)
                .text_size(px(9.0))
                .text_color(to_gpui_rgba(t3_calm_blue(pal)))
                .whitespace_nowrap()
                .child(ev_tag),
        );
    }

    let mut right_cluster = div().flex().items_center().gap(px(5.0)).flex_shrink_0();
    if tc.elapsed_ms > 0 {
        right_cluster = right_cluster.child(
            div()
                .font_family(crate::MONO_FONT)
                .text_size(px(9.5))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .whitespace_nowrap()
                .child(format!("{}ms", tc.elapsed_ms)),
        );
    }
    if is_live_tool {
        right_cluster = right_cluster.child(motion::pulsing_dot(
            SharedString::from(format!("quant-tc-dot-{tc_key}")),
            5.5,
            dot_col,
        ));
    } else {
        right_cluster = right_cluster.child(
            div()
                .w(px(5.5))
                .h(px(5.5))
                .flex_shrink_0()
                .rounded(px(99.0))
                .bg(to_gpui_rgba(dot_col)),
        );
    }

    let hdr_base_bg = if expanded { pal.surface_elev } else { pal.bg };
    let mut header = motion::tactile_active(
        div()
            .id(SharedString::from(format!("quant-tc-hdr-{tc_key}")))
            .flex()
            .flex_col()
            .gap(px(3.5))
            .w_full()
            .px(px(5.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(to_gpui_rgba(hdr_base_bg))
            .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if !this.expanded_tool_calls.remove(&toggle_key) {
                        this.expanded_tool_calls.insert(toggle_key.clone());
                    }
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .w_full()
                    .child(left_cluster)
                    .child(right_cluster),
            ),
        motion::active_tint(hdr_base_bg, pal),
    );

    if !tc.key_metrics.is_empty() {
        let mut metrics_row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(4.0))
            .pl(px(13.0));
        for metric in tc.key_metrics.iter().take(2) {
            metrics_row = metrics_row.child(render_metric_pill(metric, pal));
        }
        header = header.child(metrics_row);
    }

    if is_live_tool {
        let (shimmer_base, shimmer_hi) = t3_shimmer_colors(pal);
        header = header.child(
            div().pl(px(13.0)).pt(px(2.0)).child(motion::shimmer_text_bar(
                SharedString::from(format!("quant-tc-shimmer-{tc_key}")),
                0.0,
                2.5,
                shimmer_base,
                shimmer_hi,
            )),
        );
    }

    let mut card = div().flex().flex_col().gap(px(4.0)).w_full().child(header);

    if expanded {
        let mut detail_box = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .p(px(8.0))
            .rounded(px(7.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_1()
            .border_color(to_gpui_rgba(pal.border_faint));

        let mut has_body = false;

        if let Some(ref snap) = tc.snapshot
            && snap.rendered
            && std::path::Path::new(&snap.path).exists()
        {
            let chk_short: String = snap.fnv1a_checksum.chars().take(8).collect();
            let caption = format!(
                "{} · {} · {} drawings · {} indicators · #{}",
                snap.symbol, snap.timeframe, snap.drawings_count, snap.indicators_count, chk_short
            );
            detail_box = detail_box.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .w_full()
                    .child(
                        gpui::img(std::path::PathBuf::from(&snap.path))
                            .w_full()
                            .h(px(148.0))
                            .rounded(px(6.0))
                            .object_fit(gpui::ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(caption),
                    ),
            );
            has_body = true;
        }

        if tc.key_metrics.len() > 2 {
            let mut extra_metrics = div().flex().items_center().flex_wrap().gap(px(4.0));
            for metric in tc.key_metrics.iter().skip(2) {
                extra_metrics = extra_metrics.child(render_metric_pill(metric, pal));
            }
            detail_box = detail_box.child(extra_metrics);
            has_body = true;
        }

        if let Some(ref table) = tc.preview {
            detail_box = detail_box.child(render_tool_preview_table(table, pal));
            has_body = true;
        }

        if !tc.args_json.is_null()
            && tc.args_json != json!({})
            && let Ok(args_str) = serde_json::to_string(&tc.args_json)
        {
            detail_box = detail_box.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Args"),
                    )
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(truncate_chars(&args_str, 180)),
                    ),
            );
            has_body = true;
        }

        if !tc.output_json.is_null()
            && tc.preview.is_none()
            && tc.snapshot.is_none()
            && let Ok(out_str) = serde_json::to_string(&tc.output_json)
        {
            detail_box = detail_box.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Output"),
                    )
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(truncate_chars(&out_str, 220)),
                    ),
            );
            has_body = true;
        }

        if let Some(ref err) = tc.error {
            detail_box = detail_box.child(
                div()
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(t3_soft_rose(pal)))
                    .child(err.clone()),
            );
            has_body = true;
        }

        if !has_body && !tc.detail.is_empty() {
            detail_box = detail_box.child(
                div()
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .child(tc.detail.clone()),
            );
        }

        card = card.child(motion::animate_enter_y(
            SharedString::from(format!("quant-tc-body-{tc_key}")),
            4.0,
            motion::DUR_FAST,
            detail_box,
        ));
    }

    card.into_any_element()
}

/// Formats the primary calibrated walk-forward probability & expectancy summary line from
/// [`QuantDecisionMeta`] (e.g. `"P(TP) 46% [LB 37%, n=34] · EV +0.31R · WFE 68%"`).
pub(crate) fn format_calibrated_edge_line(meta: &QuantDecisionMeta) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(p_tp) = meta.p_tp_pct.filter(|v| v.is_finite()) {
        let mut p_seg = format!("P(TP) {p_tp:.0}%");
        let lb_opt = meta.p_tp_lower_90_pct.filter(|v| v.is_finite());
        let neff_opt = meta.effective_n.filter(|v| v.is_finite() && *v > 0.0);
        match (lb_opt, neff_opt) {
            (Some(lb), Some(neff)) => {
                p_seg.push_str(&format!(" [LB {lb:.0}%, n={neff:.0}]"));
            }
            (Some(lb), None) => {
                p_seg.push_str(&format!(" [LB {lb:.0}%]"));
            }
            (None, Some(neff)) => {
                p_seg.push_str(&format!(" [n={neff:.0}]"));
            }
            (None, None) => {}
        }
        parts.push(p_seg);
    }
    if let Some(ev) = meta.ev_r.filter(|v| v.is_finite()) {
        parts.push(format!("EV {ev:+.2}R"));
    }
    if let Some(wfe) = meta.wfe_pct.filter(|v| v.is_finite()) {
        parts.push(format!("WFE {wfe:.0}%"));
    }
    if let Some(r_mult) = meta.r_multiple.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("R:R {r_mult:.2}R"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

/// Formats the scaled-exit execution plan line (`Entry · SL · TP1 / BE / TP2 · TTL`).
pub(crate) fn format_scaled_plan_line(meta: &QuantDecisionMeta) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(entry) = meta.entry_price.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("Entry {}", format_price(entry)));
    }
    if let Some(sl) = meta.stop_loss.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("SL {}", format_price(sl)));
    }
    let mut targets: Vec<String> = Vec::new();
    if let Some(tp1) = meta.tp1_price.filter(|v| v.is_finite() && *v > 0.0) {
        targets.push(format!("TP1 {}", format_price(tp1)));
    }
    if let Some(be) = meta.be_ratchet_price.filter(|v| v.is_finite() && *v > 0.0) {
        targets.push(format!("BE {}", format_price(be)));
    }
    if let Some(tp2) = meta.tp2_price.filter(|v| v.is_finite() && *v > 0.0) {
        targets.push(format!("TP2 {}", format_price(tp2)));
    }
    if !targets.is_empty() {
        parts.push(targets.join(" / "));
    }
    if let Some(bars) = meta.max_hold_bars.filter(|b| *b > 0) {
        parts.push(format!("Max {bars}b"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

/// Strips a redundant leading `"HTF:"` / `"HTF "` prefix before formatting the HTF pill.
pub(crate) fn format_htf_alignment_pill(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let body = if trimmed.get(..4).is_some_and(|p| {
        p.eq_ignore_ascii_case("htf:") || p.eq_ignore_ascii_case("htf ")
    }) {
        trimmed.get(4..).unwrap_or(trimmed).trim()
    } else {
        trimmed
    };
    if body.is_empty() {
        None
    } else {
        Some(format!("HTF: {body}"))
    }
}

/// Maps raw `entry_kind` token to a crisp human-readable badge `(label, accent_color)`.
pub(crate) fn entry_kind_badge(entry_kind: &str, pal: ThemePalette) -> (&'static str, Rgba8) {
    let trimmed = entry_kind.trim();
    if trimmed.eq_ignore_ascii_case("PULLBACK_LIMIT") {
        ("Pullback Limit", t3_soft_emerald(pal))
    } else if trimmed.eq_ignore_ascii_case("STOP_LIMIT") {
        ("Stop-Limit", t3_calm_blue(pal))
    } else if trimmed.eq_ignore_ascii_case("MARKET") {
        ("Market", t3_soft_amber(pal))
    } else {
        ("WAIT", t3_soft_amber(pal))
    }
}

/// Renders a compact, reusable calibrated metrics + Regime/HTF/Entry + TP1/BE/TP2 + Blackout/Abstention
/// strip for Quant Chat AI Pick cards and Workflows Inbox decision cards.
pub(crate) fn render_quant_decision_meta_block(
    meta: &QuantDecisionMeta,
    pal: ThemePalette,
) -> AnyElement {
    let emerald = t3_soft_emerald(pal);
    let rose = t3_soft_rose(pal);
    let amber = t3_soft_amber(pal);
    let blue = t3_calm_blue(pal);
    let hairline = t3_hairline(pal);

    let make_pill = |label: String, fg: Rgba8, alpha: u8| {
        div()
            .px(px(5.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(to_gpui_rgba(Rgba8::rgba(fg.r, fg.g, fg.b, alpha)))
            .border_1()
            .border_color(to_gpui_rgba(Rgba8::rgba(fg.r, fg.g, fg.b, 64)))
            .text_size(px(9.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(to_gpui_rgba(fg))
            .child(label)
    };

    let mut block = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(7.0))
        .rounded(px(6.0))
        .bg(to_gpui_rgba(pal.bg))
        .border_1()
        .border_color(to_gpui_rgba(hairline));

    // Line 1: Calibrated walk-forward probability + EV_R + WFE
    if let Some(edge_line) = format_calibrated_edge_line(meta) {
        let ev_col = if !meta.gate_passed {
            amber
        } else if meta.ev_r.is_some_and(|v| v > 0.0) {
            emerald
        } else {
            rose
        };
        let gate_lbl = if meta.is_synthetic {
            "SYNTHETIC"
        } else if meta.gate_passed {
            "GATE PASS"
        } else {
            "WAIT GATE"
        };
        let gate_col = if meta.is_synthetic {
            rose
        } else if meta.gate_passed {
            emerald
        } else {
            amber
        };
        block = block.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .font_family(crate::MONO_FONT)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(ev_col))
                        .child(edge_line),
                )
                .child(make_pill(gate_lbl.to_owned(), gate_col, 24)),
        );
    }

    // Line 2: Regime + HTF Alignment + Entry Kind badges
    let mut badges = div().flex().items_center().flex_wrap().gap(px(4.0));
    let mut has_badge = false;
    if !meta.regime.trim().is_empty() {
        let r_up = meta.regime.to_ascii_uppercase();
        let r_col = if r_up.contains("TREND_UP") || r_up.contains("BULL") {
            emerald
        } else if r_up.contains("TREND_DOWN") || r_up.contains("BEAR") || r_up.contains("CHOP") {
            rose
        } else if r_up.contains("SQUEEZE") || r_up.contains("EXHAUST") {
            amber
        } else {
            blue
        };
        badges = badges.child(make_pill(format!("Regime: {}", meta.regime.trim()), r_col, 22));
        has_badge = true;
    }
    if let Some(htf_label) = format_htf_alignment_pill(&meta.htf_alignment) {
        let h_up = meta.htf_alignment.to_ascii_uppercase();
        let h_col = if h_up.contains("ALIGNED") || h_up.contains("BULL") || h_up.contains("CONF") {
            emerald
        } else if h_up.contains("COUNTER") || h_up.contains("BEAR") || h_up.contains("BLOCK") {
            rose
        } else {
            blue
        };
        badges = badges.child(make_pill(htf_label, h_col, 22));
        has_badge = true;
    }
    if !meta.entry_kind.trim().is_empty() {
        let (ek_lbl, ek_col) = entry_kind_badge(&meta.entry_kind, pal);
        badges = badges.child(make_pill(ek_lbl.to_owned(), ek_col, 24));
        has_badge = true;
    }
    if has_badge {
        block = block.child(badges);
    }

    // Line 3: Scaled Entry / SL / TP1 / BE / TP2 plan
    if let Some(plan_line) = format_scaled_plan_line(meta) {
        block = block.child(
            div()
                .font_family(crate::MONO_FONT)
                .text_size(px(9.5))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .child(plan_line),
        );
    }

    // Line 4: Event Blackout + Abstention Reason pills
    if meta.calendar_blackout.is_some() || !meta.abstention_reasons.is_empty() {
        let mut pills = div().flex().items_center().flex_wrap().gap(px(4.0));
        if let Some(ref blk) = meta.calendar_blackout
            && !blk.trim().is_empty()
        {
            pills = pills.child(make_pill(format!("BLACKOUT: {}", blk.trim()), rose, 32));
        }
        for reason in meta.abstention_reasons.iter().take(4) {
            if !reason.trim().is_empty() {
                pills = pills.child(make_pill(reason.trim().to_owned(), amber, 24));
            }
        }
        block = block.child(pills);
    }

    block.into_any_element()
}

/// Renders one side-by-side paired A/B Shadow forward-test variant card inside `Live Scorecard`.
fn render_shadow_variant_card(
    title: &str,
    subtitle: &str,
    accent: Rgba8,
    m: &ShadowVariantMetrics,
    pal: ThemePalette,
) -> AnyElement {
    let emerald = t3_soft_emerald(pal);
    let rose = t3_soft_rose(pal);
    let amber = t3_soft_amber(pal);

    let ev_col = if m.n_closed == 0 {
        pal.fg_muted
    } else if m.net_expectancy_r >= 0.0 {
        emerald
    } else {
        rose
    };
    let wr_text = if m.n_closed > 0 {
        format!(
            "{:.1}% [{:.0}–{:.0}%]",
            m.win_rate_pct, m.wilson_lb_pct, m.wilson_ub_pct
        )
    } else {
        "—".to_owned()
    };
    let pf_text = m
        .profit_factor
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".to_owned(), |v| format!("{v:.2}"));
    let fill_text = if m.n_signals > 0 {
        format!("{:.0}% ({}/{})", m.fill_rate_pct, m.n_filled, m.n_signals)
    } else {
        "—".to_owned()
    };

    let stat_rows: [(&str, String, Rgba8); 8] = [
        (
            "Signals / Closed",
            format!("{} sig · {} cl · {} open", m.n_signals, m.n_closed, m.n_open),
            pal.fg_bright,
        ),
        ("Fill %", fill_text, pal.fg_bright),
        ("Win Rate (95% CI)", wr_text, pal.fg_bright),
        ("Net EV_R", format!("{:+.2}R", m.net_expectancy_r), ev_col),
        ("Profit Factor", pf_text, pal.fg_bright),
        (
            "MFE Capture %",
            format!("{:.1}%", m.mfe_capture_pct),
            if m.mfe_capture_pct >= 50.0 { emerald } else { pal.fg_soft },
        ),
        (
            "Winner MAE p90",
            format!("{:.2}R", m.winner_mae_p90_r),
            amber,
        ),
        (
            "Friction Tax R",
            format!("{:.3}R", m.avg_friction_r),
            if m.avg_friction_r > 0.15 { rose } else { pal.fg_soft },
        ),
    ];

    let mut card = div()
        .flex_1()
        .min_w(px(235.0))
        .p(px(8.0))
        .rounded(px(6.0))
        .bg(to_gpui_rgba(pal.surface_elev))
        .border_1()
        .border_color(to_gpui_rgba(pal.border_faint))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .pb(px(3.0))
                .border_b_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded(px(99.0))
                                .flex_shrink_0()
                                .bg(to_gpui_rgba(accent)),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(title.to_owned()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(9.0))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(subtitle.to_owned()),
                ),
        );

    for (lbl, val, col) in stat_rows {
        card = card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(9.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(lbl),
                )
                .child(
                    div()
                        .font_family(crate::MONO_FONT)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(col))
                        .child(val),
                ),
        );
    }

    card.into_any_element()
}

/// Renders the `Live Scorecard` sub-tab inside the Bottom Strategy Drawer:
/// - Paired A/B Live Shadow Comparison (`Pullback Limit + Scaled Exit` vs `Market-Chase + Fixed TP Baseline`)
/// - Calibration & Reliability Health (`Brier Score`, `BSS`, `ECE`, `Settled Decisions`, and
///   reliability bins using `motion::spring_progress_fill`).
fn render_live_scorecard_panel(
    scorecard: &ShadowScorecard,
    cal: &CalibrationSummary,
    pal: ThemePalette,
) -> AnyElement {
    let emerald = t3_soft_emerald(pal);
    let rose = t3_soft_rose(pal);
    let amber = t3_soft_amber(pal);
    let blue = t3_calm_blue(pal);

    let brier_txt = cal
        .brier_score
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".to_owned(), |v| format!("{v:.3}"));
    let bss_txt = cal
        .brier_skill_score
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".to_owned(), |v| format!("{v:+.3}"));
    let bss_col = match cal.brier_skill_score.filter(|v| v.is_finite()) {
        Some(v) if v > 0.0 => emerald,
        Some(v) if v < 0.0 => rose,
        _ => pal.fg_muted,
    };
    let ece_txt = cal
        .ece
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".to_owned(), |v| format!("{:.1}%", v * 100.0));
    let platt_txt = if cal.platt_active {
        format!(
            "Platt ({:.2}, {:.2})",
            cal.platt_a.unwrap_or(1.0),
            cal.platt_b.unwrap_or(0.0)
        )
    } else {
        "Prior (<30)".to_owned()
    };

    let mut cal_card = div()
        .w(px(300.0))
        .flex_shrink_0()
        .p(px(8.0))
        .rounded(px(6.0))
        .bg(to_gpui_rgba(pal.surface_elev))
        .border_1()
        .border_color(to_gpui_rgba(pal.border_faint))
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .pb(px(3.0))
                .border_b_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child("Calibration & Reliability"),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(9.0))
                        .text_color(to_gpui_rgba(if cal.platt_active { emerald } else { pal.fg_muted }))
                        .child(platt_txt),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(8.5))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("Brier"),
                        )
                        .child(
                            div()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(brier_txt),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(8.5))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("BSS"),
                        )
                        .child(
                            div()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(bss_col))
                                .child(bss_txt),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(8.5))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("ECE"),
                        )
                        .child(
                            div()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(ece_txt),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(8.5))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("Settled"),
                        )
                        .child(
                            div()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(format!("{}", cal.settled_count)),
                        ),
                ),
        );

    let mut bins_col = div().flex().flex_col().gap(px(3.0));
    if cal.reliability_bins.is_empty() {
        bins_col = bins_col.child(
            div()
                .text_size(px(9.5))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child("Reliability bins populate automatically as live bar-path decisions settle."),
        );
    } else {
        for (b_idx, bin) in cal.reliability_bins.iter().take(5).enumerate() {
            let obs_frac = (bin.observed_rate as f32).clamp(0.0, 1.0);
            let gap = (bin.observed_rate - bin.predicted_mean).abs();
            let fill_col = if bin.count == 0 {
                pal.border_strong
            } else if gap <= 0.08 {
                emerald
            } else if gap <= 0.16 {
                amber
            } else {
                rose
            };
            bins_col = bins_col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .w(px(36.0))
                            .flex_shrink_0()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(format!("p{:.0}%", bin.bin_center * 100.0)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.0))
                            .rounded(px(99.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .overflow_hidden()
                            .child(motion::spring_progress_fill(
                                SharedString::from(format!("cal-rel-bin-{b_idx}")),
                                obs_frac,
                                6.0,
                                fill_col,
                            )),
                    )
                    .child(
                        div()
                            .w(px(74.0))
                            .flex_shrink_0()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(format!(
                                "{:.0}% (n={})",
                                bin.observed_rate * 100.0,
                                bin.count
                            )),
                    ),
            );
        }
    }
    cal_card = cal_card.child(bins_col);

    let ab_delta_col = if scorecard.ev_delta_r >= 0.0 {
        emerald
    } else {
        rose
    };
    let delta_strip = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(5.0))
        .bg(to_gpui_rgba(pal.surface_elev))
        .border_1()
        .border_color(to_gpui_rgba(pal.border_faint))
        .child(
            div()
                .text_size(px(9.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_gpui_rgba(pal.fg_soft))
                .child("Paired A/B Execution Edge (A vs B on Live WS Ticks)"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .font_family(crate::MONO_FONT)
                .text_size(px(9.5))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(ab_delta_col))
                        .child(format!("ΔEV {:+.2}R", scorecard.ev_delta_r)),
                )
                .child(
                    div()
                        .text_color(to_gpui_rgba(emerald))
                        .child(format!("Friction Saved {:+.3}R", scorecard.friction_saved_r)),
                )
                .child(
                    div()
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(format!("Regimes: {}", scorecard.by_regime.len())),
                ),
        );

    div()
        .id("bt-live-scorecard-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(6.0))
        .overflow_y_scroll()
        .child(delta_strip)
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(6.0))
                .child(render_shadow_variant_card(
                    "A · Pullback Limit + Scaled",
                    "Maker · TP1/BE",
                    emerald,
                    &scorecard.pullback_limit_scaled,
                    pal,
                ))
                .child(render_shadow_variant_card(
                    "B · Market-Chase + Fixed TP",
                    "Taker Baseline",
                    blue,
                    &scorecard.market_fixed_baseline,
                    pal,
                ))
                .child(cal_card),
        )
        .into_any_element()
}

/// Interactive T3-style `A / B / C / D` quick-choice quiz card rendered inside an assistant turn.
/// Clicking any unanswered option marks it selected and immediately dispatches its trading prompt;
/// traders can also type `A`, `B`, `C`, or `D` in the composer to answer via keyboard.
fn render_chat_quiz_card(
    quiz: &ChatQuiz,
    thread_id: &str,
    entry_idx: usize,
    pal: ThemePalette,
    cx: &mut Context<GalerWorkstationView>,
) -> AnyElement {
    let hairline = t3_hairline(pal);
    let accent = t3_calm_blue(pal);
    let emerald = t3_soft_emerald(pal);
    let rose = t3_soft_rose(pal);
    let amber = t3_soft_amber(pal);
    let is_answered = quiz.selected_key.is_some();

    let is_buy_decision = quiz.question.contains("AI Decision: BUY");
    let is_sell_decision = quiz.question.contains("AI Decision: SELL");
    let is_wait_decision = quiz.question.contains("AI Decision: WAIT");
    let rec_color = if is_buy_decision {
        emerald
    } else if is_sell_decision {
        rose
    } else if is_wait_decision {
        amber
    } else {
        accent
    };
    let header_dot = if is_answered { emerald } else { rec_color };

    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .w_full()
        .mt(px(2.0))
        .p(px(9.0))
        .rounded(px(8.0))
        .bg(to_gpui_rgba(pal.surface))
        .border_1()
        .border_color(to_gpui_rgba(hairline))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded(px(99.0))
                                .flex_shrink_0()
                                .bg(to_gpui_rgba(header_dot)),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(quiz.question.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(5.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .text_size(px(9.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(if is_answered {
                            emerald
                        } else {
                            pal.fg_muted
                        }))
                        .child(if let Some(ref picked) = quiz.selected_key {
                            format!("Picked {picked}")
                        } else {
                            "A–D".to_owned()
                        }),
                ),
        );

    if let Some(ref qmeta) = quiz.quant_meta {
        card = card.child(render_quant_decision_meta_block(qmeta, pal));
    }

    let mut rows = div().flex().flex_col().gap(px(4.0));
    for (opt_idx, opt) in quiz.options.iter().enumerate() {
        let picked_this = quiz
            .selected_key
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case(&opt.key));
        let dimmed = is_answered && !picked_this;
        let show_ai_pick = opt.recommended && !is_answered;
        let tid_click = thread_id.to_owned();
        let key_click = opt.key.clone();

        let badge_bg = if picked_this {
            Rgba8::rgba(emerald.r, emerald.g, emerald.b, 38)
        } else if show_ai_pick {
            Rgba8::rgba(rec_color.r, rec_color.g, rec_color.b, 34)
        } else {
            pal.surface_elev
        };
        let badge_fg = if picked_this {
            emerald
        } else if show_ai_pick {
            rec_color
        } else if dimmed {
            pal.fg_muted
        } else {
            accent
        };
        let row_bg = if picked_this {
            Rgba8::rgba(emerald.r, emerald.g, emerald.b, 18)
        } else if show_ai_pick {
            Rgba8::rgba(rec_color.r, rec_color.g, rec_color.b, 14)
        } else {
            pal.bg
        };
        let row_border = if picked_this {
            Rgba8::rgba(emerald.r, emerald.g, emerald.b, 120)
        } else if show_ai_pick {
            Rgba8::rgba(rec_color.r, rec_color.g, rec_color.b, 95)
        } else {
            hairline
        };

        let mut row = div()
            .id(SharedString::from(format!(
                "chat-quiz-{thread_id}-{entry_idx}-{opt_idx}"
            )))
            .flex()
            .items_start()
            .gap(px(7.0))
            .w_full()
            .px(px(7.0))
            .py(px(5.5))
            .rounded(px(6.0))
            .bg(to_gpui_rgba(row_bg))
            .border_1()
            .border_color(to_gpui_rgba(row_border));

        if !is_answered {
            let hover_bg = pal.surface_elev;
            let hover_bdr = if show_ai_pick {
                Rgba8::rgba(rec_color.r, rec_color.g, rec_color.b, 185)
            } else {
                Rgba8::rgba(accent.r, accent.g, accent.b, 140)
            };
            row = motion::tactile_active(
                row.cursor_pointer()
                    .hover(move |s| {
                        s.bg(to_gpui_rgba(hover_bg))
                            .border_color(to_gpui_rgba(hover_bdr))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.answer_chat_quiz(&tid_click, entry_idx, &key_click, cx);
                        }),
                    ),
                motion::active_tint(row_bg, pal),
            );
        }

        let badge_text = if picked_this {
            format!("✓{}", opt.key)
        } else {
            opt.key.clone()
        };

        row = row
            .child(
                div()
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(5.0))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .bg(to_gpui_rgba(badge_bg))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgba(badge_fg))
                    .child(badge_text),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.5))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(11.0))
                                    .font_weight(if show_ai_pick {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(to_gpui_rgba(if dimmed {
                                        pal.fg_muted
                                    } else {
                                        pal.fg_bright
                                    }))
                                    .child(opt.label.clone()),
                            )
                            .when(show_ai_pick, |d| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(to_gpui_rgba(Rgba8::rgba(
                                            rec_color.r,
                                            rec_color.g,
                                            rec_color.b,
                                            30,
                                        )))
                                        .text_size(px(9.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgba(rec_color))
                                        .child("AI Pick"),
                                )
                            }),
                    )
                    .when(!opt.description.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(opt.description.clone()),
                        )
                    }),
            );

        rows = rows.child(row);
    }

    card = card.child(rows);
    card.into_any_element()
}

fn compact_swarm_summary(summary: &str) -> String {
    let mut parts = summary.split_whitespace();
    if let (Some(count), Some(second)) = (parts.next(), parts.next())
        && count.chars().all(|c| c.is_ascii_digit())
        && second.eq_ignore_ascii_case("swarm")
    {
        return format!("{count} swarm agents");
    }
    truncate_chars(summary, 24)
}

fn two_letter_monogram(text: &str, fallback: &str) -> String {
    let ticker = text.split_once(':').map_or(text, |(_, right)| right);
    let chars: String = ticker
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(2)
        .collect();
    if chars.is_empty() {
        fallback.to_owned()
    } else {
        chars.to_uppercase()
    }
}

/// Structured Markdown block produced by [`parse_markdown_blocks`] for T3-style native GPUI rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MarkdownBlock {
    Heading { level: u8, text: String },
    Paragraph(String),
    BulletList(Vec<String>),
    NumberedList(Vec<(String, String)>),
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
    HorizontalRule,
    CodeBlock { lang: String, code: String },
}

/// Inline formatting span inside a Markdown paragraph, list item, or table cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InlineSpan {
    Plain(String),
    Bold(String),
    Italic(String),
    Code(String),
}

fn split_md_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let stripped = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed);
    let stripped = stripped
        .strip_suffix('|')
        .unwrap_or(stripped);
    stripped
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect()
}

fn is_md_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn parse_numbered_item(trimmed: &str) -> Option<(String, String)> {
    let dot_idx = trimmed.find(". ")?;
    let num = trimmed.get(..dot_idx)?;
    if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rest = trimmed.get(dot_idx.saturating_add(2)..)?.trim();
    Some((format!("{num}."), rest.to_owned()))
}

/// Parses Markdown text into structured GPUI blocks (headings, lists, GFM tables, horizontal
/// rules, fenced code blocks, and paragraphs) without unsafe code or slice panics.
pub(crate) fn parse_markdown_blocks(input: &str) -> Vec<MarkdownBlock> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0_usize;

    while let Some(raw_line) = lines.get(i).copied() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            i = i.saturating_add(1);
            continue;
        }

        // Fenced code block ```lang ... ```
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_owned();
            let mut code_lines = Vec::new();
            i = i.saturating_add(1);
            while let Some(cl) = lines.get(i).copied() {
                if cl.trim().starts_with("```") {
                    i = i.saturating_add(1);
                    break;
                }
                code_lines.push(cl);
                i = i.saturating_add(1);
            }
            blocks.push(MarkdownBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Horizontal rule
        if trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-' || c == ' ') && trimmed.contains("---")
                || trimmed.chars().all(|c| c == '*' || c == ' ') && trimmed.contains("***"))
        {
            blocks.push(MarkdownBlock::HorizontalRule);
            i = i.saturating_add(1);
            continue;
        }

        // ATX Headings (#, ##, ###)
        if let Some(h3) = trimmed.strip_prefix("### ") {
            blocks.push(MarkdownBlock::Heading {
                level: 3,
                text: h3.trim().to_owned(),
            });
            i = i.saturating_add(1);
            continue;
        }
        if let Some(h2) = trimmed.strip_prefix("## ") {
            blocks.push(MarkdownBlock::Heading {
                level: 2,
                text: h2.trim().to_owned(),
            });
            i = i.saturating_add(1);
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            blocks.push(MarkdownBlock::Heading {
                level: 1,
                text: h1.trim().to_owned(),
            });
            i = i.saturating_add(1);
            continue;
        }

        // GFM table (header line with | followed by separator row)
        if trimmed.contains('|')
            && let Some(next_line) = lines.get(i.saturating_add(1)).copied()
            && is_md_table_separator(next_line)
        {
            let headers = split_md_table_row(trimmed);
            let mut rows = Vec::new();
            i = i.saturating_add(2);
            while let Some(rl) = lines.get(i).copied() {
                let rt = rl.trim();
                if rt.is_empty() || !rt.contains('|') {
                    break;
                }
                rows.push(split_md_table_row(rt));
                i = i.saturating_add(1);
            }
            blocks.push(MarkdownBlock::Table { headers, rows });
            continue;
        }

        // Bullet list (- / * / •)
        if trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("• ")
        {
            let mut items = Vec::new();
            while let Some(bl) = lines.get(i).copied() {
                let bt = bl.trim();
                if let Some(item) = bt
                    .strip_prefix("- ")
                    .or_else(|| bt.strip_prefix("* "))
                    .or_else(|| bt.strip_prefix("• "))
                {
                    items.push(item.trim().to_owned());
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock::BulletList(items));
            continue;
        }

        // Numbered list (1. / 2. ...)
        if parse_numbered_item(trimmed).is_some() {
            let mut items = Vec::new();
            while let Some(nl) = lines.get(i).copied() {
                if let Some(pair) = parse_numbered_item(nl.trim()) {
                    items.push(pair);
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock::NumberedList(items));
            continue;
        }

        // Paragraph: coalesce consecutive plain text lines until blank or block marker
        let mut para = Vec::new();
        while let Some(pl) = lines.get(i).copied() {
            let pt = pl.trim();
            if pt.is_empty()
                || pt.starts_with("```")
                || pt.starts_with("# ")
                || pt.starts_with("## ")
                || pt.starts_with("### ")
                || pt.starts_with("- ")
                || pt.starts_with("* ")
                || pt.starts_with("• ")
                || parse_numbered_item(pt).is_some()
                || (pt.contains('|')
                    && lines
                        .get(i.saturating_add(1))
                        .is_some_and(|nxt| is_md_table_separator(nxt)))
            {
                break;
            }
            para.push(pt);
            i = i.saturating_add(1);
        }
        if !para.is_empty() {
            blocks.push(MarkdownBlock::Paragraph(para.join(" ")));
        } else {
            i = i.saturating_add(1);
        }
    }

    blocks
}

/// Splits inline Markdown (`**bold**`, `` `code` ``, `*italic*`) into styled spans.
pub(crate) fn parse_inline_spans(text: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let mut rest = text;
    let mut plain = String::new();

    let flush_plain = |buf: &mut String, out: &mut Vec<InlineSpan>| {
        if !buf.is_empty() {
            out.push(InlineSpan::Plain(std::mem::take(buf)));
        }
    };

    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
            && let Some(code) = after.get(..end)
            && !code.is_empty()
        {
            flush_plain(&mut plain, &mut spans);
            spans.push(InlineSpan::Code(code.to_owned()));
            rest = after.get(end.saturating_add(1)..).unwrap_or("");
            continue;
        }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && let Some(bold) = after.get(..end)
            && !bold.is_empty()
        {
            flush_plain(&mut plain, &mut spans);
            spans.push(InlineSpan::Bold(bold.to_owned()));
            rest = after.get(end.saturating_add(2)..).unwrap_or("");
            continue;
        }
        if let Some(after) = rest.strip_prefix('*')
            && !after.starts_with('*')
            && let Some(end) = after.find('*')
            && let Some(ital) = after.get(..end)
            && !ital.is_empty()
        {
            flush_plain(&mut plain, &mut spans);
            spans.push(InlineSpan::Italic(ital.to_owned()));
            rest = after.get(end.saturating_add(1)..).unwrap_or("");
            continue;
        }
        if let Some(ch) = rest.chars().next() {
            plain.push(ch);
            rest = rest.get(ch.len_utf8()..).unwrap_or("");
        } else {
            break;
        }
    }
    flush_plain(&mut plain, &mut spans);
    spans
}

fn render_inline_markdown_row(text: &str, size_px: f32, pal: ThemePalette) -> AnyElement {
    let spans = parse_inline_spans(text);
    let has_styled = spans
        .iter()
        .any(|s| !matches!(s, InlineSpan::Plain(_)));
    if !has_styled {
        return div()
            .text_size(px(size_px))
            .text_color(to_gpui_rgba(pal.fg))
            .child(text.to_owned())
            .into_any_element();
    }
    let mut wrap = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.0))
        .text_size(px(size_px));
    for span in spans {
        match span {
            InlineSpan::Plain(s) => {
                for word in s.split_inclusive(' ') {
                    wrap = wrap.child(
                        div()
                            .text_color(to_gpui_rgba(pal.fg))
                            .child(word.to_owned()),
                    );
                }
            }
            InlineSpan::Bold(s) => {
                wrap = wrap.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(s),
                );
            }
            InlineSpan::Italic(s) => {
                wrap = wrap.child(
                    div()
                        .text_color(to_gpui_rgba(pal.fg_soft))
                        .child(s),
                );
            }
            InlineSpan::Code(s) => {
                wrap = wrap.child(
                    div()
                        .px(px(4.0))
                        .py(px(0.5))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .border_1()
                        .border_color(to_gpui_rgba(t3_hairline(pal)))
                        .font_family(crate::MONO_FONT)
                        .text_size(px((size_px - 1.0).max(9.5)))
                        .text_color(to_gpui_rgba(pal.quant_text))
                        .child(s),
                );
            }
        }
    }
    wrap.into_any_element()
}

fn render_markdown_message(
    msg_id: &str,
    text: &str,
    pal: ThemePalette,
    cx: &mut Context<GalerWorkstationView>,
) -> AnyElement {
    let blocks = parse_markdown_blocks(text);
    if blocks.is_empty() {
        return div()
            .text_size(px(12.0))
            .text_color(to_gpui_rgba(pal.fg))
            .child(text.to_owned())
            .into_any_element();
    }
    let hairline = t3_hairline(pal);
    let mut col = div().flex().flex_col().gap(px(6.0)).w_full();
    for (b_idx, block) in blocks.into_iter().enumerate() {
        match block {
            MarkdownBlock::Heading { level, text: h_txt } => {
                let sz = match level {
                    1 => 14.0,
                    2 => 13.0,
                    _ => 12.2,
                };
                col = col.child(
                    div()
                        .pt(px(2.0))
                        .text_size(px(sz))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(h_txt),
                );
            }
            MarkdownBlock::Paragraph(p_txt) => {
                col = col.child(render_inline_markdown_row(&p_txt, 12.0, pal));
            }
            MarkdownBlock::BulletList(items) => {
                let mut list = div().flex().flex_col().gap(px(3.0)).pl(px(4.0));
                for item in items {
                    list = list.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("•"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(render_inline_markdown_row(&item, 11.8, pal)),
                            ),
                    );
                }
                col = col.child(list);
            }
            MarkdownBlock::NumberedList(items) => {
                let mut list = div().flex().flex_col().gap(px(3.0)).pl(px(4.0));
                for (num, item) in items {
                    list = list.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(num),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(render_inline_markdown_row(&item, 11.8, pal)),
                            ),
                    );
                }
                col = col.child(list);
            }
            MarkdownBlock::HorizontalRule => {
                col = col.child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(to_gpui_rgba(hairline)),
                );
            }
            MarkdownBlock::Table { headers, rows } => {
                let mut tbl = div()
                    .w_full()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(to_gpui_rgba(hairline))
                    .bg(to_gpui_rgba(pal.surface))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.0));
                let mut hdr_row = div()
                    .flex()
                    .items_center()
                    .px(px(6.0))
                    .py(px(4.0))
                    .gap(px(4.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_b_1()
                    .border_color(to_gpui_rgba(hairline));
                for h in headers {
                    hdr_row = hdr_row.child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(h),
                    );
                }
                tbl = tbl.child(hdr_row);
                for r in rows {
                    let mut tr = div()
                        .flex()
                        .items_center()
                        .px(px(6.0))
                        .py(px(3.5))
                        .gap(px(4.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(hairline));
                    for cell in r {
                        tr = tr.child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .child(cell),
                        );
                    }
                    tbl = tbl.child(tr);
                }
                col = col.child(tbl);
            }
            MarkdownBlock::CodeBlock { lang, code } => {
                let copy_code = code.clone();
                let lang_lbl = if lang.is_empty() {
                    "code".to_owned()
                } else {
                    lang
                };
                let mut code_lines = div()
                    .flex()
                    .flex_col()
                    .gap(px(1.5))
                    .px(px(8.0))
                    .py(px(6.0))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_bright));
                for ln in code.lines() {
                    code_lines = code_lines.child(div().child(if ln.is_empty() {
                        " ".to_owned()
                    } else {
                        ln.to_owned()
                    }));
                }
                col = col.child(
                    div()
                        .w_full()
                        .rounded(px(7.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(8.0))
                                .py(px(3.5))
                                .border_b_1()
                                .border_color(to_gpui_rgba(hairline))
                                .bg(to_gpui_rgba(pal.bg))
                                .child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(lang_lbl),
                                )
                                .child(motion::tactile_active(
                                    div()
                                        .id(SharedString::from(format!("md-copy-{msg_id}-{b_idx}")))
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .px(px(5.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_code.clone(),
                                                ));
                                                this.status_banner =
                                                    "Copied code block to clipboard".to_owned();
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon(IconKind::Copy, 10.0, to_gpui_rgba(pal.fg_muted)))
                                        .child("Copy"),
                                    motion::active_tint(pal.bg, pal),
                                )),
                        )
                        .child(code_lines),
                );
            }
        }
    }
    col.into_any_element()
}

/// Formats real elapsed idle duration since a thread's last activity (`"now"`, `"2m"`, `"1h"`, `"3d"`).
pub(crate) fn format_elapsed_age(elapsed: std::time::Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 45 {
        "now".to_owned()
    } else if secs < 3_600 {
        format!("{}m", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("{}h", secs / 3_600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

fn short_model_label(orch: &AgentOrchestrator, thread: &AgentThread) -> String {
    match thread.model_id.as_str() {
        "gemini-4-neon" | "gemini-4-neon-high" => "Neon 4".to_owned(),
        "gemini-4-carbon" | "gemini-4-carbon-high" => "Carbon 4".to_owned(),
        "gemini-helium" | "gemini-helium-high" => "Helium".to_owned(),
        "gemini-4-hydrogen" | "gemini-4-hydrogen-high" => "Hydrogen".to_owned(),
        "claude-opus-5-5" | "claude-opus-5-5-high" => "Opus 5.5".to_owned(),
        "claude-sonnet-5-5" | "claude-sonnet-5-5-high" => "Sonnet 5.5".to_owned(),
        "claude-fable-5-2" | "claude-fable-5-2-high" => "Fable 5.2".to_owned(),
        "claude-haiku-5-5" => "Haiku 5.5".to_owned(),
        "gpt-6.3-astra" => "GPT-6.3".to_owned(),
        "gpt-6.2-sol" => "GPT-6.2".to_owned(),
        "gpt-6.1-terra" => "GPT-6.1".to_owned(),
        "claude-sonnet-4-6" => "Sonnet 4.6".to_owned(),
        "claude-opus-4-6" => "Opus 4.6".to_owned(),
        "claude-haiku-4-5" => "Haiku 4.5".to_owned(),
        "gpt-5.3-codex" => "GPT-5.3".to_owned(),
        "gpt-5.4" => "GPT-5.4".to_owned(),
        "o4-mini" => "o4-mini".to_owned(),
        "gemini-2.5-pro" => "Gem 2.5".to_owned(),
        "gemini-2.5-flash" => "Gem Flash".to_owned(),
        "opencode-auto" => "OpenCode".to_owned(),
        _ => {
            let full = orch
                .providers
                .iter()
                .find(|p| p.id == thread.provider_id)
                .and_then(|p| p.models.iter().find(|m| m.id == thread.model_id))
                .map_or(thread.model_id.as_str(), |m| m.name.as_str());
            truncate_chars(full, 11)
        }
    }
}

fn workflow_tone_accent(tone: WorkflowTone, pal: ThemePalette) -> Rgba8 {
    match tone {
        WorkflowTone::Input => t3_soft_amber(pal),
        WorkflowTone::Working => t3_calm_blue(pal),
        WorkflowTone::Done => t3_soft_emerald(pal),
        WorkflowTone::Failed => t3_soft_rose(pal),
        WorkflowTone::Quiet => pal.fg_muted,
    }
}

fn create_new_quant_thread(
    this: &mut GalerWorkstationView,
    cx: &mut Context<GalerWorkstationView>,
) {
    let sym = this
        .engine
        .active_symbol()
        .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
    let next_num = this.orchestrator.threads.len().saturating_add(1);
    let provider_id = this.selected_provider_id.clone();
    let title = format!("{sym} Desk #{next_num}");
    let role = format!("Desk #{next_num}");
    let _ = this.orchestrator.new_thread(&title, &role, &provider_id);
    this.sync_thread_activity_timestamps();
    this.persist_orchestrator();
    this.quant_panel_view = QuantPanelView::Chat;
    this.status_banner = format!("Created agent thread {title}");
    cx.notify();
}

fn spawn_quant_swarm(
    this: &mut GalerWorkstationView,
    cx: &mut Context<GalerWorkstationView>,
) {
    this.quant_panel_view = QuantPanelView::Chat;
    this.launch_async_swarm("Analyze chart liquidity & route", cx);
}

fn render_workflow_progress_track(
    run: &WorkflowRun,
    pal: ThemePalette,
) -> impl IntoElement + use<> {
    const SLOTS: usize = 8;
    let total = run.steps.len().max(1);
    let done = run.done_steps();
    let has_failed = run
        .steps
        .iter()
        .any(|s| s.status == WorkflowStepStatus::Failed)
        || matches!(
            run.status,
            WorkflowRunStatus::Stopped | WorkflowRunStatus::Cancelled
        );
    let has_active = !has_failed
        && (run.needs_you()
            || run.status == WorkflowRunStatus::Running
            || run
                .steps
                .iter()
                .any(|s| s.status == WorkflowStepStatus::Running));
    let filled = if run.status == WorkflowRunStatus::Completed {
        SLOTS
    } else if has_active {
        let raw = (done.saturating_mul(SLOTS - 1)) / total;
        if done > 0 { raw.clamp(1, SLOTS - 1) } else { 0 }
    } else {
        (done.saturating_mul(SLOTS)) / total
    };
    let active_idx = if has_active || has_failed {
        Some(filled.min(SLOTS - 1))
    } else {
        None
    };
    let active_col = if has_failed {
        t3_soft_rose(pal)
    } else {
        workflow_tone_accent(run.tone(), pal)
    };
    let track_faint = t3_hairline(pal);

    let mut row = div().flex().items_center().w_full().h(px(10.0));
    for slot in 0..SLOTS {
        if active_idx == Some(slot) {
            if has_active && !has_failed {
                row = row.child(motion::pulsing_dot(
                    SharedString::from(format!("wf-step-dot-{}", run.run_id)),
                    6.5,
                    active_col,
                ));
            } else {
                row = row.child(
                    div()
                        .w(px(6.5))
                        .h(px(6.5))
                        .flex_shrink_0()
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(active_col)),
                );
            }
        } else if slot < filled {
            row = row.child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .flex_shrink_0()
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(pal.fg_soft)),
            );
        } else {
            row = row.child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .flex_shrink_0()
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(pal.border_strong)),
            );
        }

        if slot + 1 < SLOTS {
            let line_col = if slot < filled {
                pal.border_strong
            } else {
                track_faint
            };
            row = row.child(div().flex_1().h(px(1.0)).bg(to_gpui_rgba(line_col)));
        }
    }
    row
}

impl GalerWorkstationView {
    fn build_filtered_grouped_book(&self, sym: &InstrumentId) -> Option<FilteredBookView> {
        let cfg = &self.engine.workspace.orderbook_config;
        let all_books = self.engine.liquidity.fresh_books_for(sym);
        if all_books.is_empty() {
            return None;
        }

        let filtered_books: Vec<_> = if let Some(ref vf) = cfg.venue_filter {
            let matched: Vec<_> = all_books
                .iter()
                .copied()
                .filter(|b| b.venue.as_str().eq_ignore_ascii_case(vf))
                .collect();
            if matched.is_empty() {
                // Honest single-venue filtering: never silently fall back to cross-venue books
                // while labeling the header as a single venue!
                return None;
            }
            matched
        } else {
            all_books
        };

        let venue_label = match cfg.venue_filter.as_deref() {
            Some("binance") => "Binance · Live WS".to_owned(),
            Some("bybit") => "Bybit · Live WS".to_owned(),
            Some("okx") => "OKX · Live WS".to_owned(),
            Some("kraken") => "Kraken · Live WS".to_owned(),
            Some("coinbase") => "Coinbase · Live WS".to_owned(),
            Some(other) => format!("{} · Live", other.to_uppercase()),
            None => "Combined · 5-Venue NBBO".to_owned(),
        };

        let mut best_bid = 0.0_f64;
        let mut best_ask = f64::INFINITY;
        for b in &filtered_books {
            if let Some(bid) = b.best_bid() {
                best_bid = best_bid.max(bid.price);
            }
            if let Some(ask) = b.best_ask() {
                best_ask = best_ask.min(ask.price);
            }
        }
        if !best_ask.is_finite() || best_bid <= 0.0 {
            return None;
        }
        let (mid_price, spread_abs, spread_bps, crossed) = compute_signed_spread(best_bid, best_ask);

        // Choose effective tick bucket (preserve fine precision for sub-$10 FX when tick is default 1.0)
        let eff_tick = if mid_price < 10.0 && (cfg.tick_group - 1.0).abs() < 1e-6 {
            0.0005
        } else {
            cfg.tick_group.max(0.0001)
        };

        let mut ask_buckets: BTreeMap<i64, (f64, f64, String)> = BTreeMap::new();
        let mut bid_buckets: BTreeMap<i64, (f64, f64, String)> = BTreeMap::new();

        for book in &filtered_books {
            let v_name = book.venue.as_str().to_uppercase();
            for lvl in &book.asks {
                let bucket_idx = (lvl.price / eff_tick).ceil() as i64;
                let bucket_px = (bucket_idx as f64) * eff_tick;
                let entry = ask_buckets
                    .entry(bucket_idx)
                    .or_insert_with(|| (bucket_px, 0.0, v_name.clone()));
                entry.1 += lvl.quantity;
            }
            for lvl in &book.bids {
                let bucket_idx = (lvl.price / eff_tick).floor() as i64;
                let bucket_px = (bucket_idx as f64) * eff_tick;
                let entry = bid_buckets
                    .entry(bucket_idx)
                    .or_insert_with(|| (bucket_px, 0.0, v_name.clone()));
                entry.1 += lvl.quantity;
            }
        }

        let asks: Vec<GroupedLevel> = ask_buckets
            .into_values()
            .take(16)
            .map(|(price, qty, venue)| GroupedLevel { price, qty, venue })
            .collect();
        let bids: Vec<GroupedLevel> = bid_buckets
            .into_values()
            .rev()
            .take(16)
            .map(|(price, qty, venue)| GroupedLevel { price, qty, venue })
            .collect();

        let bid_notional: f64 = bids.iter().map(|l| l.price * l.qty).sum();
        let ask_notional: f64 = asks.iter().map(|l| l.price * l.qty).sum();
        let denom = bid_notional + ask_notional;
        let imbalance = if denom > 0.0 {
            (bid_notional - ask_notional) / denom
        } else {
            0.0
        };

        Some(FilteredBookView {
            venue_label,
            asks,
            bids,
            mid_price,
            spread_abs,
            spread_bps,
            crossed,
            imbalance,
        })
    }

    /// Left collapsible `#quant-chat` T3 Code Agent + Swarm Control Plane (`312px` wide).
    pub(crate) fn render_left_quant_chat(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let header = self.render_quant_header(pal, cx);
        let show_breadcrumb = self.quant_panel_view == QuantPanelView::Chat;
        let view_key: u64 = match self.quant_panel_view {
            QuantPanelView::Chat => 1,
            QuantPanelView::Swarm => 2,
            QuantPanelView::Workflows => 3,
        };
        let body: AnyElement = match self.quant_panel_view {
            QuantPanelView::Chat => self.render_quant_chat_subview(pal, cx),
            QuantPanelView::Swarm => self.render_quant_swarm_subview(pal, cx),
            QuantPanelView::Workflows => self.render_quant_workflows_subview(pal, cx),
        };

        let mut content_col = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden();
        if show_breadcrumb {
            content_col = content_col.child(self.render_quant_thread_breadcrumb(pal, cx));
        }
        content_col = content_col.child(body);

        let inner = div()
            .flex()
            .flex_col()
            .w(px(312.0))
            .flex_shrink_0()
            .h_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(header)
            .child(motion::animate_fade(
                ("quant-subview-fade", view_key),
                motion::DUR_FAST,
                content_col,
            ));

        motion::spring_width_container(
            "quant-col-spring",
            0.0,
            312.0,
            div()
                .flex()
                .flex_shrink_0()
                .h_full()
                .min_h(px(0.0))
                .overflow_hidden()
                .bg(to_gpui_rgba(pal.bg))
                .border_r_1()
                .border_color(to_gpui_rgba(pal.chrome_line))
                .child(inner),
        )
    }

    fn render_quant_header(&self, pal: ThemePalette, cx: &mut Context<Self>) -> AnyElement {
        let active_view = self.quant_panel_view;
        let needs_you = self.orchestrator.counts().needs_you;
        let hairline = t3_hairline(pal);
        let amber_dot = t3_soft_amber(pal);

        let text_tab = |id: &'static str,
                        target: QuantPanelView,
                        label: &'static str,
                        show_dot: bool,
                        cx: &mut Context<Self>| {
            let selected = active_view == target;
            let mut el = motion::tactile_active(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(4.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if selected {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .hover(move |s| s.text_color(to_gpui_rgba(pal.fg_bright)))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.quant_panel_view = target;
                            cx.notify();
                        }),
                    )
                    .child(label),
                motion::active_tint(pal.bg, pal),
            );

            if show_dot {
                el = el.child(motion::pulsing_dot("quant-tab-runs-dot", 5.0, amber_dot));
            }
            el
        };

        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .h(px(36.0))
            .px(px(12.0))
            .gap(px(8.0))
            .border_b_1()
            .border_color(to_gpui_rgba(hairline))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .child(text_tab("quant-tab-chat", QuantPanelView::Chat, "Chat", false, cx))
                    .child(text_tab(
                        "quant-tab-swarm",
                        QuantPanelView::Swarm,
                        "Threads",
                        false,
                        cx,
                    ))
                    .child(text_tab(
                        "quant-tab-runs",
                        QuantPanelView::Workflows,
                        "Runs",
                        needs_you > 0,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(motion::tactile_active(
                        div()
                            .id("quant-new-thread-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .text_size(px(15.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(pal.surface_elev))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    create_new_quant_thread(this, cx);
                                }),
                            )
                            .child("+"),
                        motion::active_tint(pal.bg, pal),
                    ))
                    .child(motion::tactile_active(
                        div()
                            .id("quant-workflows-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    toggle_popover(this, PopoverKind::WorkflowsModal, cx);
                                }),
                            )
                            .child(icon(IconKind::Workflow, 12.5, to_gpui_rgba(pal.fg_muted))),
                        motion::active_tint(pal.bg, pal),
                    ))
                    .child(motion::tactile_active(
                        div()
                            .id("quant-hide-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command(
                                        "quant:toggle",
                                        json!({ "open": false }),
                                        cx,
                                    );
                                }),
                            )
                            .child(icon(IconKind::Close, 11.5, to_gpui_rgba(pal.fg_muted))),
                        motion::active_tint(pal.bg, pal),
                    )),
            )
            .into_any_element()
    }

    fn render_quant_thread_breadcrumb(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hairline = t3_hairline(pal);
        let sym = self
            .engine
            .active_symbol()
            .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
        let thread_name = self
            .orchestrator
            .active_thread()
            .map_or_else(|| "Coordinator".to_owned(), short_thread_label);

        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .h(px(28.0))
            .px(px(10.0))
            .gap(px(8.0))
            .border_b_1()
            .border_color(to_gpui_rgba(hairline))
            .bg(to_gpui_rgba(pal.bg))
            .child(motion::interactive_pill(
                div()
                    .id("quant-active-thread-crumb")
                    .group("quant-crumb")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.quant_panel_view = QuantPanelView::Swarm;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg))
                            .group_hover("quant-crumb", move |s| {
                                s.text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .whitespace_nowrap()
                            .child(thread_name),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("·"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .whitespace_nowrap()
                            .child(sym),
                    ),
                pal.bg,
                pal,
            ))
            .child(motion::tactile_active(
                div()
                    .id("quant-spawn-swarm-btn")
                    .flex_shrink_0()
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .hover(move |s| {
                        s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                    })
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            spawn_quant_swarm(this, cx);
                        }),
                    )
                    .child("+ Swarm"),
                motion::active_tint(pal.bg, pal),
            ))
            .into_any_element()
    }

    fn render_quant_chat_subview(&self, pal: ThemePalette, cx: &mut Context<Self>) -> AnyElement {
        let active_thread = self.orchestrator.active_thread();
        let hairline = t3_hairline(pal);

        let mut feed = div()
            .id("quant-chat-transcript")
            .track_scroll(&self.chat_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .px(px(12.0))
            .pt(px(12.0))
            .pb(px(10.0))
            .gap(px(14.0))
            .overflow_y_scroll();

        if let Some(thread) = active_thread {
            if thread.entries.is_empty() {
                let starters: [(&str, &str, &str); 3] = [
                    (
                        "starter-15m",
                        "Next move 15m",
                        "analyze what next move trends for 15mins",
                    ),
                    (
                        "starter-buysell",
                        "Where to buy & sell",
                        "what we need to place buy and sell",
                    ),
                    ("starter-quiz", "A–D Guide", "help"),
                ];
                let mut chips = div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(6.0))
                    .pt(px(6.0));
                for (cid, label, prompt_str) in starters {
                    let p_owned = prompt_str.to_owned();
                    let surf = pal.surface_elev;
                    let bdr = hairline;
                    chips = chips.child(motion::tactile_active(
                        div()
                            .id(cid)
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(99.0))
                            .bg(to_gpui_rgba(pal.surface))
                            .border_1()
                            .border_color(to_gpui_rgba(bdr))
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(surf))
                                    .border_color(to_gpui_rgba(pal.border_strong))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.send_acp_prompt(&p_owned, cx);
                                }),
                            )
                            .child(label),
                        motion::active_tint(pal.surface, pal),
                    ));
                }

                feed = feed.child(
                    div()
                        .py(px(28.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon(
                            IconKind::Sparkle,
                            18.0,
                            to_gpui_rgba(Rgba8::from_hex(0xD97757)),
                        ))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child("What are we routing?"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("Ask naturally, or pick an A–D option"),
                        )
                        .child(chips),
                );
            }

            for (idx, entry) in thread.entries.iter().enumerate() {
                if entry.role == "You" {
                    feed = feed.child(
                        div()
                            .flex()
                            .justify_end()
                            .w_full()
                            .child(
                                div()
                                    .max_w(relative(0.88))
                                    .px(px(11.0))
                                    .py(px(8.0))
                                    .rounded(px(10.0))
                                    .bg(to_gpui_rgba(pal.surface_elev))
                                    .text_size(px(12.0))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(entry.text.clone()),
                            ),
                    );
                    continue;
                }

                // Assistant turn sits directly on the clean matte canvas (zero box, zero border)
                let active_tid = thread.id.clone();
                let wg_key = format!("wg-{active_tid}-{idx}");
                let think_key = format!("th-{active_tid}-{idx}");
                let has_tools = !entry.tool_calls.is_empty();
                let wg_expanded = self.expanded_work_groups.contains(&wg_key)
                    || (!self.collapsed_work_groups.contains(&wg_key) && has_tools);
                let think_expanded = self.expanded_thinking.contains(&think_key);

                let worked_hdr_label = if has_tools {
                    format!(
                        "{} · {} tool{} {}",
                        format_worked_duration(entry.elapsed_ms),
                        entry.tool_calls.len(),
                        if entry.tool_calls.len() == 1 { "" } else { "s" },
                        if wg_expanded { "▾" } else { "▸" }
                    )
                } else {
                    format_worked_duration(entry.elapsed_ms)
                };

                let wg_key_click = wg_key.clone();
                let mut turn = div()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .w_full()
                    .child(
                        div()
                            .id(SharedString::from(format!("quant-wg-hdr-{idx}")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .when(has_tools, |el| {
                                motion::tactile_active(
                                    el.px(px(4.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                                                .text_color(to_gpui_rgba(pal.fg_bright))
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if this.collapsed_work_groups.contains(&wg_key_click)
                                                {
                                                    this.collapsed_work_groups
                                                        .remove(&wg_key_click);
                                                    this.expanded_work_groups
                                                        .insert(wg_key_click.clone());
                                                } else {
                                                    this.expanded_work_groups.remove(&wg_key_click);
                                                    this.collapsed_work_groups
                                                        .insert(wg_key_click.clone());
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    motion::active_tint(pal.bg, pal),
                                )
                            })
                            .child(worked_hdr_label)
                            .when(!entry.model_badge.is_empty(), |el| {
                                el.child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.border_strong))
                                        .child(truncate_chars(&entry.model_badge, 24)),
                                )
                            }),
                    );

                // Collapsible Reasoning / Thinking block (`RichTurnEntry.thinking`)
                if let Some(ref thought) = entry.thinking
                    && !thought.trim().is_empty()
                {
                    let think_key_click = think_key.clone();
                    let mut think_box = div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(to_gpui_rgba(pal.surface))
                        .border_1()
                        .border_color(to_gpui_rgba(hairline))
                        .child(motion::tactile_active(
                            div()
                                .id(SharedString::from(format!("quant-think-tog-{idx}")))
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(2.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .hover(move |s| s.text_color(to_gpui_rgba(pal.fg_bright)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if !this.expanded_thinking.remove(&think_key_click) {
                                            this.expanded_thinking
                                                .insert(think_key_click.clone());
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(if think_expanded {
                                    "Reasoning ▾"
                                } else {
                                    "Reasoning ▸"
                                })
                                .child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.border_strong))
                                        .child(format!("{} chars", thought.len())),
                                ),
                            motion::active_tint(pal.surface, pal),
                        ));
                    if think_expanded {
                        think_box = think_box.child(motion::animate_enter_y(
                            SharedString::from(format!("quant-think-body-{think_key}")),
                            4.0,
                            motion::DUR_FAST,
                            div()
                                .text_size(px(10.8))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .child(thought.clone()),
                        ));
                    }
                    turn = turn.child(think_box);
                }

                // Collapsible work-group tool cards
                if has_tools && wg_expanded {
                    let mut tool_rows = div().flex().flex_col().gap(px(4.0));
                    for (tc_idx, tc) in entry.tool_calls.iter().enumerate() {
                        let tc_key = format!("{active_tid}-{idx}-{tc_idx}");
                        let expanded = self.expanded_tool_calls.contains(&tc_key);
                        tool_rows =
                            tool_rows.child(render_tool_call_card(tc, tc_key, expanded, pal, cx));
                    }
                    turn = turn.child(motion::animate_enter_y(
                        SharedString::from(format!("quant-wg-body-{wg_key}")),
                        4.0,
                        motion::DUR_FAST,
                        tool_rows,
                    ));
                }

                // Native GPUI Markdown block renderer for assistant response
                turn = turn.child(render_markdown_message(
                    &format!("{active_tid}-{idx}"),
                    &entry.text,
                    pal,
                    cx,
                ));

                // Subtle per-message T3 actions: Copy | Regenerate | Fork Thread
                let copy_msg = entry.text.clone();
                turn = turn.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .pt(px(1.0))
                        .child(motion::tactile_active(
                            div()
                                .id(SharedString::from(format!("msg-copy-{idx}")))
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .px(px(4.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .hover(move |s| {
                                    s.bg(to_gpui_rgba(pal.surface_elev))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                })
                                .text_size(px(10.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_msg.clone(),
                                        ));
                                        this.status_banner =
                                            "Copied assistant reply to clipboard".to_owned();
                                        cx.notify();
                                    }),
                                )
                                .child(icon(IconKind::Copy, 10.0, to_gpui_rgba(pal.fg_muted)))
                                .child("Copy"),
                            motion::active_tint(pal.bg, pal),
                        ))
                        .child(motion::tactile_active(
                            div()
                                .id(SharedString::from(format!("msg-regen-{idx}")))
                                .px(px(4.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .hover(move |s| {
                                    s.bg(to_gpui_rgba(pal.surface_elev))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                })
                                .text_size(px(10.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.regenerate_chat_turn(idx, cx);
                                    }),
                                )
                                .child("↻ Retry"),
                            motion::active_tint(pal.bg, pal),
                        ))
                        .child(motion::tactile_active(
                            div()
                                .id(SharedString::from(format!("msg-fork-{idx}")))
                                .px(px(4.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .hover(move |s| {
                                    s.bg(to_gpui_rgba(pal.surface_elev))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                })
                                .text_size(px(10.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.fork_chat_thread_at(idx, cx);
                                    }),
                                )
                                .child("⑂ Fork"),
                            motion::active_tint(pal.bg, pal),
                        )),
                );

                if let Some(ref quiz) = entry.quiz {
                    turn = turn.child(render_chat_quiz_card(
                        quiz,
                        thread.id.as_str(),
                        idx,
                        pal,
                        cx,
                    ));
                }

                if let Some(ref summary) = entry.child_swarm_summary {
                    let swarm_label = format!("{} · View workflow ›", compact_swarm_summary(summary));
                    turn = turn.child(motion::tactile_active(
                        div()
                            .id(SharedString::from(format!("quant-child-swarm-link-{idx}")))
                            .flex()
                            .items_center()
                            .w_full()
                            .px(px(4.0))
                            .py(px(6.0))
                            .mt(px(2.0))
                            .rounded(px(4.0))
                            .border_t_1()
                            .border_b_1()
                            .border_color(to_gpui_rgba(hairline))
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.active_popover = Some(PopoverKind::WorkflowsModal);
                                    cx.notify();
                                }),
                            )
                            .child(swarm_label),
                        motion::active_tint(pal.bg, pal),
                    ));
                }

                feed = feed.child(turn);
            }
            if thread.status == ThreadStatus::Working {
                feed = feed.child(self.render_t3_live_working_block(thread, pal, cx));
            }
        }

        let show_scroll_bottom = !self.chat_pinned_bottom
            && active_thread.is_some_and(|t| !t.entries.is_empty());

        let mut feed_wrap = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(feed);

        if show_scroll_bottom {
            let scroll_pill = motion::interactive_outlined(
                div()
                    .id("quant-scroll-to-bottom")
                    .absolute()
                    .bottom(px(10.0))
                    .right(px(14.0))
                    .px(px(9.0))
                    .py(px(4.5))
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_strong))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.chat_pinned_bottom = true;
                            this.chat_autoscroll_frames = 6;
                            this.chat_scroll.scroll_to_bottom();
                            cx.notify();
                        }),
                    )
                    .child("Scroll to bottom ↓"),
                pal.surface_elev,
                pal.border_strong,
                pal,
            );
            feed_wrap = feed_wrap.child(motion::animate_enter_y_elevated(
                "quant-scroll-bottom-in",
                6.0,
                motion::DUR_FAST,
                motion::surface_shadow_md(pal.scheme == ColorScheme::Dark),
                scroll_pill,
            ));
        }

        let approval_card = active_thread.and_then(|t| {
            t.pending_approval
                .as_ref()
                .map(|appr| self.render_quant_pending_approval(&t.id, appr, pal, cx))
        });

        let mut dock = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(6.0))
            .px(px(10.0))
            .pb(px(10.0))
            .pt(px(4.0));

        if let Some(card) = approval_card {
            dock = dock.child(card);
        }

        if let Some(thread) = active_thread
            && let Some(ref parent_id) = thread.parent_thread_id
        {
            dock = dock.child(self.render_provider_subagent_bar(thread, parent_id, pal, cx));
        } else {
            if let Some(thread) = active_thread {
                let child_threads: Vec<&AgentThread> = self
                    .orchestrator
                    .threads
                    .iter()
                    .filter(|t| t.parent_thread_id.as_deref() == Some(thread.id.as_str()))
                    .collect();
                if !child_threads.is_empty() {
                    dock = dock.child(self.render_background_work_banner(&child_threads, pal, cx));
                }
            }
            dock = dock.child(self.render_quant_composer(pal, cx));
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(feed_wrap)
            .child(dock)
            .into_any_element()
    }

    /// T3 Code-modeled live working timeline + real incremental streaming text/thinking/tool readout.
    fn render_t3_live_working_block(
        &self,
        thread: &AgentThread,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hairline = t3_hairline(pal);
        let elapsed_secs = self
            .working_started_at
            .map_or(0, |started| started.elapsed().as_secs());
        let accent = t3_calm_blue(pal);
        let (shimmer_base, shimmer_hi) = t3_shimmer_colors(pal);

        let prov_label = self
            .orchestrator
            .providers
            .iter()
            .find(|p| p.id == thread.provider_id)
            .map_or_else(|| thread.provider_id.clone(), |p| p.label.clone());
        let model_lbl = short_model_label(&self.orchestrator, thread);

        let working_title = if elapsed_secs == 0 {
            "Working…".to_owned()
        } else {
            format!("Working for {elapsed_secs}s")
        };

        let status_caption = self
            .streaming_status
            .clone()
            .or_else(|| {
                self.streaming_tools
                    .last()
                    .map(|(name, ok, summary)| match ok {
                        None => format!("Running tool `{name}`…"),
                        Some(true) => format!("✓ {name}: {summary}"),
                        Some(false) => format!("✗ {name}: {summary}"),
                    })
            })
            .unwrap_or_else(|| format!("Streaming from {prov_label} ({model_lbl})…"));

        let animated_title = div()
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(to_gpui_rgba(pal.fg_bright))
            .child(working_title)
            .with_animation(
                "quant-working-title-wave",
                Animation::new(motion::DUR_SHIMMER)
                    .repeat_synced()
                    .with_easing(|t| motion::breathing_pulse(t, 0.62)),
                |el, alpha| el.opacity(alpha.clamp(0.0, 1.0)),
            );

        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .w_full()
            .pt(px(4.0))
            .pb(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(to_gpui_rgba(hairline))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(motion::pulsing_dot("quant-working-pulse-dot", 7.0, accent))
                            .child(animated_title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .child(provider_logo(&thread.provider_id, 11.0, pal))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                    .child(model_lbl),
                            ),
                    ),
            )
            .child(motion::shimmer_text_bar(
                "quant-working-shimmer-bar",
                0.0,
                2.5,
                shimmer_base,
                shimmer_hi,
            ))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(5.5))
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon(IconKind::Sparkle, 11.5, to_gpui_rgba(accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(status_caption),
                    ),
            );

        if !self.streaming_tools.is_empty() {
            let mut tools_list = div().flex().flex_col().gap(px(3.0));
            for (st_idx, (name, ok_opt, summary)) in
                self.streaming_tools.iter().rev().take(4).rev().enumerate()
            {
                let dot_c = match ok_opt {
                    None => accent,
                    Some(true) => t3_soft_emerald(pal),
                    Some(false) => t3_soft_rose(pal),
                };
                let dot_el: AnyElement = if ok_opt.is_none() {
                    motion::pulsing_dot(
                        SharedString::from(format!("quant-stream-tool-dot-{st_idx}")),
                        5.0,
                        dot_c,
                    )
                    .into_any_element()
                } else {
                    div()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded(px(99.0))
                        .bg(to_gpui_rgba(dot_c))
                        .into_any_element()
                };
                tools_list = tools_list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.surface))
                        .border_1()
                        .border_color(to_gpui_rgba(hairline))
                        .font_family(crate::MONO_FONT)
                        .text_size(px(10.0))
                        .child(dot_el)
                        .child(div().text_color(to_gpui_rgba(pal.fg_bright)).child(name.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(summary.clone()),
                        ),
                );
            }
            block = block.child(tools_list);
        }

        if !self.streaming_turn_thinking.trim().is_empty() {
            block = block.child(
                div()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface))
                    .border_1()
                    .border_color(to_gpui_rgba(hairline))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Reasoning (live)"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(truncate_chars(&self.streaming_turn_thinking, 280)),
                    ),
            );
        }

        if !self.streaming_turn_text.trim().is_empty() {
            block = block.child(render_markdown_message(
                "live-stream",
                &self.streaming_turn_text,
                pal,
                cx,
            ));
        }

        motion::animate_enter_y("quant-live-working-enter", 4.0, motion::DUR_FAST, block)
            .into_any_element()
    }

    fn render_provider_subagent_bar(
        &self,
        thread: &AgentThread,
        parent_id: &str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hairline = t3_hairline(pal);
        let parent_id_owned = parent_id.to_owned();
        let dot_col =
            thread_status_dot_color(thread.status, thread.pending_approval.is_some(), pal);
        let model_meta = format!(
            "{} · {}",
            short_model_label(&self.orchestrator, thread),
            effort_display_label(thread.effort)
        );

        div()
            .p(px(10.0))
            .rounded(px(11.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w(px(0.0))
                            .flex_1()
                            .child(provider_logo(&thread.provider_id, 15.0, pal))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgba(pal.fg_bright))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(truncate_chars(&thread.role, 26)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(model_meta),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(6.5))
                            .h(px(6.5))
                            .flex_shrink_0()
                            .rounded(px(99.0))
                            .bg(to_gpui_rgba(dot_col)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(to_gpui_rgba(hairline))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Runs on its own"),
                    )
                    .child(motion::tactile_active(
                        div()
                            .id("quant-subagent-open-parent")
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(pal.selected_bg))
                                    .border_color(to_gpui_rgba(pal.border_strong))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .cursor_pointer()
                            .whitespace_nowrap()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.orchestrator.active_thread_id = parent_id_owned.clone();
                                    this.quant_panel_view = QuantPanelView::Chat;
                                    cx.notify();
                                }),
                            )
                            .child("← Open parent"),
                        motion::active_tint(pal.bg, pal),
                    )),
            )
            .into_any_element()
    }

    fn render_background_work_banner(
        &self,
        child_threads: &[&AgentThread],
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hairline = t3_hairline(pal);
        let total = child_threads.len();
        let completed = child_threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Completed)
            .count();
        let running = child_threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Working)
            .count();

        let summary_dot = if running > 0 {
            t3_calm_blue(pal)
        } else if completed == total {
            t3_soft_emerald(pal)
        } else {
            t3_soft_amber(pal)
        };

        let status_summary = if running > 0 {
            format!("{running} live · {completed}/{total}")
        } else {
            format!("{completed}/{total} done")
        };

        let mut banner = div()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(9.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_1()
            .border_color(to_gpui_rgba(hairline))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w(px(0.0))
                            .flex_1()
                            .overflow_hidden()
                            .child(if running > 0 {
                                motion::pulsing_dot("quant-bg-work-dot", 6.0, summary_dot)
                                    .into_any_element()
                            } else {
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .flex_shrink_0()
                                    .rounded(px(99.0))
                                    .bg(to_gpui_rgba(summary_dot))
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(format!("{total} TradingAgents Specialists")),
                            ),
                    )
                    .child(motion::tactile_active(
                        div()
                            .id("quant-subagents-details-toggle")
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .flex_shrink_0()
                            .px(px(4.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .hover(move |s| s.text_color(to_gpui_rgba(pal.fg_bright)))
                            .cursor_pointer()
                            .whitespace_nowrap()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.show_subagent_details = !this.show_subagent_details;
                                    cx.notify();
                                }),
                            )
                            .child(status_summary)
                            .child(if self.show_subagent_details {
                                "Details ▾"
                            } else {
                                "Details ▸"
                            }),
                        motion::active_tint(pal.surface_elev, pal),
                    )),
            );

        if self.show_subagent_details {
            let mut rows = div()
                .id("quant-subagents-rows-scroll")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .pt(px(5.0))
                .max_h(px(150.0))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(to_gpui_rgba(hairline));

            for (sub_idx, child) in child_threads.iter().enumerate() {
                let cid = child.id.clone();
                let dot_col =
                    thread_status_dot_color(child.status, child.pending_approval.is_some(), pal);
                let role_label = if child.role.is_empty() {
                    child.title.clone()
                } else {
                    child.role.clone()
                };
                rows = rows.child(motion::tactile_active(
                    div()
                        .id(SharedString::from(format!("quant-subagent-row-{sub_idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .py(px(4.5))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(to_gpui_rgba(pal.bg)))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.orchestrator.active_thread_id = cid.clone();
                                this.quant_panel_view = QuantPanelView::Chat;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .overflow_hidden()
                                .child(provider_logo(&child.provider_id, 13.0, pal))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(truncate_chars(&role_label, 28)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .w(px(5.5))
                                        .h(px(5.5))
                                        .rounded(px(99.0))
                                        .bg(to_gpui_rgba(dot_col)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child("›"),
                                ),
                        ),
                    motion::active_tint(pal.surface_elev, pal),
                ));
            }
            banner = banner.child(motion::animate_enter_y(
                "quant-subagents-body",
                4.0,
                motion::DUR_FAST,
                rows,
            ));
        }

        banner.into_any_element()
    }

    fn render_quant_pending_approval(
        &self,
        thread_id: &str,
        appr: &PendingApproval,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tid_decline = thread_id.to_owned();
        let tid_always = thread_id.to_owned();
        let tid_approve = thread_id.to_owned();
        let title = if appr.command_id.is_empty() {
            appr.title.clone()
        } else {
            appr.command_id.clone()
        };
        let rose_fg = t3_soft_rose(pal);

        let card = div()
            .p(px(11.0))
            .rounded(px(10.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("APPROVAL NEEDED"),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child(title),
            )
            .child(
                div()
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(truncate_chars(&appr.summary, 42)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .pt(px(6.0))
                    .child(motion::tactile_active(
                        div()
                            .id("quant-appr-approve")
                            .w_full()
                            .h(px(28.0))
                            .rounded(px(7.0))
                            .bg(to_gpui_rgba(Rgba8::rgb(59, 130, 246)))
                            .hover(|s| s.bg(to_gpui_rgba(Rgba8::rgb(37, 99, 235))))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let msg = this.orchestrator.respond_to_approval(
                                        &mut this.engine,
                                        &tid_approve,
                                        ApprovalDecision::Accept,
                                    );
                                    this.record_thread_activity(&tid_approve);
                                    this.materialize_pending_snapshots();
                                    this.flush_storage_async(cx);
                                    this.persist_orchestrator();
                                    this.status_banner = msg;
                                    cx.notify();
                                }),
                            )
                            .child("Allow once"),
                        motion::accent_active(Rgba8::rgb(59, 130, 246)),
                    ))
                    .child(motion::tactile_active(
                        div()
                            .id("quant-appr-always")
                            .w_full()
                            .h(px(28.0))
                            .rounded(px(7.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .hover(move |s| s.bg(to_gpui_rgba(pal.selected_bg)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let msg = this.orchestrator.respond_to_approval(
                                        &mut this.engine,
                                        &tid_always,
                                        ApprovalDecision::AcceptForSession,
                                    );
                                    this.record_thread_activity(&tid_always);
                                    this.materialize_pending_snapshots();
                                    this.flush_storage_async(cx);
                                    this.persist_orchestrator();
                                    this.status_banner = msg;
                                    cx.notify();
                                }),
                            )
                            .child("Allow session"),
                        motion::active_tint(pal.bg, pal),
                    ))
                    .child(motion::tactile_active(
                        div()
                            .id("quant-appr-decline")
                            .w_full()
                            .h(px(28.0))
                            .rounded(px(7.0))
                            .bg(to_gpui_rgba(Rgba8::rgba(239, 68, 68, 34)))
                            .hover(|s| s.bg(to_gpui_rgba(Rgba8::rgba(239, 68, 68, 52))))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(rose_fg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let msg = this.orchestrator.respond_to_approval(
                                        &mut this.engine,
                                        &tid_decline,
                                        ApprovalDecision::Decline,
                                    );
                                    this.record_thread_activity(&tid_decline);
                                    this.persist_orchestrator();
                                    this.status_banner = msg;
                                    cx.notify();
                                }),
                            )
                            .child("Decline"),
                        Rgba8::rgba(239, 68, 68, 72),
                    )),
            );

        motion::animate_enter_y(
            SharedString::from(format!("quant-appr-card-{thread_id}")),
            6.0,
            motion::DUR_NORMAL,
            card,
        )
        .into_any_element()
    }

    fn render_quant_composer(&self, pal: ThemePalette, cx: &mut Context<Self>) -> AnyElement {
        let hairline = t3_hairline(pal);
        let is_dark = pal.scheme == ColorScheme::Dark;
        let has_prompt = !self.inputs.get(InputTarget::QuantPrompt).trim().is_empty();

        let mut composer = div()
            .px(px(11.0))
            .py(px(9.0))
            .rounded(px(12.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .flex()
            .flex_col();

        if let Some(ref att) = self.quant_attachment {
            composer = composer.child(
                div()
                    .mb(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(7.0))
                    .py(px(3.5))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .border_1()
                    .border_color(to_gpui_rgba(hairline))
                    .text_size(px(10.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(icon(IconKind::CaptureFrame, 11.0, to_gpui_rgba(pal.fg_muted)))
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(pal.fg))
                                    .whitespace_nowrap()
                                    .child(truncate_chars(att, 26)),
                            ),
                    )
                    .child(motion::tactile_active(
                        div()
                            .id("quant-att-clear")
                            .flex_shrink_0()
                            .px(px(3.0))
                            .rounded(px(4.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .hover(move |s| s.text_color(to_gpui_rgba(pal.fg_bright)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.quant_attachment = None;
                                    cx.notify();
                                }),
                            )
                            .child("×"),
                        motion::active_tint(pal.bg, pal),
                    )),
            );
        }

        let (
            active_prov_id,
            model_short,
            effort,
            fast_mode,
            service_tier,
            ultracode,
            context_window_override,
            perm_mode,
        ) = match self.orchestrator.active_thread() {
            Some(t) => (
                t.provider_id.clone(),
                short_model_label(&self.orchestrator, t),
                t.effort,
                t.fast_mode,
                t.service_tier.clone(),
                t.ultracode,
                t.context_window_override.clone(),
                t.permission_mode,
            ),
            None => (
                self.selected_provider_id.clone(),
                "Neon 4".to_owned(),
                ReasoningEffort::High,
                false,
                "Standard".to_owned(),
                false,
                None,
                RuntimePermissionMode::ApprovalRequired,
            ),
        };

        let shield_col = match perm_mode {
            RuntimePermissionMode::PlanOnly => t3_calm_blue(pal),
            RuntimePermissionMode::ApprovalRequired => pal.fg_muted,
            RuntimePermissionMode::AutoAcceptEdits => t3_soft_amber(pal),
            RuntimePermissionMode::FullAccess => t3_soft_emerald(pal),
        };

        let is_working = self
            .orchestrator
            .active_thread()
            .is_some_and(|t| t.status == ThreadStatus::Working);
        let send_bg = if is_working {
            t3_soft_rose(pal)
        } else if has_prompt {
            pal.fg_bright
        } else if is_dark {
            Rgba8::from_hex(0x2A2C33)
        } else {
            pal.selected_bg
        };
        let send_fg = if is_working {
            Rgba8::from_hex(0xFFFFFF)
        } else if has_prompt {
            pal.bg
        } else {
            pal.fg_muted
        };

        let mut model_trigger = motion::tactile_active(
            div()
                .id("quant-model-btn")
                .flex()
                .items_center()
                .gap(px(4.5))
                .px(px(5.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .hover(move |s| s.bg(to_gpui_rgba(pal.selected_bg)))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        toggle_popover(this, PopoverKind::QuantModelMenu, cx);
                    }),
                )
                .child(provider_logo(&active_prov_id, 13.0, pal))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(pal.fg))
                        .child(model_short),
                )
                .child(render_effort_indicator(effort, pal)),
            motion::active_tint(pal.surface_elev, pal),
        );

        if service_tier.eq_ignore_ascii_case("ultrafast") {
            let bolt_col = to_gpui_rgba(t3_soft_amber(pal));
            model_trigger = model_trigger.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(0.5))
                    .flex_shrink_0()
                    .child(icon(IconKind::Bolt, 9.5, bolt_col))
                    .child(icon(IconKind::Bolt, 9.5, bolt_col)),
            );
        } else if fast_mode || service_tier.eq_ignore_ascii_case("fast") {
            model_trigger = model_trigger.child(icon(
                IconKind::Bolt,
                9.5,
                to_gpui_rgba(t3_soft_amber(pal)),
            ));
        }

        if ultracode {
            model_trigger = model_trigger.child(
                div()
                    .flex_shrink_0()
                    .px(px(3.0))
                    .rounded(px(3.5))
                    .bg(to_gpui_rgba(pal.bg))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(t3_calm_blue(pal)))
                    .child("⇄"),
            );
        }

        if let Some(ref cw) = context_window_override {
            model_trigger = model_trigger.child(
                div()
                    .flex_shrink_0()
                    .px(px(3.5))
                    .py(px(0.5))
                    .rounded(px(3.5))
                    .bg(to_gpui_rgba(pal.bg))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(cw.clone()),
            );
        }

        let queued_prompts: Vec<String> = self
            .orchestrator
            .active_thread()
            .map(|t| t.queued_prompts.clone())
            .unwrap_or_default();
        let ac_items = composer_autocomplete_items(self);
        let ac_selected = if ac_items.is_empty() {
            0
        } else {
            self.composer_autocomplete_idx
                .min(ac_items.len().saturating_sub(1))
        };

        // Estimate session context tokens (replaced by exact streamed/thread usage when available)
        let thread_usage = self
            .orchestrator
            .active_thread()
            .and_then(|t| t.token_usage);
        let est_tokens: u64 = self.last_stream_usage.or(thread_usage).map_or_else(
            || {
                let chars: usize = self
                    .orchestrator
                    .active_thread()
                    .map_or(0, |t| {
                        t.entries
                            .iter()
                            .map(|e| e.text.len() + e.thinking.as_ref().map_or(0, String::len))
                            .sum()
                    });
                (chars as u64 / 4).saturating_add(
                    self.inputs.get(InputTarget::QuantPrompt).len() as u64 / 4,
                )
            },
            |(inp, out)| inp.saturating_add(out),
        );
        let token_pill = if est_tokens >= 1_000 {
            format!("{:.1}k tok", (est_tokens as f64) / 1_000.0)
        } else {
            format!("{est_tokens} tok")
        };

        let mut outer = div().flex().flex_col().gap(px(5.0)).w_full();

        // Live `/` slash-command and `@` symbol autocomplete popup above composer
        if !ac_items.is_empty() && self.focused_input == Some(InputTarget::QuantPrompt) {
            let mut popup = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(5.0))
                .rounded(px(9.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_strong));
            for (idx, item) in ac_items.into_iter().enumerate() {
                let is_sel = idx == ac_selected;
                let row_bg = if is_sel { pal.selected_bg } else { pal.bg };
                let badge_col = match item.kind {
                    ComposerAutocompleteKind::Slash => pal.quant_text,
                    ComposerAutocompleteKind::Mention => t3_calm_blue(pal),
                };
                let item_clone = item.clone();
                popup = popup.child(motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("quant-ac-{idx}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(7.0))
                        .py(px(4.5))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(row_bg))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                apply_composer_autocomplete(this, &item_clone);
                                this.focused_input = Some(InputTarget::QuantPrompt);
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(badge_col))
                                .child(item.label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(10.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(item.detail),
                        ),
                    row_bg,
                    pal,
                ));
            }
            outer = outer.child(motion::animate_enter_y_elevated(
                "quant-ac-popup-in",
                6.0,
                motion::DUR_FAST,
                motion::surface_shadow_lg(is_dark),
                popup,
            ));
        }

        // Queued prompts indicator strip (when user sends while a turn is working)
        if !queued_prompts.is_empty() {
            let mut q_box = div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(to_gpui_rgba(pal.surface))
                .border_1()
                .border_color(to_gpui_rgba(hairline))
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(t3_soft_amber(pal)))
                        .child(format!("Queued ({})", queued_prompts.len())),
                );
            for (q_idx, qp) in queued_prompts.into_iter().enumerate() {
                q_box = q_box.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .text_size(px(10.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .child(truncate_chars(&qp, 34)),
                        )
                        .child(motion::tactile_active(
                            div()
                                .id(SharedString::from(format!("quant-q-rm-{q_idx}")))
                                .px(px(3.0))
                                .rounded(px(4.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .hover(move |s| s.text_color(to_gpui_rgba(pal.fg_bright)))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(t) = this.orchestrator.active_thread_mut()
                                            && q_idx < t.queued_prompts.len()
                                        {
                                            let _ = t.queued_prompts.remove(q_idx);
                                            this.persist_orchestrator();
                                            cx.notify();
                                        }
                                    }),
                                )
                                .child("×"),
                            motion::active_tint(pal.surface, pal),
                        )),
                );
            }
            outer = outer.child(q_box);
        }

        let composer_focused = self.focused_input == Some(InputTarget::QuantPrompt);
        let focus_accent = t3_calm_blue(pal);
        let base_border = to_gpui_rgba(pal.border);
        let focus_border = to_gpui_rgba(focus_accent);

        let composer_el = composer
            .child(render_borderless_input(
                self,
                "quant-prompt-input",
                InputTarget::QuantPrompt,
                "Ask anything · /swarm, @symbols",
                pal,
                cx,
            ))
            .child(
                div()
                    .mt(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(motion::tactile_active(
                                div()
                                    .id("quant-attach-btn")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(15.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .hover(move |s| {
                                        s.bg(to_gpui_rgba(pal.selected_bg))
                                            .text_color(to_gpui_rgba(pal.fg_bright))
                                    })
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            toggle_popover(
                                                this,
                                                PopoverKind::QuantAttachmentsMenu,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child("+"),
                                motion::active_tint(pal.surface_elev, pal),
                            ))
                            .child(motion::tactile_active(
                                div()
                                    .id("quant-perm-btn")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(move |s| s.bg(to_gpui_rgba(pal.selected_bg)))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            toggle_popover(
                                                this,
                                                PopoverKind::QuantPermissionsMenu,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(icon(IconKind::Shield, 13.0, to_gpui_rgba(shield_col))),
                                motion::active_tint(pal.surface_elev, pal),
                            ))
                            .child(
                                div()
                                    .px(px(4.0))
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(9.0))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .whitespace_nowrap()
                                    .child(token_pill),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_w(px(0.0))
                            .child(model_trigger)
                            .when(is_working && has_prompt, |el| {
                                el.child(motion::interactive_outlined(
                                    div()
                                        .id("quant-queue-btn")
                                        .px(px(6.0))
                                        .h(px(22.0))
                                        .rounded(px(5.0))
                                        .bg(to_gpui_rgba(pal.bg))
                                        .border_1()
                                        .border_color(to_gpui_rgba(pal.border))
                                        .flex()
                                        .items_center()
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                submit_input(this, InputTarget::QuantPrompt, cx);
                                            }),
                                        )
                                        .child("Queue"),
                                    pal.bg,
                                    pal.border,
                                    pal,
                                ))
                            })
                            .child(motion::interactive_primary_btn(
                                div()
                                    .id("quant-send-btn")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .flex_shrink_0()
                                    .rounded(px(99.0))
                                    .bg(to_gpui_rgba(send_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(send_fg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let active_working = this
                                                .orchestrator
                                                .active_thread()
                                                .is_some_and(|t| t.status == ThreadStatus::Working);
                                            if active_working {
                                                this.cancel_active_turn(cx);
                                            } else {
                                                submit_input(this, InputTarget::QuantPrompt, cx);
                                            }
                                        }),
                                    )
                                    .child(if is_working { "■" } else { "↑" }),
                                send_bg,
                            )),
                    ),
            )
            .with_spring(
                "quant-composer-focus-spring",
                SpringAnimation::new(motion::SPRING_FOCUS)
                    .to(composer_focused)
                    .with_epsilon(0.004),
                move |el, phase: AnimationPhase| {
                    let border_col = phase.interpolate_clamped(base_border, focus_border);
                    let glow_alpha =
                        phase.interpolate_clamped(0.0_f32, if is_dark { 0.30 } else { 0.22 });
                    el.border_color(border_col)
                        .shadow(motion::focus_ring_shadow(focus_accent, glow_alpha))
                },
            );

        outer.child(composer_el).into_any_element()
    }

    fn render_quant_swarm_subview(&self, pal: ThemePalette, cx: &mut Context<Self>) -> AnyElement {
        let active_id = self.orchestrator.active_thread_id.as_str();
        let hairline = t3_hairline(pal);
        let is_dark = pal.scheme == ColorScheme::Dark;
        let sym = self
            .engine
            .active_symbol()
            .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
        let sym_mono = two_letter_monogram(&sym, "BT");
        let done_count = self
            .orchestrator
            .threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Completed)
            .count();

        let top_row = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .pt(px(10.0))
            .pb(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Threads"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(motion::tactile_active(
                        div()
                            .id("threads-new-btn")
                            .px(px(4.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    create_new_quant_thread(this, cx);
                                }),
                            )
                            .child("+ New"),
                        motion::active_tint(pal.bg, pal),
                    ))
                    .child(motion::tactile_active(
                        div()
                            .id("swarm-spawn-3-btn")
                            .px(px(4.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    spawn_quant_swarm(this, cx);
                                }),
                            )
                            .child("+ Swarm"),
                        motion::active_tint(pal.bg, pal),
                    )),
            );

        let thread_query = self
            .inputs
            .get(InputTarget::ThreadSearch)
            .trim()
            .to_lowercase();
        let archived_count = self
            .orchestrator
            .threads
            .iter()
            .filter(|t| self.archived_threads.contains(&t.id))
            .count();

        let search_row = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .px(px(10.0))
            .pb(px(6.0))
            .child(render_compact_input(
                self,
                "in-thread-search",
                InputTarget::ThreadSearch,
                "Filter threads...",
                pal,
                cx,
            ))
            .when(archived_count > 0 || self.show_archived_threads, |el| {
                let showing_arch = self.show_archived_threads;
                let arch_bg = if showing_arch {
                    pal.selected_bg
                } else {
                    pal.surface_elev
                };
                el.child(motion::interactive_pill(
                    div()
                        .id("threads-toggle-archived")
                        .px(px(6.0))
                        .h(px(24.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(arch_bg))
                        .flex()
                        .items_center()
                        .text_size(px(9.5))
                        .text_color(to_gpui_rgba(if showing_arch {
                            pal.fg_bright
                        } else {
                            pal.fg_muted
                        }))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.show_archived_threads = !this.show_archived_threads;
                                cx.notify();
                            }),
                        )
                        .child(format!("Arch ({archived_count})")),
                    arch_bg,
                    pal,
                ))
            });

        let mut list = div()
            .id("quant-swarm-workers-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .px(px(8.0))
            .py(px(2.0))
            .gap(px(2.0))
            .overflow_y_scroll();

        let mut ordered_threads: Vec<&AgentThread> = self
            .orchestrator
            .threads
            .iter()
            .filter(|t| {
                let is_arch = self.archived_threads.contains(&t.id);
                if is_arch != self.show_archived_threads {
                    return false;
                }
                thread_query.is_empty()
                    || t.title.to_lowercase().contains(&thread_query)
                    || t.role.to_lowercase().contains(&thread_query)
                    || t.provider_id.to_lowercase().contains(&thread_query)
            })
            .collect();
        ordered_threads.sort_by_key(|t| !self.pinned_threads.contains(&t.id));

        let total_threads_count = self.orchestrator.threads.len();
        for (idx, thread) in ordered_threads.into_iter().enumerate() {
            let is_active = thread.id == active_id;
            let is_worker = thread.parent_thread_id.is_some();
            let is_pinned = self.pinned_threads.contains(&thread.id);
            let is_archived = self.archived_threads.contains(&thread.id);
            let is_renaming = self.renaming_thread_id.as_deref() == Some(thread.id.as_str());
            let tid_open = thread.id.clone();
            let tid_pin = thread.id.clone();
            let tid_ren = thread.id.clone();
            let title_ren = thread.title.clone();
            let tid_arch = thread.id.clone();
            let tid_del = thread.id.clone();

            let (chip_text, chip_bg, chip_fg) = if is_worker {
                (
                    "SW".to_owned(),
                    if is_dark {
                        Rgba8::rgba(56, 189, 248, 26)
                    } else {
                        pal.surface_elev
                    },
                    if is_dark {
                        Rgba8::rgb(125, 211, 252)
                    } else {
                        pal.fg_soft
                    },
                )
            } else {
                (
                    sym_mono.clone(),
                    if is_dark {
                        Rgba8::rgba(129, 140, 248, 28)
                    } else {
                        pal.surface_elev
                    },
                    if is_dark {
                        Rgba8::rgb(165, 180, 252)
                    } else {
                        pal.fg_soft
                    },
                )
            };

            let status_el: AnyElement = if thread.pending_approval.is_some()
                || thread.status == ThreadStatus::NeedsApproval
            {
                let amber = t3_soft_amber(pal);
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.5))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(amber))
                    .whitespace_nowrap()
                    .child(icon(IconKind::Shield, 10.0, to_gpui_rgba(amber)))
                    .child("Approval")
                    .into_any_element()
            } else if thread.status == ThreadStatus::Completed {
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(t3_soft_emerald(pal)))
                    .whitespace_nowrap()
                    .child("✓ Done")
                    .into_any_element()
            } else if thread.status == ThreadStatus::Working {
                let blue = t3_calm_blue(pal);
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(blue))
                    .whitespace_nowrap()
                    .child(motion::pulsing_dot(
                        SharedString::from(format!("thr-working-dot-{}", thread.id)),
                        5.0,
                        blue,
                    ))
                    .child("Working")
                    .into_any_element()
            } else {
                let age_label = self
                    .thread_last_activity
                    .get(&thread.id)
                    .map_or_else(|| "now".to_owned(), |ts| format_elapsed_age(ts.elapsed()));
                div()
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .whitespace_nowrap()
                    .child(age_label)
                    .into_any_element()
            };

            let role_meta = format!(
                "↳ {} · {}",
                short_provider_name(&thread.provider_id),
                short_model_label(&self.orchestrator, thread)
            );
            let thr_row_bg = if is_active { pal.surface_elev } else { pal.bg };
            let thr_group = SharedString::from(format!("quant-thr-row-{idx}"));

            list = list.child(motion::tactile_active(
                div()
                    .id(SharedString::from(format!("swarm-open-thr-{idx}")))
                    .group(thr_group.clone())
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(to_gpui_rgba(thr_row_bg))
                    .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
                    .flex()
                    .flex_col()
                    .gap(px(3.5))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.orchestrator.active_thread_id = tid_open.clone();
                            this.quant_panel_view = QuantPanelView::Chat;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .w(px(16.0))
                                            .h(px(16.0))
                                            .flex_shrink_0()
                                            .rounded(px(4.0))
                                            .bg(to_gpui_rgba(chip_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(8.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgba(chip_fg))
                                            .child(chip_text),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .whitespace_nowrap()
                                            .child(sym.clone()),
                                    ),
                            )
                            .child(status_el),
                    )
                    .child(if is_renaming {
                        render_compact_input(
                            self,
                            "in-thread-rename",
                            InputTarget::ThreadRename,
                            "Thread title...",
                            pal,
                            cx,
                        )
                        .into_any_element()
                    } else {
                        div()
                            .text_size(px(12.5))
                            .font_weight(if is_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(format!(
                                "{}{}",
                                if is_pinned { "★ " } else { "" },
                                truncate_chars(&thread.title, 28)
                            ))
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(role_meta),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .flex_shrink_0()
                                    .when(!is_active, |el| {
                                        el.invisible().group_hover(thr_group, |s| s.visible())
                                    })
                                    .child(motion::tactile_active(
                                        div()
                                            .id(SharedString::from(format!("thr-pin-{idx}")))
                                            .px(px(3.0))
                                            .rounded(px(3.0))
                                            .text_size(px(10.0))
                                            .text_color(to_gpui_rgba(if is_pinned {
                                                pal.flare_warm
                                            } else {
                                                pal.fg_muted
                                            }))
                                            .hover(move |s| s.bg(to_gpui_rgba(pal.bg)))
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if !this.pinned_threads.remove(&tid_pin) {
                                                        this.pinned_threads
                                                            .insert(tid_pin.clone());
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                            .child("★"),
                                        motion::active_tint(pal.bg, pal),
                                    ))
                                    .child(motion::tactile_active(
                                        div()
                                            .id(SharedString::from(format!("thr-ren-{idx}")))
                                            .px(px(3.0))
                                            .rounded(px(3.0))
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .hover(move |s| {
                                                s.bg(to_gpui_rgba(pal.bg))
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                            })
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.renaming_thread_id =
                                                        Some(tid_ren.clone());
                                                    this.inputs.set(
                                                        InputTarget::ThreadRename,
                                                        title_ren.clone(),
                                                    );
                                                    this.focused_input =
                                                        Some(InputTarget::ThreadRename);
                                                    cx.notify();
                                                }),
                                            )
                                            .child("✎"),
                                        motion::active_tint(pal.bg, pal),
                                    ))
                                    .child(motion::tactile_active(
                                        div()
                                            .id(SharedString::from(format!("thr-arch-{idx}")))
                                            .px(px(3.0))
                                            .rounded(px(3.0))
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .hover(move |s| {
                                                s.bg(to_gpui_rgba(pal.bg))
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                            })
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if !this.archived_threads.remove(&tid_arch) {
                                                        this.archived_threads
                                                            .insert(tid_arch.clone());
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                            .child(if is_archived { "↩" } else { "▤" }),
                                        motion::active_tint(pal.bg, pal),
                                    ))
                                    .when(total_threads_count > 1, |el| {
                                        el.child(motion::tactile_active(
                                            div()
                                                .id(SharedString::from(format!("thr-del-{idx}")))
                                                .px(px(3.0))
                                                .rounded(px(3.0))
                                                .text_size(px(10.0))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .hover(move |s| {
                                                    s.bg(to_gpui_rgba(pal.bg))
                                                        .text_color(to_gpui_rgba(t3_soft_rose(pal)))
                                                })
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.delete_quant_thread(&tid_del, cx);
                                                    }),
                                                )
                                                .child("×"),
                                            motion::active_tint(pal.bg, pal),
                                        ))
                                    }),
                            ),
                    ),
                motion::active_tint(thr_row_bg, pal),
            ));
        }

        let footer = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(8.0))
            .border_t_1()
            .border_color(to_gpui_rgba(hairline))
            .child(motion::tactile_active(
                div()
                    .id("threads-settled-row")
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.0))
                    .py(px(2.5))
                    .rounded(px(4.0))
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .hover(move |s| {
                        s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.quant_panel_view = QuantPanelView::Workflows;
                            cx.notify();
                        }),
                    )
                    .child("Settled")
                    .child(format!("{done_count}  ›")),
                motion::active_tint(pal.bg, pal),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(motion::tactile_active(
                        div()
                            .id("threads-agents-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    toggle_popover(this, PopoverKind::ConnectAgentModal, cx);
                                }),
                            )
                            .child(icon(IconKind::Agents, 13.0, to_gpui_rgba(pal.fg_muted))),
                        motion::active_tint(pal.bg, pal),
                    ))
                    .child(motion::tactile_active(
                        div()
                            .id("swarm-open-workflows-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    toggle_popover(this, PopoverKind::WorkflowsModal, cx);
                                }),
                            )
                            .child(icon(IconKind::Workflow, 13.0, to_gpui_rgba(pal.fg_muted))),
                        motion::active_tint(pal.bg, pal),
                    ))
                    .child(motion::tactile_active(
                        div()
                            .id("threads-options-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(to_gpui_rgba(pal.surface_elev)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    toggle_popover(this, PopoverKind::QuantChatOptionsMenu, cx);
                                }),
                            )
                            .child(icon(IconKind::MoreDots, 13.0, to_gpui_rgba(pal.fg_muted))),
                        motion::active_tint(pal.bg, pal),
                    )),
            );

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(top_row)
            .child(search_row)
            .child(list)
            .child(footer)
            .into_any_element()
    }

    fn render_quant_workflows_subview(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let counts = self.orchestrator.counts();
        let hairline = t3_hairline(pal);
        let amber = t3_soft_amber(pal);
        let blue = t3_calm_blue(pal);
        let rose = t3_soft_rose(pal);

        let top_row = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .pt(px(10.0))
            .pb(px(8.0))
            .border_b_1()
            .border_color(to_gpui_rgba(hairline))
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(if counts.needs_you > 0 {
                        format!("Runs · {} waiting", counts.needs_you)
                    } else {
                        format!("Runs · {}", counts.total)
                    }),
            )
            .child(motion::tactile_active(
                div()
                    .id("runs-expand-inbox-btn")
                    .px(px(4.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .text_size(px(11.0))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .hover(move |s| {
                        s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                    })
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.active_popover = Some(PopoverKind::WorkflowsModal);
                            cx.notify();
                        }),
                    )
                    .child("Open Workflows ›"),
                motion::active_tint(pal.bg, pal),
            ));

        let mut list = div()
            .id("quant-workflows-runs-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll();

        for (r_idx, run) in self.orchestrator.runs.iter().enumerate() {
            let needs_you = run.needs_you();
            let phase = run.phase_text();
            let run_id_open = run.run_id.clone();
            let chip_mono = two_letter_monogram(&run.symbol, "WF");

            let mut row = div()
                .px(px(12.0))
                .py(px(11.0))
                .border_b_1()
                .border_color(to_gpui_rgba(hairline))
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(motion::interactive_row(
                    div()
                        .id(SharedString::from(format!("runs-card-hdr-{r_idx}")))
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(4.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.selected_workflow_run_id = run_id_open.clone();
                                this.active_popover = Some(PopoverKind::WorkflowsModal);
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(7.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .mt(px(1.5))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .flex_shrink_0()
                                        .rounded(px(4.0))
                                        .bg(to_gpui_rgba(pal.surface_elev))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(8.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(chip_mono),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(run.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(run.updated_at.clone()),
                        ),
                    pal.bg,
                    pal,
                ))
                .child(render_workflow_progress_track(run, pal))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(if needs_you { amber } else { pal.fg_muted }))
                                .child(phase),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(format!("{}/{}", run.done_steps(), run.steps.len())),
                        ),
                );

            if let Some(q) = run.questions.first() {
                let allow_choice = q
                    .choices
                    .iter()
                    .find(|c| c.tone == "primary")
                    .or_else(|| q.choices.first());
                let dismiss_choice = q
                    .choices
                    .iter()
                    .find(|c| c.tone == "danger")
                    .or_else(|| q.choices.last())
                    .filter(|c| allow_choice.is_none_or(|a| a.id != c.id));

                let mut actions_left = div().flex().items_center().gap(px(8.0));
                if let Some(ch) = allow_choice {
                    let run_id_ans = run.run_id.clone();
                    let q_name_ans = q.name.clone();
                    let choice_id_ans = ch.id.clone();
                    actions_left = actions_left.child(motion::tactile_active(
                        div()
                            .id(SharedString::from(format!("runs-q-{r_idx}-allow")))
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(blue))
                            .hover(move |s| {
                                s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                                    .text_color(to_gpui_rgba(Rgba8::rgb(96, 165, 250)))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let msg = this.orchestrator.answer_workflow_question(
                                        &mut this.engine,
                                        &run_id_ans,
                                        &q_name_ans,
                                        &choice_id_ans,
                                        None,
                                    );
                                    this.status_banner = msg;
                                    cx.notify();
                                }),
                            )
                            .child("Allow once"),
                        motion::active_tint(pal.bg, pal),
                    ));
                }

                if let Some(ch) = dismiss_choice {
                    let run_id_ans = run.run_id.clone();
                    let q_name_ans = q.name.clone();
                    let choice_id_ans = ch.id.clone();
                    actions_left = actions_left.child(motion::interactive_pill(
                        div()
                            .id(SharedString::from(format!("runs-q-{r_idx}-dismiss")))
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(rose))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let msg = this.orchestrator.answer_workflow_question(
                                        &mut this.engine,
                                        &run_id_ans,
                                        &q_name_ans,
                                        &choice_id_ans,
                                        None,
                                    );
                                    this.status_banner = msg;
                                    cx.notify();
                                }),
                            )
                            .child("Dismiss"),
                        pal.bg,
                        pal,
                    ));
                }

                let run_id_modal = run.run_id.clone();
                if let Some(ref qmeta) = q.quant_meta {
                    row = row.child(render_quant_decision_meta_block(qmeta, pal));
                }
                row = row
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(q.prompt.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .pt(px(2.0))
                            .child(actions_left)
                            .child(motion::tactile_active(
                                div()
                                    .id(SharedString::from(format!("runs-open-wf-{r_idx}")))
                                    .px(px(4.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .hover(move |s| {
                                        s.bg(to_gpui_rgba(motion::hover_tint(pal.bg, pal)))
                                            .text_color(to_gpui_rgba(pal.fg_bright))
                                    })
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.selected_workflow_run_id = run_id_modal.clone();
                                            this.active_popover =
                                                Some(PopoverKind::WorkflowsModal);
                                            cx.notify();
                                        }),
                                    )
                                    .child("Open Workflows ›"),
                                motion::active_tint(pal.bg, pal),
                            )),
                    );
            } else if let Some(ref detail) = run.detail {
                row = row.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(truncate_chars(detail, 88)),
                );
            }

            list = list.child(row);
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(top_row)
            .child(list)
            .into_any_element()
    }

    /// Far-right vertical 48px icon rail matching Vela's `quant-side-rail` top-to-bottom.
    pub(crate) fn render_far_right_rail(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = self.engine.workspace.right_dock_open;
        let active = self.engine.workspace.inspector_tab;
        let bot_open = self.engine.workspace.bottom_open;
        let settings_open = self.show_settings_modal
            || self.active_popover == Some(PopoverKind::ChartSettingsModal);

        let rail_btn = |id: &'static str,
                        kind: IconKind,
                        selected: bool,
                        tab_key: &'static str,
                        cx: &mut Context<Self>| {
            let bg = if selected {
                to_gpui_rgba(pal.fg_bright)
            } else {
                to_gpui_rgba(pal.bg)
            };
            let fg = if selected {
                to_gpui_rgba(pal.bg)
            } else {
                to_gpui_rgba(pal.fg_muted)
            };
            motion::interactive_icon_btn(
                div()
                    .id(id)
                    .w(px(34.0))
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .bg(bg)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command(
                                "inspector:set",
                                json!({ "tab": tab_key, "toggle": true }),
                                cx,
                            );
                        }),
                    )
                    .child(icon(kind, 16.0, fg)),
                selected,
                pal,
            )
        };

        let trading_rail_btn = {
            let base_btn = div()
                .id("rail-trading-panel")
                .w(px(34.0))
                .h(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .bg(to_gpui_rgba(if bot_open {
                    pal.fg_bright
                } else {
                    pal.surface_elev
                }))
                .border_1()
                .border_color(to_gpui_rgba(if bot_open {
                    pal.fg_bright
                } else {
                    pal.border
                }))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.dispatch_command(
                            "bottom:set",
                            json!({ "open": !bot_open }),
                            cx,
                        );
                    }),
                )
                .child(icon(
                    IconKind::BottomDrawer,
                    16.0,
                    to_gpui_rgba(if bot_open { pal.bg } else { pal.fg_bright }),
                ));
            if bot_open {
                motion::interactive_icon_btn(base_btn, true, pal)
            } else {
                motion::interactive_outlined(base_btn, pal.surface_elev, pal.border, pal)
            }
        };

        div()
            .id("far-right-rail")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .w(px(48.0))
            .h_full()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .bg(to_gpui_rgba(pal.bg))
            .border_l_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .h(px(39.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_b_1()
                    .border_color(to_gpui_rgba(pal.chrome_line))
                    .child(motion::interactive_icon_btn(
                        div()
                            .id("rail-screenshot")
                            .w(px(34.0))
                            .h(px(30.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.export_snapshot_png(cx);
                                }),
                            )
                            .child(icon(IconKind::Camera, 16.0, to_gpui_rgba(pal.fg_muted))),
                        false,
                        pal,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .py(px(8.0))
                    .gap(px(5.0))
                    .child(rail_btn(
                        "rail-watchlist",
                        IconKind::Watchlist,
                        open && active == InspectorTab::Watchlist,
                        "watchlist",
                        cx,
                    ))
                    .child(rail_btn(
                        "rail-alerts",
                        IconKind::Bell,
                        open && active == InspectorTab::Alerts,
                        "alerts",
                        cx,
                    ))
                    .child(rail_btn(
                        "rail-order-panel",
                        IconKind::OrderPanel,
                        open && active == InspectorTab::OrderPanel,
                        "trading",
                        cx,
                    ))
                    .child(rail_btn(
                        "rail-orderbook",
                        IconKind::OrderBook,
                        open && active == InspectorTab::OrderBook,
                        "orderbook",
                        cx,
                    ))
                    .child(rail_btn(
                        "rail-journal",
                        IconKind::Journal,
                        open && active == InspectorTab::Journal,
                        "journal",
                        cx,
                    ))
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(1.0))
                            .my(px(4.0))
                            .bg(to_gpui_rgba(pal.border)),
                    )
                    .child(rail_btn(
                        "rail-pine",
                        IconKind::Code,
                        open && active == InspectorTab::PineEditor,
                        "pine",
                        cx,
                    )),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .py(px(6.0))
                    .gap(px(5.0))
                    .child(rail_btn(
                        "rail-objects",
                        IconKind::Layers,
                        open && active == InspectorTab::ObjectTree,
                        "objects",
                        cx,
                    ))
                    .child(rail_btn(
                        "rail-data",
                        IconKind::DataWindow,
                        open && active == InspectorTab::DataWindow,
                        "data",
                        cx,
                    ))
                    .child(rail_btn(
                        "rail-tables",
                        IconKind::Tables,
                        open && active == InspectorTab::Tables,
                        "tables",
                        cx,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(5.0))
                    .border_t_1()
                    .border_color(to_gpui_rgba(pal.chrome_line))
                    .child(trading_rail_btn)
                    .child(motion::interactive_icon_btn(
                        div()
                            .id("rail-settings")
                            .w(px(34.0))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.0))
                            .bg(to_gpui_rgba(if settings_open {
                                pal.fg_bright
                            } else {
                                pal.bg
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.show_settings_modal = false;
                                    toggle_popover(this, PopoverKind::ChartSettingsModal, cx);
                                    this.dispatch_command(
                                        "chart:openSettings",
                                        json!({ "section": "symbol" }),
                                        cx,
                                    );
                                }),
                            )
                            .child(icon(
                                IconKind::Settings,
                                16.0,
                                to_gpui_rgba(if settings_open { pal.bg } else { pal.fg_muted }),
                            )),
                        settings_open,
                        pal,
                    )),
            )
    }

    /// Right dock (`#quant-widgets`, `296px` wide, or `460px` when Pine Editor is maximized).
    pub(crate) fn render_right_dock(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = self.engine.workspace.inspector_tab;
        let dock_w = if tab == InspectorTab::PineEditor && self.pine_maximized {
            460.0
        } else {
            296.0
        };
        let tab_key: u64 = match tab {
            InspectorTab::OrderBook => 1,
            InspectorTab::Watchlist => 2,
            InspectorTab::OrderPanel => 3,
            InspectorTab::Alerts => 4,
            InspectorTab::Journal => 5,
            InspectorTab::PineEditor => 6,
            InspectorTab::ObjectTree => 7,
            InspectorTab::DataWindow => 8,
            InspectorTab::Tables => 9,
        };
        let body = match tab {
            InspectorTab::OrderBook => self.render_orderbook_panel(pal, cx).into_any_element(),
            InspectorTab::Watchlist => self.render_watchlist_panel(pal, cx).into_any_element(),
            InspectorTab::OrderPanel => self.render_order_panel(pal, cx).into_any_element(),
            InspectorTab::Alerts => self.render_alerts_panel(pal, cx).into_any_element(),
            InspectorTab::Journal => self.render_journal_panel(pal, cx).into_any_element(),
            InspectorTab::PineEditor => self.render_pine_panel(pal, cx).into_any_element(),
            InspectorTab::ObjectTree => self.render_object_tree_panel(pal, cx).into_any_element(),
            InspectorTab::DataWindow => self.render_data_window_panel(pal, cx).into_any_element(),
            InspectorTab::Tables => self.render_tables_panel(pal, cx).into_any_element(),
        };

        let inner = motion::animate_fade(
            ("right-dock-tab", tab_key),
            motion::DUR_FAST,
            div()
                .flex()
                .flex_col()
                .w_full()
                .min_w(px(296.0))
                .h_full()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(body),
        );

        motion::spring_width_container(
            "right-dock-spring",
            0.0,
            dock_w,
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .h_full()
                .min_h(px(0.0))
                .overflow_hidden()
                .bg(to_gpui_rgba(pal.bg))
                .border_l_1()
                .border_color(to_gpui_rgba(pal.chrome_line))
                .child(inner),
        )
    }

    /// Full Vela Order Book (`Book | DOM | Trades`) with real venue filter, real tick grouping,
    /// click-to-fill limit price, 6-column DOM ladder, and Trades pause + 1m Buy/Sell meter.
    fn render_orderbook_panel(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sym = self.engine.active_symbol();
        let sym_short = sym
            .as_ref()
            .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
        let (base_ccy, quote_ccy) = split_base_quote(&sym_short);
        let cfg = self.engine.workspace.orderbook_config.clone();
        let sub = self.engine.workspace.orderbook_subtab;
        let book_view = sym.as_ref().and_then(|s| self.build_filtered_grouped_book(s));
        let unit_ccy = if cfg.size_in_quote {
            quote_ccy.clone()
        } else {
            base_ccy.clone()
        };

        let venue_text = book_view.as_ref().map_or_else(
            || match cfg.venue_filter.as_deref() {
                Some("binance") => "Binance · connecting…".to_owned(),
                Some("bybit") => "Bybit · connecting…".to_owned(),
                Some("okx") => "OKX · connecting…".to_owned(),
                Some("kraken") => "Kraken · connecting…".to_owned(),
                Some("coinbase") => "Coinbase · connecting…".to_owned(),
                Some(other) => format!("{} · connecting…", other.to_uppercase()),
                None => "Combined · 5-Venue NBBO".to_owned(),
            },
            |b| b.venue_label.clone(),
        );

        let top_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(39.0))
            .px(px(9.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .child(motion::interactive_pill(
                div()
                    .id("ob-venue-btn")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(5.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            toggle_popover(this, PopoverKind::OrderBookVenueMenu, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(99.0))
                            .bg(to_gpui_rgba(pal.up)),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(venue_text),
                    )
                    .child(icon(IconKind::ChevronDown, 10.0, to_gpui_rgba(pal.fg_muted)))
                    .child(icon(IconKind::InfoCircle, 11.0, to_gpui_rgba(pal.fg_muted))),
                pal.bg,
                pal,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(motion::interactive_outlined(
                        div()
                            .id("ob-tick-btn")
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border_faint))
                            .font_family(crate::MONO_FONT)
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    toggle_popover(this, PopoverKind::OrderBookTickMenu, cx);
                                }),
                            )
                            .child(format_tick_chip(cfg.tick_group))
                            .child(icon(IconKind::ChevronDown, 9.0, to_gpui_rgba(pal.fg_muted))),
                        pal.surface_elev,
                        pal.border_faint,
                        pal,
                    ))
                    .child(motion::interactive_icon_btn(
                        div()
                            .id("ob-sliders-btn")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    toggle_popover(this, PopoverKind::OrderBookSettingsMenu, cx);
                                }),
                            )
                            .child(icon(IconKind::Sliders, 13.0, to_gpui_rgba(pal.fg_muted))),
                        false,
                        pal,
                    ))
                    .child(motion::interactive_icon_btn(
                        div()
                            .id("ob-close")
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command("inspector:set", json!({ "open": false }), cx);
                                }),
                            )
                            .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                        false,
                        pal,
                    )),
            );

        // 5-Venue Live Filter Pills (`All | Binance | Bybit | OKX | Kraken | Coinbase`)
        let live_book_venues: std::collections::BTreeSet<String> = sym
            .as_ref()
            .map(|s| {
                self.engine
                    .liquidity
                    .fresh_books_for(s)
                    .into_iter()
                    .map(|b| b.venue.as_str().to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let cur_venue_filter = cfg.venue_filter.as_deref().unwrap_or("combined");
        let mut venue_pills = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(3.0))
            .px(px(8.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint));
        for (key, lbl) in [
            ("combined", "All"),
            ("binance", "Binance"),
            ("bybit", "Bybit"),
            ("okx", "OKX"),
            ("kraken", "Kraken"),
            ("coinbase", "Coinbase"),
        ] {
            let active = cur_venue_filter.eq_ignore_ascii_case(key);
            let has_live_book = key == "combined"
                && !live_book_venues.is_empty()
                || live_book_venues.contains(key);
            let p_bg = if active {
                pal.selected_bg
            } else {
                pal.surface_elev
            };
            let p_bdr = if active {
                pal.accent_bright
            } else {
                pal.border_faint
            };
            venue_pills = venue_pills.child(motion::interactive_outlined(
                div()
                    .id(SharedString::from(format!("ob-vp-{key}")))
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .px(px(5.5))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(p_bg))
                    .border_1()
                    .border_color(to_gpui_rgba(p_bdr))
                    .text_size(px(9.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command(
                                "orderbook:config",
                                json!({ "venueFilter": key }),
                                cx,
                            );
                        }),
                    )
                    .when(has_live_book, |el| {
                        el.child(
                            div()
                                .w(px(4.5))
                                .h(px(4.5))
                                .rounded(px(99.0))
                                .bg(to_gpui_rgba(t3_soft_emerald(pal))),
                        )
                    })
                    .child(lbl),
                p_bg,
                p_bdr,
                pal,
            ));
        }

        // `Book | DOM | Trades` tabs
        let mut subtabs = div()
            .flex()
            .items_center()
            .h(px(32.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line));
        for (key, lbl, variant) in [
            ("book", "Book", OrderBookSubTab::Book),
            ("dom", "DOM", OrderBookSubTab::Dom),
            ("trades", "Trades", OrderBookSubTab::Trades),
        ] {
            let active = sub == variant;
            subtabs = subtabs.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("ob-tab-{key}")))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_b_2()
                    .border_color(to_gpui_rgba(if active { pal.fg_bright } else { pal.bg }))
                    .text_size(px(11.5))
                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(to_gpui_rgba(if active { pal.fg_bright } else { pal.fg_muted }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command("orderbook:subtab", json!({ "subtab": key }), cx);
                        }),
                    )
                    .child(lbl),
                pal.bg,
                pal,
            ));
        }

        let col_header = match sub {
            OrderBookSubTab::Book => div()
                .flex()
                .items_center()
                .h(px(24.0))
                .px(px(10.0))
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(div().w(px(96.0)).child(format!("Price ({quote_ccy})")))
                .child(div().flex_1().flex().justify_end().child(format!("Size ({unit_ccy})")))
                .child(div().w(px(80.0)).flex().justify_end().child(format!("Total ({unit_ccy})"))),
            OrderBookSubTab::Dom => div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(24.0))
                .px(px(6.0))
                .text_size(px(9.5))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(div().w(px(38.0)).child("Sold"))
                .child(div().w(px(40.0)).flex().justify_end().child("Bid"))
                .child(div().w(px(72.0)).flex().justify_center().child("Price"))
                .child(div().w(px(40.0)).child("Ask"))
                .child(div().w(px(42.0)).flex().justify_end().child("Bought"))
                .child(div().w(px(38.0)).flex().justify_end().child("Delta")),
            OrderBookSubTab::Trades => div()
                .flex()
                .items_center()
                .h(px(24.0))
                .px(px(10.0))
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(pal.fg_muted))
                .child(div().w(px(96.0)).child(format!("Price ({quote_ccy})")))
                .child(div().flex_1().flex().justify_end().child(format!("Size ({unit_ccy})")))
                .child(div().w(px(64.0)).flex().justify_end().child("Time")),
        };

        let mut rows_col = div()
            .flex()
            .flex_col()
            .flex_1()
            .font_family(crate::MONO_FONT)
            .overflow_hidden();

        match sub {
            OrderBookSubTab::Book => {
                if let Some(bv) = &book_view {
                    let row_count = 14_usize;
                    let asks_slice: Vec<_> = bv.asks.iter().take(row_count).collect();
                    let bids_slice: Vec<_> = bv.bids.iter().take(row_count).collect();
                    let max_ask_metric: f64 = if cfg.cumulative_bars {
                        asks_slice.iter().map(|l| l.qty).sum::<f64>().max(1e-6)
                    } else {
                        asks_slice
                            .iter()
                            .map(|l| l.qty)
                            .fold(0.0_f64, f64::max)
                            .max(1e-6)
                    };
                    let max_bid_metric: f64 = if cfg.cumulative_bars {
                        bids_slice.iter().map(|l| l.qty).sum::<f64>().max(1e-6)
                    } else {
                        bids_slice
                            .iter()
                            .map(|l| l.qty)
                            .fold(0.0_f64, f64::max)
                            .max(1e-6)
                    };

                    let mut ask_rows = Vec::with_capacity(asks_slice.len());
                    let mut cum = 0.0_f64;
                    for lvl in asks_slice {
                        cum += lvl.qty;
                        ask_rows.push((lvl.price, lvl.qty, cum, lvl.venue.clone()));
                    }
                    ask_rows.reverse();

                    for (idx, (px_val, qty, total, venue_nm)) in ask_rows.into_iter().enumerate() {
                        let metric = if cfg.cumulative_bars { total } else { qty };
                        let bar_w = ((metric / max_ask_metric) * 246.0).clamp(6.0, 246.0) as f32;
                        rows_col = rows_col.child(motion::interactive_row(
                            div()
                                .id(SharedString::from(format!("ob-ask-{idx}")))
                                .relative()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_h(px(18.0))
                                .max_h(px(23.0))
                                .px(px(10.0))
                                .text_size(px(10.5))
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        let fmt = format_limit_input(px_val);
                                        this.inputs.set(InputTarget::OrderLimitPrice, fmt.clone());
                                        this.clear_cached_route_plan();
                                        this.status_banner = format!(
                                            "Order limit price filled from {venue_nm} Ask: {fmt}"
                                        );
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(0.0))
                                        .top(px(1.0))
                                        .bottom(px(1.0))
                                        .w(px(bar_w))
                                        .bg(to_gpui_rgba(Rgba8::rgba(
                                            pal.down.r, pal.down.g, pal.down.b, 38,
                                        ))),
                                )
                                .child(
                                    div()
                                        .w(px(96.0))
                                        .text_color(to_gpui_rgba(pal.down))
                                        .child(format_price(px_val)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .justify_end()
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(format_qty(qty, px_val, cfg.size_in_quote)),
                                )
                                .child(
                                    div()
                                        .w(px(80.0))
                                        .flex()
                                        .justify_end()
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(format_qty(total, px_val, cfg.size_in_quote)),
                                ),
                            pal.bg,
                            pal,
                        ));
                    }

                    // Mid-Price & Spread Banner
                    let mid_up = bv.imbalance >= 0.0;
                    let arrow = if mid_up { "↑" } else { "↓" };
                    rows_col = rows_col.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.0))
                            .px(px(10.0))
                            .my(px(2.0))
                            .border_t_1()
                            .border_b_1()
                            .border_color(to_gpui_rgba(pal.border_faint))
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(if mid_up { pal.up } else { pal.down }))
                                    .child(format!("{} {arrow}", format_price(bv.mid_price))),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgba(if bv.crossed {
                                        t3_soft_amber(pal)
                                    } else {
                                        pal.fg_muted
                                    }))
                                    .child(if bv.crossed {
                                        format!(
                                            "Crossed {:.2} ({:.2} bps)",
                                            bv.spread_abs, bv.spread_bps
                                        )
                                    } else {
                                        format!(
                                            "Spread {:.2} ({:.2} bps)",
                                            bv.spread_abs, bv.spread_bps
                                        )
                                    }),
                            ),
                    );

                    // Bids
                    let mut bid_cum = 0.0_f64;
                    for (idx, lvl) in bids_slice.into_iter().enumerate() {
                        bid_cum += lvl.qty;
                        let metric = if cfg.cumulative_bars { bid_cum } else { lvl.qty };
                        let bar_w = ((metric / max_bid_metric) * 246.0).clamp(6.0, 246.0) as f32;
                        let px_val = lvl.price;
                        let venue_nm = lvl.venue.clone();
                        rows_col = rows_col.child(motion::interactive_row(
                            div()
                                .id(SharedString::from(format!("ob-bid-{idx}")))
                                .relative()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_h(px(18.0))
                                .max_h(px(23.0))
                                .px(px(10.0))
                                .text_size(px(10.5))
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        let fmt = format_limit_input(px_val);
                                        this.inputs.set(InputTarget::OrderLimitPrice, fmt.clone());
                                        this.clear_cached_route_plan();
                                        this.status_banner = format!(
                                            "Order limit price filled from {venue_nm} Bid: {fmt}"
                                        );
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(0.0))
                                        .top(px(1.0))
                                        .bottom(px(1.0))
                                        .w(px(bar_w))
                                        .bg(to_gpui_rgba(Rgba8::rgba(
                                            pal.up.r, pal.up.g, pal.up.b, 38,
                                        ))),
                                )
                                .child(
                                    div()
                                        .w(px(96.0))
                                        .text_color(to_gpui_rgba(pal.up))
                                        .child(format_price(px_val)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .justify_end()
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(format_qty(lvl.qty, px_val, cfg.size_in_quote)),
                                )
                                .child(
                                    div()
                                        .w(px(80.0))
                                        .flex()
                                        .justify_end()
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(format_qty(bid_cum, px_val, cfg.size_in_quote)),
                                ),
                            pal.bg,
                            pal,
                        ));
                    }
                } else {
                    let wait_label = match cfg.venue_filter.as_deref() {
                        Some(v) => format!("Waiting for live {} L2 order book…", v.to_uppercase()),
                        None => "Waiting for live multi-venue L2 depth…".to_owned(),
                    };
                    rows_col = rows_col.child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .px(px(14.0))
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(wait_label),
                    );
                }
            }
            OrderBookSubTab::Dom => {
                rows_col = rows_col.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(3.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .text_size(px(9.5))
                        .child(
                            div()
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("Click level to fill & plan route"),
                        )
                        .child(motion::interactive_pill(
                            div()
                                .id("dom-reset-btn")
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(s) = this.engine.active_symbol() {
                                            this.engine.reset_dom_delta(&s);
                                        }
                                        this.status_banner =
                                            "DOM ladder recentered & trade delta counters reset"
                                                .to_owned();
                                        cx.notify();
                                    }),
                                )
                                .child("Reset"),
                            pal.surface_elev,
                            pal,
                        )),
                );
                if let Some(bv) = &book_view {
                    let tick_grp = cfg.tick_group;
                    for (idx, lvl) in bv.asks.iter().take(10).rev().enumerate() {
                        let qty = self.order_qty;
                        let px_val = lvl.price;
                        let dom_d = sym
                            .as_ref()
                            .map(|s| self.engine.dom_delta_at_level(s, px_val, tick_grp))
                            .unwrap_or_default();
                        let sold = dom_d.sold_qty;
                        let bought = dom_d.bought_qty;
                        let delta = dom_d.net_delta();
                        rows_col = rows_col.child(motion::interactive_row(
                            div()
                                .id(SharedString::from(format!("dom-ask-{idx}")))
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_1()
                                .min_h(px(19.0))
                                .px(px(6.0))
                                .text_size(px(10.0))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.order_ticket.side_buy = true;
                                        this.order_ticket.kind = OrderKind::Market;
                                        this.clear_cached_route_plan();
                                        this.inputs.set(
                                            InputTarget::OrderLimitPrice,
                                            format_limit_input(px_val),
                                        );
                                        this.dispatch_command(
                                            "router:plan",
                                            json!({ "side": "buy", "quantity": qty }),
                                            cx,
                                        );
                                    }),
                                )
                                .child(div().w(px(38.0)).text_color(to_gpui_rgba(pal.down)).child(format!("{sold:.2}")))
                                .child(div().w(px(40.0)).flex().justify_end().text_color(to_gpui_rgba(pal.fg_muted)).child("-"))
                                .child(
                                    div()
                                        .w(px(72.0))
                                        .flex()
                                        .justify_center()
                                        .text_color(to_gpui_rgba(pal.down))
                                        .child(format_price(px_val)),
                                )
                                .child(
                                    div()
                                        .w(px(40.0))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(format!("{:.2}", lvl.qty)),
                                )
                                .child(div().w(px(42.0)).flex().justify_end().text_color(to_gpui_rgba(pal.up)).child(format!("{bought:.2}")))
                                .child(
                                    div()
                                        .w(px(38.0))
                                        .flex()
                                        .justify_end()
                                        .text_color(to_gpui_rgba(if delta >= 0.0 {
                                            pal.up
                                        } else {
                                            pal.down
                                        }))
                                        .child(format!("{delta:+.2}")),
                                ),
                            pal.bg,
                            pal,
                        ));
                    }
                    rows_col = rows_col.child(
                        div()
                            .h(px(22.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_t_1()
                            .border_b_1()
                            .border_color(to_gpui_rgba(pal.border_faint))
                            .text_size(px(10.0))
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(pal.quant_text))
                                    .child(format!("Mid {}", format_price(bv.mid_price))),
                            )
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(if bv.crossed {
                                        t3_soft_amber(pal)
                                    } else {
                                        pal.fg_muted
                                    }))
                                    .child(if bv.crossed {
                                        format!("Crossed {:.2} bps", bv.spread_bps)
                                    } else {
                                        format!("{:.2} bps", bv.spread_bps)
                                    }),
                            ),
                    );
                    for (idx, lvl) in bv.bids.iter().take(10).enumerate() {
                        let qty = self.order_qty;
                        let px_val = lvl.price;
                        let dom_d = sym
                            .as_ref()
                            .map(|s| self.engine.dom_delta_at_level(s, px_val, tick_grp))
                            .unwrap_or_default();
                        let sold = dom_d.sold_qty;
                        let bought = dom_d.bought_qty;
                        let delta = dom_d.net_delta();
                        rows_col = rows_col.child(motion::interactive_row(
                            div()
                                .id(SharedString::from(format!("dom-bid-{idx}")))
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_1()
                                .min_h(px(19.0))
                                .px(px(6.0))
                                .text_size(px(10.0))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.order_ticket.side_buy = false;
                                        this.order_ticket.kind = OrderKind::Market;
                                        this.clear_cached_route_plan();
                                        this.inputs.set(
                                            InputTarget::OrderLimitPrice,
                                            format_limit_input(px_val),
                                        );
                                        this.dispatch_command(
                                            "router:plan",
                                            json!({ "side": "sell", "quantity": qty }),
                                            cx,
                                        );
                                    }),
                                )
                                .child(div().w(px(38.0)).text_color(to_gpui_rgba(pal.down)).child(format!("{sold:.2}")))
                                .child(
                                    div()
                                        .w(px(40.0))
                                        .flex()
                                        .justify_end()
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(format!("{:.2}", lvl.qty)),
                                )
                                .child(
                                    div()
                                        .w(px(72.0))
                                        .flex()
                                        .justify_center()
                                        .text_color(to_gpui_rgba(pal.up))
                                        .child(format_price(px_val)),
                                )
                                .child(div().w(px(40.0)).text_color(to_gpui_rgba(pal.fg_muted)).child("-"))
                                .child(div().w(px(42.0)).flex().justify_end().text_color(to_gpui_rgba(pal.up)).child(format!("{bought:.2}")))
                                .child(
                                    div()
                                        .w(px(38.0))
                                        .flex()
                                        .justify_end()
                                        .text_color(to_gpui_rgba(if delta >= 0.0 {
                                            pal.up
                                        } else {
                                            pal.down
                                        }))
                                        .child(format!("{delta:+.2}")),
                                ),
                            pal.bg,
                            pal,
                        ));
                    }
                }
            }
            OrderBookSubTab::Trades => {
                let paused = self.trades_paused || cfg.tape_paused;
                struct TapePrint {
                    price: f64,
                    qty: f64,
                    is_up: bool,
                    ts_ms: i64,
                }
                let live_prints: Vec<TapePrint> = sym
                    .as_ref()
                    .and_then(|s_id| self.engine.recent_trades.get(s_id.as_str()))
                    .map(|arr| {
                        arr.iter()
                            .rev()
                            .take(24)
                            .filter_map(|v| {
                                let price = v.get("price").and_then(Value::as_f64)?;
                                let qty = v.get("quantity").and_then(Value::as_f64)?;
                                let maker = v
                                    .get("is_buyer_maker")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let ts_ms =
                                    v.get("timestamp_ms").and_then(Value::as_i64).unwrap_or(0);
                                Some(TapePrint {
                                    price,
                                    qty,
                                    is_up: !maker,
                                    ts_ms,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                let prints: Vec<TapePrint> = if !live_prints.is_empty() {
                    live_prints
                } else {
                    let tf_secs = self.engine.active_timeframe().seconds;
                    let bars: Vec<Bar> = sym
                        .as_ref()
                        .and_then(|s_id| {
                            self.engine
                                .series_cache
                                .get(&(s_id.as_str().to_owned(), tf_secs))
                        })
                        .map(|series| series.iter().collect())
                        .unwrap_or_default();
                    bars.iter()
                        .rev()
                        .take(24)
                        .map(|b| TapePrint {
                            price: b.close,
                            qty: (b.volume / 800.0).clamp(0.015, 9.5),
                            is_up: b.is_bullish(),
                            ts_ms: b.time_ms,
                        })
                        .collect()
                };

                let mut buy_vol = 0.0_f64;
                let mut sell_vol = 0.0_f64;
                let mut total_quote = 0.0_f64;
                for p in &prints {
                    if p.is_up {
                        buy_vol += p.qty;
                    } else {
                        sell_vol += p.qty;
                    }
                    total_quote += p.qty * p.price;
                }
                let avg_qty = ((buy_vol + sell_vol) / (prints.len().max(1) as f64)).max(0.005);
                let buy_pct_1m = if buy_vol + sell_vol > 0.0 {
                    (buy_vol / (buy_vol + sell_vol)) * 100.0
                } else {
                    50.0
                };

                // Trades top bar: Pause toggle + 1m Buy/Sell % + total quote volume
                let pause_btn_base = div()
                    .id("trades-pause-btn")
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(if paused {
                        pal.warning
                    } else {
                        pal.surface_elev
                    }))
                    .text_color(to_gpui_rgba(if paused {
                        pal.bg
                    } else {
                        pal.fg_bright
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.trades_paused = !paused;
                            this.dispatch_command(
                                "orderbook:config",
                                json!({ "tapePaused": !paused }),
                                cx,
                            );
                        }),
                    )
                    .child(icon(
                        if paused {
                            IconKind::Play
                        } else {
                            IconKind::Pause
                        },
                        9.0,
                        to_gpui_rgba(if paused { pal.bg } else { pal.fg_soft }),
                    ))
                    .child(if paused { "Paused" } else { "Pause" });
                let pause_btn = if paused {
                    motion::interactive_primary_btn(pause_btn_base, pal.warning)
                } else {
                    motion::interactive_pill(pause_btn_base, pal.surface_elev, pal)
                };
                rows_col = rows_col.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(5.0))
                        .border_b_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .text_size(px(10.0))
                        .child(pause_btn)
                        .child(
                            div()
                                .text_color(to_gpui_rgba(pal.up_text))
                                .child(format!("1m B {buy_pct_1m:.0}%")),
                        )
                        .child(
                            div()
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(format!("${:.0}K", total_quote / 1_000.0)),
                        ),
                );

                for p in prints {
                    let secs = (p.ts_ms / 1_000).rem_euclid(86_400);
                    let ts = format!(
                        "{:02}:{:02}:{:02}",
                        secs / 3_600,
                        (secs % 3_600) / 60,
                        secs % 60
                    );
                    let is_large = p.qty >= avg_qty * cfg.highlight_mult.min(2.2);
                    let row_bg = if is_large {
                        if p.is_up {
                            pal.flash_up
                        } else {
                            pal.flash_down
                        }
                    } else {
                        pal.bg
                    };

                    rows_col = rows_col.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_h(px(18.0))
                            .max_h(px(22.0))
                            .px(px(10.0))
                            .bg(to_gpui_rgba(row_bg))
                            .text_size(px(10.5))
                            .child(
                                div()
                                    .w(px(96.0))
                                    .text_color(to_gpui_rgba(if p.is_up {
                                        pal.up
                                    } else {
                                        pal.down
                                    }))
                                    .child(format_price(p.price)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .justify_end()
                                    .font_weight(if is_large {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(to_gpui_rgba(if is_large {
                                        pal.flare_warm
                                    } else {
                                        pal.fg_bright
                                    }))
                                    .child(format_qty(p.qty, p.price, cfg.size_in_quote)),
                            )
                            .child(
                                div()
                                    .w(px(64.0))
                                    .flex()
                                    .justify_end()
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(ts),
                            ),
                    );
                }
            }
        }

        // Bottom B% / S% imbalance bar
        let buy_pct = book_view.as_ref().map_or(50.0, |b| {
            ((b.imbalance + 1.0) * 50.0).clamp(5.0, 95.0)
        });
        let sell_pct = 100.0 - buy_pct;
        let bar_total = 172.0_f32;
        let green_w = ((buy_pct / 100.0) as f32) * bar_total;
        let red_w = (bar_total - green_w).max(4.0);

        let imbalance_foot = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(36.0))
            .px(px(10.0))
            .border_t_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .font_family(crate::MONO_FONT)
            .text_size(px(11.0))
            .child(
                div()
                    .text_color(to_gpui_rgba(pal.up))
                    .child(format!("B {buy_pct:.0}%")),
            )
            .child(
                div()
                    .flex()
                    .h(px(4.0))
                    .w(px(bar_total))
                    .rounded(px(2.0))
                    .child(div().h_full().w(px(green_w)).bg(to_gpui_rgba(pal.up)))
                    .child(div().h_full().w(px(red_w)).bg(to_gpui_rgba(pal.down))),
            )
            .child(
                div()
                    .text_color(to_gpui_rgba(pal.down))
                    .child(format!("{sell_pct:.0}% S")),
            );

        let ob_sub_key: u64 = match sub {
            OrderBookSubTab::Book => 1,
            OrderBookSubTab::Dom => 2,
            OrderBookSubTab::Trades => 3,
        };

        div()
            .flex()
            .flex_col()
            .h_full()
            .child(top_bar)
            .child(venue_pills)
            .child(subtabs)
            .child(col_header)
            .child(motion::animate_fade(
                ("ob-subtab-fade", ob_sub_key),
                motion::DUR_FAST,
                rows_col,
            ))
            .child(imbalance_foot)
    }

    /// Compact Live Macro Strip (`DXY`, `US10Y`, `VIX`, `BTC.D`, `F&G`) pinned cleanly inside
    /// Watchlist, Screener, News, and Economic Calendar dock views.
    fn render_live_macro_strip(
        &self,
        id_prefix: &'static str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let macro_snap = self.engine.live_macro();

        let dxy_pt = macro_snap.and_then(|m| m.dxy.as_ref()).map(|p| (p.value, p.change_pct));
        let dxy_val = dxy_pt.or_else(|| {
            self.engine
                .live_quote("INDEX:DXY")
                .map(|q| (q.price, q.change_pct))
        });

        let us10y_pt = macro_snap
            .and_then(|m| m.us10y.as_ref())
            .map(|p| (p.value, p.change_pct));
        let us10y_val = us10y_pt.or_else(|| {
            self.engine
                .live_quote("BOND:US10Y")
                .map(|q| (q.price, q.change_pct))
        });

        let vix_pt = macro_snap
            .and_then(|m| m.vix.as_ref())
            .map(|p| (p.value, p.change_pct));
        let vix_val = vix_pt.or_else(|| {
            self.engine
                .live_quote("INDEX:VIX")
                .map(|q| (q.price, q.change_pct))
        });

        let btc_dom = macro_snap.and_then(|m| m.btc_dominance_pct);
        let fng = macro_snap.and_then(|m| m.fear_greed_value);

        let mut strip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .py(px(4.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .font_family(crate::MONO_FONT);

        let macro_pill = |pid: String,
                          lbl: &'static str,
                          val_str: String,
                          val_col: Rgba8,
                          target_sym: Option<&'static str>,
                          cx: &mut Context<Self>| {
            let base = div()
                .id(SharedString::from(pid))
                .flex()
                .items_center()
                .gap(px(3.0))
                .px(px(5.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(pal.bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .text_size(px(9.0))
                .child(div().text_color(to_gpui_rgba(pal.fg_muted)).child(lbl))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgba(val_col))
                        .child(val_str),
                );
            if let Some(sym_s) = target_sym {
                motion::interactive_outlined(
                    base.cursor_pointer().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command("chart:setSymbol", json!({ "symbol": sym_s }), cx);
                        }),
                    ),
                    pal.bg,
                    pal.border_faint,
                    pal,
                )
                .into_any_element()
            } else {
                base.into_any_element()
            }
        };

        let (dxy_txt, dxy_col) = match dxy_val {
            Some((v, chg)) => (
                format!("{v:.2}"),
                if chg >= 0.0 { pal.up } else { pal.down },
            ),
            None => ("—".to_owned(), pal.fg_muted),
        };
        strip = strip.child(macro_pill(
            format!("{id_prefix}-m-dxy"),
            "DXY",
            dxy_txt,
            dxy_col,
            Some("INDEX:DXY"),
            cx,
        ));

        let (y10_txt, y10_col) = match us10y_val {
            Some((v, chg)) => (
                format!("{v:.2}%"),
                if chg >= 0.0 { pal.up } else { pal.down },
            ),
            None => ("—".to_owned(), pal.fg_muted),
        };
        strip = strip.child(macro_pill(
            format!("{id_prefix}-m-us10y"),
            "US10Y",
            y10_txt,
            y10_col,
            Some("BOND:US10Y"),
            cx,
        ));

        let (vix_txt, vix_col) = match vix_val {
            Some((v, chg)) => (
                format!("{v:.1}"),
                if chg > 0.0 { pal.down } else { pal.up },
            ),
            None => ("—".to_owned(), pal.fg_muted),
        };
        strip = strip.child(macro_pill(
            format!("{id_prefix}-m-vix"),
            "VIX",
            vix_txt,
            vix_col,
            Some("INDEX:VIX"),
            cx,
        ));

        let (btcd_txt, btcd_col) = match btc_dom {
            Some(v) if v > 0.0 => (format!("{v:.1}%"), pal.flare_warm),
            _ => ("—".to_owned(), pal.fg_muted),
        };
        strip = strip.child(macro_pill(
            format!("{id_prefix}-m-btcd"),
            "BTC.D",
            btcd_txt,
            btcd_col,
            Some("BINANCE:BTCUSDT"),
            cx,
        ));

        let (fng_txt, fng_col) = match fng {
            Some(v) => {
                let col = if v >= 60 {
                    t3_soft_emerald(pal)
                } else if v <= 40 {
                    t3_soft_rose(pal)
                } else {
                    t3_soft_amber(pal)
                };
                (format!("{v}"), col)
            }
            None => ("—".to_owned(), pal.fg_muted),
        };
        strip = strip.child(macro_pill(
            format!("{id_prefix}-m-fng"),
            "F&G",
            fng_txt,
            fng_col,
            None,
            cx,
        ));

        strip.into_any_element()
    }

    /// Clickable live breaking News feed across Crypto & TradFi (opens source URL off-thread).
    fn render_live_news_feed(
        &self,
        id_prefix: &'static str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_sym = self.engine.active_symbol();
        let active_short = active_sym
            .as_ref()
            .map_or_else(|| "ALL".to_owned(), |s| s.symbol_part().to_owned());
        let filter_active = self.news_filter_active_symbol;

        let items: Vec<&galer_data::LiveNewsItem> = if filter_active {
            if let Some(ref sym) = active_sym {
                self.engine.live_news_for_symbol(sym.as_str())
            } else {
                self.engine.live_news().iter().collect()
            }
        } else {
            self.engine.live_news().iter().collect()
        };

        let controls = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child({
                        let bg = if !filter_active {
                            pal.selected_bg
                        } else {
                            pal.surface_elev
                        };
                        motion::interactive_pill(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-news-all")))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(to_gpui_rgba(bg))
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgba(if !filter_active {
                                    pal.fg_bright
                                } else {
                                    pal.fg_muted
                                }))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.news_filter_active_symbol = false;
                                        cx.notify();
                                    }),
                                )
                                .child("All Markets"),
                            bg,
                            pal,
                        )
                    })
                    .child({
                        let bg = if filter_active {
                            pal.selected_bg
                        } else {
                            pal.surface_elev
                        };
                        motion::interactive_pill(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-news-sym")))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(to_gpui_rgba(bg))
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgba(if filter_active {
                                    pal.fg_bright
                                } else {
                                    pal.fg_muted
                                }))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.news_filter_active_symbol = true;
                                        cx.notify();
                                    }),
                                )
                                .child(active_short),
                            bg,
                            pal,
                        )
                    }),
            )
            .child(motion::interactive_outlined(
                div()
                    .id(SharedString::from(format!("{id_prefix}-news-ref")))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dispatch_command("markets:news", json!({}), cx);
                        }),
                    )
                    .child("Sync"),
                pal.surface_elev,
                pal.border_faint,
                pal,
            ));

        let mut list = div()
            .id(SharedString::from(format!("{id_prefix}-news-scroll")))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .p(px(7.0))
            .gap(px(5.0))
            .overflow_y_scroll();

        if items.is_empty() {
            list = list.child(
                div()
                    .p(px(10.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(if self.offline_mode {
                        "Offline mode — live breaking news paused."
                    } else {
                        "Syncing live breaking market headlines…"
                    }),
            );
        } else {
            for (idx, item) in items.into_iter().take(35).enumerate() {
                let url = item.url.clone();
                let sent_col = match item.sentiment.to_ascii_lowercase().as_str() {
                    "bullish" | "positive" => t3_soft_emerald(pal),
                    "bearish" | "negative" => t3_soft_rose(pal),
                    _ => pal.fg_muted,
                };
                let card = div()
                    .id(SharedString::from(format!("{id_prefix}-news-row-{idx}")))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .p(px(7.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if !url.is_empty() {
                                this.open_external_url_async(url.clone(), cx);
                            }
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .text_size(px(9.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .w(px(5.5))
                                            .h(px(5.5))
                                            .rounded(px(99.0))
                                            .bg(to_gpui_rgba(sent_col)),
                                    )
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgba(pal.quant_text))
                                            .child(truncate_chars(&item.source, 16)),
                                    )
                                    .when(!item.category.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .px(px(4.0))
                                                .py(px(0.5))
                                                .rounded(px(3.0))
                                                .bg(to_gpui_rgba(pal.bg))
                                                .text_size(px(8.5))
                                                .text_color(to_gpui_rgba(pal.fg_muted))
                                                .child(item.category.clone()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child(item.published_ago.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(truncate_chars(&item.title, 118)),
                    );
                list = list.child(motion::interactive_outlined(
                    card,
                    pal.surface_elev,
                    pal.border_faint,
                    pal,
                ));
            }
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(controls)
            .child(list)
            .into_any_element()
    }

    /// Live Macroeconomic Calendar with High/Medium/Low impact badges, country, time, and Forecast/Previous/Actual.
    fn render_live_economic_calendar(
        &self,
        id_prefix: &'static str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let impact_filter = self.calendar_impact_filter;
        let events: Vec<&galer_data::LiveEconomicEvent> = self
            .engine
            .live_calendar()
            .iter()
            .filter(|ev| impact_filter.matches_impact(&ev.impact))
            .collect();

        let mut bar = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint));
        let mut pills = div().flex().items_center().gap(px(3.0));
        for (idx, flt) in CalendarImpactFilter::ALL.into_iter().enumerate() {
            let active = flt == impact_filter;
            let bg = if active {
                pal.selected_bg
            } else {
                pal.surface_elev
            };
            pills = pills.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("{id_prefix}-cal-f-{idx}")))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(bg))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.calendar_impact_filter = flt;
                            cx.notify();
                        }),
                    )
                    .child(flt.label()),
                bg,
                pal,
            ));
        }
        bar = bar.child(pills).child(motion::interactive_outlined(
            div()
                .id(SharedString::from(format!("{id_prefix}-cal-ref")))
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .text_size(px(9.5))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.dispatch_command("markets:calendar", json!({}), cx);
                    }),
                )
                .child("Sync"),
            pal.surface_elev,
            pal.border_faint,
            pal,
        ));

        let mut list = div()
            .id(SharedString::from(format!("{id_prefix}-cal-scroll")))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .p(px(7.0))
            .gap(px(5.0))
            .overflow_y_scroll();

        if events.is_empty() {
            list = list.child(
                div()
                    .p(px(10.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(if self.offline_mode {
                        "Offline mode — economic calendar paused."
                    } else if self.engine.live_calendar().is_empty() {
                        "Loading this week's macroeconomic calendar…"
                    } else {
                        "No events match the selected impact filter."
                    }),
            );
        } else {
            for (idx, ev) in events.into_iter().take(40).enumerate() {
                let imp_lower = ev.impact.to_ascii_lowercase();
                let (imp_lbl, imp_bg, imp_fg) = if imp_lower == "high" {
                    ("HIGH", Rgba8::rgba(242, 54, 69, 36), t3_soft_rose(pal))
                } else if imp_lower == "medium" || imp_lower == "med" {
                    ("MED", Rgba8::rgba(234, 179, 8, 32), t3_soft_amber(pal))
                } else {
                    ("LOW", Rgba8::rgba(59, 130, 246, 28), t3_calm_blue(pal))
                };
                let actual_txt = ev
                    .actual
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("—");
                let forecast_txt = if ev.forecast.trim().is_empty() {
                    "—"
                } else {
                    ev.forecast.as_str()
                };
                let prev_txt = if ev.previous.trim().is_empty() {
                    "—"
                } else {
                    ev.previous.as_str()
                };
                let has_actual = actual_txt != "—";

                list = list.child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-cal-row-{idx}")))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .p(px(7.0))
                        .rounded(px(6.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .px(px(4.5))
                                                .py(px(1.0))
                                                .rounded(px(3.0))
                                                .bg(to_gpui_rgba(imp_bg))
                                                .text_size(px(8.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(to_gpui_rgba(imp_fg))
                                                .child(imp_lbl),
                                        )
                                        .child(
                                            div()
                                                .px(px(4.0))
                                                .py(px(1.0))
                                                .rounded(px(3.0))
                                                .bg(to_gpui_rgba(pal.bg))
                                                .font_family(crate::MONO_FONT)
                                                .text_size(px(8.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(to_gpui_rgba(pal.fg_bright))
                                                .child(ev.country.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(9.0))
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(if ev.date_display.is_empty() {
                                            ev.date.clone()
                                        } else {
                                            ev.date_display.clone()
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(truncate_chars(&ev.title, 72)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .pt(px(1.0))
                                .font_family(crate::MONO_FONT)
                                .text_size(px(9.0))
                                .child(
                                    div()
                                        .text_color(to_gpui_rgba(if has_actual {
                                            t3_soft_emerald(pal)
                                        } else {
                                            pal.fg_muted
                                        }))
                                        .child(format!("Act {actual_txt}")),
                                )
                                .child(
                                    div()
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .child(format!("Fcst {forecast_txt}")),
                                )
                                .child(
                                    div()
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child(format!("Prev {prev_txt}")),
                                ),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(bar)
            .child(list)
            .into_any_element()
    }

    /// Vela Watchlist with real-time multi-market ticks, tick-flash tint, session badges (`PRE`/`AH`/`24/7`),
    /// Live Macro Strip, Live Fundamentals / Market Stats, and integrated `Watchlist | News | Calendar` sub-tabs.
    fn render_watchlist_panel(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_sym = self.engine.active_symbol();
        let pinned = &self.engine.workspace.settings.tray_pinned;
        let filter = self.engine.workspace.watchlist_filter;
        let wl_cfg = self.engine.workspace.watchlist_config.clone();
        let dock_tab = self.watchlist_dock_tab;
        let now_ms = now_wall_ms();
        let search_q = self
            .inputs
            .get(InputTarget::WatchlistSearch)
            .trim()
            .to_lowercase();
        let dir = default_symbol_directory().unwrap_or_default();

        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .h(px(39.0))
            .px(px(10.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child(match dock_tab {
                        WatchlistDockTab::Quotes => "Watchlist",
                        WatchlistDockTab::News => "Live News",
                        WatchlistDockTab::Calendar => "Economic Calendar",
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .when(dock_tab == WatchlistDockTab::Quotes, |el| {
                        el.child(motion::interactive_outlined(
                            div()
                                .id("wl-view-btn")
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(to_gpui_rgba(pal.surface_elev))
                                .border_1()
                                .border_color(to_gpui_rgba(pal.border_faint))
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        toggle_popover(this, PopoverKind::WatchlistViewMenu, cx);
                                    }),
                                )
                                .child("View")
                                .child(icon(IconKind::ChevronDown, 9.0, to_gpui_rgba(pal.fg_muted))),
                            pal.surface_elev,
                            pal.border_faint,
                            pal,
                        ))
                    })
                    .child(motion::interactive_icon_btn(
                        div()
                            .id("wl-close")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command("inspector:set", json!({ "open": false }), cx);
                                }),
                            )
                            .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                        false,
                        pal,
                    )),
            );

        // `Watchlist | News | Calendar` sub-tab bar
        let mut subtabs = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(30.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line));
        for (t_idx, tab_v) in WatchlistDockTab::ALL.into_iter().enumerate() {
            let active = tab_v == dock_tab;
            subtabs = subtabs.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("wl-dock-tab-{t_idx}")))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_b_2()
                    .border_color(to_gpui_rgba(if active { pal.fg_bright } else { pal.bg }))
                    .text_size(px(10.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.watchlist_dock_tab = tab_v;
                            match tab_v {
                                WatchlistDockTab::News if this.engine.live_news().is_empty() => {
                                    this.dispatch_command("markets:news", json!({}), cx);
                                }
                                WatchlistDockTab::Calendar
                                    if this.engine.live_calendar().is_empty() =>
                                {
                                    this.dispatch_command("markets:calendar", json!({}), cx);
                                }
                                _ => cx.notify(),
                            }
                        }),
                    )
                    .child(tab_v.label()),
                pal.bg,
                pal,
            ));
        }

        let macro_strip = self.render_live_macro_strip("wl", pal, cx);

        if dock_tab == WatchlistDockTab::News {
            return div()
                .flex()
                .flex_col()
                .h_full()
                .min_h(px(0.0))
                .child(header)
                .child(subtabs)
                .child(macro_strip)
                .child(self.render_live_news_feed("wl", pal, cx));
        }
        if dock_tab == WatchlistDockTab::Calendar {
            return div()
                .flex()
                .flex_col()
                .h_full()
                .min_h(px(0.0))
                .child(header)
                .child(subtabs)
                .child(macro_strip)
                .child(self.render_live_economic_calendar("wl", pal, cx));
        }

        // Build row list & flags from active multi-watchlist
        let active_wl = self.engine.workspace.active_watchlist();
        let active_wl_id = active_wl.map_or_else(String::new, |w| w.id.clone());
        let wl_flags = active_wl.map(|w| w.flags.clone()).unwrap_or_default();
        let wl_ids: Vec<InstrumentId> = active_wl
            .map(|w| w.symbols.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| self.engine.all_watched_symbols());

        // Multi-watchlist switcher strip + inline New / Delete
        let mut wl_tabs_row = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .flex_wrap()
            .gap(px(4.0))
            .px(px(8.0))
            .pt(px(5.0));
        for (w_idx, wl) in self.engine.workspace.watchlists.iter().enumerate() {
            let is_cur = wl.id == active_wl_id;
            let sel_id = wl.id.clone();
            let tab_bg = if is_cur {
                pal.selected_bg
            } else {
                pal.surface_elev
            };
            let tab_bdr = if is_cur {
                pal.accent_bright
            } else {
                pal.border_faint
            };
            wl_tabs_row = wl_tabs_row.child(motion::interactive_outlined(
                div()
                    .id(SharedString::from(format!("wl-tab-{w_idx}")))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(tab_bg))
                    .border_1()
                    .border_color(to_gpui_rgba(tab_bdr))
                    .text_size(px(9.5))
                    .font_weight(if is_cur {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if is_cur {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.active_watchlist_idx = w_idx;
                            this.dispatch_command(
                                "watchlists:select",
                                json!({ "id": sel_id }),
                                cx,
                            );
                        }),
                    )
                    .child(wl.name.clone()),
                tab_bg,
                tab_bdr,
                pal,
            ));
        }
        wl_tabs_row = wl_tabs_row.child(div().w(px(74.0)).child(render_compact_input(
            self,
            "wl-new-name-in",
            InputTarget::WatchlistNewName,
            "+ List",
            pal,
            cx,
        )));
        if self.engine.workspace.watchlists.len() > 1 {
            wl_tabs_row = wl_tabs_row.child(motion::interactive_outlined(
                div()
                    .id("wl-del-active")
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(pal.bg))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgba(pal.down))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.delete_active_watchlist(cx);
                        }),
                    )
                    .child("Del"),
                pal.bg,
                pal.border_faint,
                pal,
            ));
        }

        #[derive(Clone)]
        struct WlItem {
            id: InstrumentId,
            ticker: String,
            venue: String,
            asset_class: &'static str,
            last: f64,
            pct: f64,
            vol: f64,
            has_live_quote: bool,
            has_quote: bool,
            session: Option<MarketSession>,
            tick_dir: i8,
            updated_at_ms: i64,
        }

        let mut items: Vec<WlItem> = wl_ids
            .into_iter()
            .map(|id| {
                let meta = dir.iter().find(|d| d.id == id);
                let live_q = self.engine.live_quote(id.as_str());
                let offline_q = if self.offline_mode {
                    self.engine.quotes.get(id.as_str())
                } else {
                    None
                };
                let asset_class = classify_instrument_asset_class(&id);
                let venue = live_q
                    .map(|q| q.venue.to_uppercase())
                    .filter(|v| !v.is_empty())
                    .or_else(|| meta.map(|m| m.venue.as_str().to_uppercase()))
                    .unwrap_or_else(|| id.exchange_part().unwrap_or("GLOBAL").to_owned());
                let has_live_quote = live_q.is_some();
                let last = live_q
                    .map(|q| q.price)
                    .or_else(|| offline_q.map(|q| q.last))
                    .or_else(|| if self.offline_mode { meta.map(|m| m.base_price) } else { None })
                    .unwrap_or(0.0);
                let has_quote = has_live_quote || (self.offline_mode && last > 0.0);
                let pct = live_q
                    .map(|q| q.change_pct)
                    .or_else(|| offline_q.map(|q| q.change_pct))
                    .unwrap_or(0.0);
                let vol = live_q
                    .map(|q| q.volume_24h)
                    .or_else(|| offline_q.map(|q| q.volume_24h))
                    .unwrap_or(0.0);
                let session = live_q.map(|q| q.session).or_else(|| {
                    if is_crypto_instrument(&id) {
                        Some(MarketSession::Crypto24x7)
                    } else if self.offline_mode {
                        Some(MarketSession::Regular)
                    } else {
                        None
                    }
                });
                let tick_dir = live_q.map_or(0, |q| q.last_tick_dir);
                let updated_at_ms = live_q.map_or(0, |q| q.updated_at_ms);
                WlItem {
                    ticker: id.symbol_part().to_owned(),
                    id,
                    venue,
                    asset_class,
                    last,
                    pct,
                    vol,
                    has_live_quote,
                    has_quote,
                    session,
                    tick_dir,
                    updated_at_ms,
                }
            })
            .filter(|it| match filter {
                WatchlistFilter::All => true,
                WatchlistFilter::Gainers => it.pct >= 0.0,
                WatchlistFilter::Losers => it.pct < 0.0,
            })
            .filter(|it| {
                search_q.is_empty()
                    || it.ticker.to_lowercase().contains(&search_q)
                    || it.id.as_str().to_lowercase().contains(&search_q)
                    || it.venue.to_lowercase().contains(&search_q)
                    || it.asset_class.to_lowercase().contains(&search_q)
            })
            .collect();

        match wl_cfg.sort_by.as_str() {
            "symbol" => items.sort_by(|a, b| a.ticker.cmp(&b.ticker)),
            "price" => items.sort_by(|a, b| b.last.total_cmp(&a.last)),
            "change" => items.sort_by(|a, b| b.pct.total_cmp(&a.pct)),
            "volume" => items.sort_by(|a, b| b.vol.total_cmp(&a.vol)),
            _ => {}
        }

        // Search + inline `+ Symbol` row
        let search_add = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .pt(px(6.0))
            .child(render_compact_input(
                self,
                "wl-search-in",
                InputTarget::WatchlistSearch,
                "Filter...",
                pal,
                cx,
            ))
            .child(render_compact_input(
                self,
                "wl-add-in",
                InputTarget::WatchlistAddSymbol,
                "+ Ticker",
                pal,
                cx,
            ))
            .child(motion::interactive_primary_btn(
                div()
                    .id("wl-add-btn")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.fg_bright))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgba(pal.bg))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            submit_input(this, InputTarget::WatchlistAddSymbol, cx);
                        }),
                    )
                    .child("+"),
                pal.fg_bright,
            ));

        // `All | Gainers | Losers` segmented filter
        let mut seg = div()
            .flex()
            .flex_shrink_0()
            .gap(px(4.0))
            .px(px(8.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint));
        for (key, lbl, f_enum) in [
            ("all", "All", WatchlistFilter::All),
            ("gainers", "Gainers", WatchlistFilter::Gainers),
            ("losers", "Losers", WatchlistFilter::Losers),
        ] {
            let active = filter == f_enum;
            let seg_bg = if active {
                pal.selected_bg
            } else {
                pal.surface_elev
            };
            seg = seg.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("wl-f-{key}")))
                    .flex_1()
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(seg_bg))
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(if active { pal.fg_bright } else { pal.fg_muted }))
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command("watchlist:filter", json!({ "filter": key }), cx);
                        }),
                    )
                    .child(lbl),
                seg_bg,
                pal,
            ));
        }

        // Clickable column sort headers (`Symbol | Last | Day %`)
        let sort_bar = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(4.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .text_size(px(10.0))
            .child(motion::interactive_pill(
                div()
                    .id("wl-hdr-sym")
                    .px(px(4.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .text_color(to_gpui_rgba(if wl_cfg.sort_by == "symbol" {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dispatch_command(
                                "watchlist:config",
                                json!({ "sortBy": "symbol" }),
                                cx,
                            );
                        }),
                    )
                    .child(if wl_cfg.sort_by == "symbol" {
                        "Symbol ▾"
                    } else {
                        "Symbol"
                    }),
                pal.bg,
                pal,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(motion::interactive_pill(
                        div()
                            .id("wl-hdr-last")
                            .px(px(4.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .text_color(to_gpui_rgba(if wl_cfg.sort_by == "price" {
                                pal.fg_bright
                            } else {
                                pal.fg_muted
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command(
                                        "watchlist:config",
                                        json!({ "sortBy": "price" }),
                                        cx,
                                    );
                                }),
                            )
                            .child(if wl_cfg.display_financials {
                                "Volume"
                            } else if wl_cfg.sort_by == "price" {
                                "Last ▾"
                            } else {
                                "Last"
                            }),
                        pal.bg,
                        pal,
                    ))
                    .child(motion::interactive_pill(
                        div()
                            .id("wl-hdr-chg")
                            .px(px(4.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .text_color(to_gpui_rgba(if wl_cfg.sort_by == "change" {
                                pal.fg_bright
                            } else {
                                pal.fg_muted
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command(
                                        "watchlist:config",
                                        json!({ "sortBy": "change" }),
                                        cx,
                                    );
                                }),
                            )
                            .child(if wl_cfg.sort_by == "change" {
                                "Day % ▾"
                            } else {
                                "Day %"
                            }),
                        pal.bg,
                        pal,
                    )),
            );

        let mut list = div()
            .id("wl-scroll-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .p(px(6.0))
            .gap(px(2.0))
            .overflow_y_scroll();

        let render_row = |idx: usize, it: &WlItem, cx: &mut Context<Self>| {
            let sym_str = it.id.as_str().to_owned();
            let sym_pin = sym_str.clone();
            let sym_flag = sym_str.clone();
            let sym_rem = sym_str.clone();
            let is_active = active_sym.as_ref() == Some(&it.id);
            let is_pinned = pinned.contains(&it.id);
            let flag_name = wl_flags.get(&sym_str).cloned();
            let flag_col = match flag_name.as_deref() {
                Some("red") => Rgba8::from_hex(0xF23645),
                Some("amber") => Rgba8::from_hex(0xF59E0B),
                Some("green") => Rgba8::from_hex(0x22AB94),
                Some("blue") => Rgba8::from_hex(0x3B82F6),
                _ => pal.border_strong,
            };
            let next_flag: Option<&'static str> = match flag_name.as_deref() {
                None => Some("red"),
                Some("red") => Some("amber"),
                Some("amber") => Some("green"),
                Some("green") => Some("blue"),
                _ => None,
            };
            let pct_col = if !it.has_quote {
                pal.fg_muted
            } else if it.pct >= 0.0 {
                pal.up
            } else {
                pal.down
            };
            let pct_txt = if it.has_quote {
                format!("{:+.2}%", it.pct)
            } else {
                "—".to_owned()
            };
            let primary_val = if wl_cfg.display_financials {
                if it.asset_class == "Crypto" {
                    let usd_vol = if it.has_live_quote {
                        // `LiveQuoteState.volume_24h` is already USD/USDT quote volume
                        it.vol
                    } else if it.last > 0.0 {
                        it.vol * it.last
                    } else {
                        0.0
                    };
                    format_compact_usd(usd_vol)
                } else {
                    format_compact_num(it.vol)
                }
            } else if it.has_quote && it.last > 0.0 && it.last.is_finite() {
                format_price(it.last)
            } else {
                "—".to_owned()
            };

            let base_bg = if is_active { pal.selected_bg } else { pal.bg };
            let row_bg = tick_flash_bg(base_bg, it.tick_dir, it.updated_at_ms, now_ms, pal);
            let recent_tick =
                it.updated_at_ms > 0 && now_ms.saturating_sub(it.updated_at_ms) <= 1_500;
            let px_col = if recent_tick && it.tick_dir > 0 {
                pal.up_text
            } else if recent_tick && it.tick_dir < 0 {
                pal.down_text
            } else {
                pal.fg_bright
            };
            let sess_pill = it.session.map(|s| (session_badge_colors(s, pal), s.badge_label()));
            let wl_grp = SharedString::from(format!("wl-row-grp-{idx}"));

            motion::interactive_row(
                div()
                    .id(SharedString::from(format!("wl-row-{idx}")))
                    .group(wl_grp.clone())
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(row_bg))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command("chart:setSymbol", json!({ "symbol": sym_str }), cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(motion::interactive_primary_btn(
                                div()
                                    .id(SharedString::from(format!("wl-flag-{idx}")))
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded(px(99.0))
                                    .bg(to_gpui_rgba(flag_col))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_command(
                                                "watchlists:setFlag",
                                                json!({
                                                    "symbol": sym_flag,
                                                    "flag": next_flag
                                                }),
                                                cx,
                                            );
                                        }),
                                    ),
                                flag_col,
                            ))
                            .child(motion::interactive_pill(
                                div()
                                    .id(SharedString::from(format!("wl-pin-{idx}")))
                                    .px(px(2.0))
                                    .rounded(px(3.0))
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(if is_pinned {
                                        pal.flare_warm
                                    } else {
                                        pal.fg_muted
                                    }))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_command(
                                                "tray:pin",
                                                json!({ "id": sym_pin, "pinned": !is_pinned }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(if is_pinned { "★" } else { "☆" }),
                                row_bg,
                                pal,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                                    .child(it.ticker.clone()),
                                            )
                                            .when_some(sess_pill, |el, ((sess_bg, sess_fg), lbl)| {
                                                el.child(
                                                    div()
                                                        .px(px(3.5))
                                                        .py(px(0.5))
                                                        .rounded(px(3.0))
                                                        .bg(to_gpui_rgba(sess_bg))
                                                        .font_family(crate::MONO_FONT)
                                                        .text_size(px(7.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(to_gpui_rgba(sess_fg))
                                                        .child(lbl),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(8.5))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .child(it.venue.clone()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .font_family(crate::MONO_FONT)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(to_gpui_rgba(px_col))
                                            .child(primary_val),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(pct_col))
                                            .child(pct_txt),
                                    ),
                            )
                            .child(motion::interactive_pill(
                                div()
                                    .id(SharedString::from(format!("wl-rem-{idx}")))
                                    .px(px(3.0))
                                    .rounded(px(3.0))
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .invisible()
                                    .group_hover(wl_grp, |s| s.visible())
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_command(
                                                "watchlist:config",
                                                json!({ "removeSymbol": sym_rem }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child("×"),
                                row_bg,
                                pal,
                            )),
                    ),
                row_bg,
                pal,
            )
        };

        let mut row_idx = 0_usize;
        if wl_cfg.group_by_asset {
            for class_name in [
                "Crypto",
                "Stocks",
                "ETFs",
                "Indices",
                "Forex",
                "Commodities",
                "Bonds",
            ] {
                let grp: Vec<&WlItem> = items
                    .iter()
                    .filter(|i| i.asset_class == class_name)
                    .collect();
                if grp.is_empty() {
                    continue;
                }
                list = list.child(
                    div()
                        .px(px(6.0))
                        .pt(px(3.0))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(format!("{class_name} ({})", grp.len())),
                );
                for it in grp {
                    list = list.child(render_row(row_idx, it, cx));
                    row_idx = row_idx.saturating_add(1);
                }
            }
        } else {
            for it in &items {
                list = list.child(render_row(row_idx, it, cx));
                row_idx = row_idx.saturating_add(1);
            }
        }

        let mut root = div()
            .flex()
            .flex_col()
            .h_full()
            .min_h(px(0.0))
            .child(header)
            .child(subtabs)
            .child(macro_strip)
            .child(wl_tabs_row)
            .child(search_add)
            .child(seg)
            .child(sort_bar)
            .child(list);

        // Live Fundamentals / Market Stats + Today Range + Technical + Clickable Headlines Split
        if wl_cfg.show_details {
            let sym_short = active_sym
                .as_ref()
                .map_or_else(|| "BTCUSDT".to_owned(), |s| s.symbol_part().to_owned());
            let sym_key = active_sym
                .as_ref()
                .map_or_else(|| "BINANCE:BTCUSDT".to_owned(), |s| s.as_str().to_owned());
            let sym_class = active_sym
                .as_ref()
                .map_or("Crypto", classify_instrument_asset_class);
            let sym_is_crypto = active_sym.as_ref().is_none_or(is_crypto_instrument);
            let active_live_q = self.engine.live_quote(&sym_key);
            let active_sess = active_live_q.map_or(
                if sym_is_crypto {
                    MarketSession::Crypto24x7
                } else {
                    MarketSession::Regular
                },
                |q| q.session,
            );
            let (as_bg, as_fg) = session_badge_colors(active_sess, pal);

            let fund = self.engine.live_fundamentals_for(&sym_key);
            let deriv = self.engine.live_derivatives_for(&sym_key);
            let macro_snap = self.engine.live_macro();

            let tf_secs = self.engine.active_timeframe().seconds;
            let bars: Vec<Bar> = active_sym
                .as_ref()
                .and_then(|s| {
                    self.engine
                        .series_cache
                        .get(&(s.as_str().to_owned(), tf_secs))
                })
                .map(|s| s.iter().collect())
                .unwrap_or_default();

            let today_slice = bars.get(bars.len().saturating_sub(24)..).unwrap_or(&bars);
            let bar_low = today_slice
                .iter()
                .map(|b| b.low)
                .fold(f64::INFINITY, f64::min);
            let bar_high = today_slice
                .iter()
                .map(|b| b.high)
                .fold(f64::NEG_INFINITY, f64::max);
            let day_low = fund.and_then(|f| f.day_low).unwrap_or(bar_low);
            let day_high = fund.and_then(|f| f.day_high).unwrap_or(bar_high);
            let last_close = active_live_q
                .map(|q| q.price)
                .or_else(|| bars.last().map(|b| b.close))
                .unwrap_or(0.0);
            let range_frac = if day_high > day_low && day_high.is_finite() {
                (((last_close - day_low) / (day_high - day_low)) as f32).clamp(0.04, 0.96)
            } else {
                0.5
            };
            let dot_left = range_frac * 256.0;

            let (rsi_val, ema20_val, ema50_val, tech_lbl, tech_norm) =
                compute_rsi_ema_signal(&bars);
            let tech_col = if tech_lbl.contains("Buy") {
                pal.up_text
            } else if tech_lbl.contains("Sell") {
                pal.down
            } else {
                pal.fg_soft
            };

            // Build real asset-aware Fundamentals / Market Stats key-value pairs
            let mut stat_cells: Vec<(&'static str, String, Rgba8)> = Vec::new();
            if sym_is_crypto {
                let vol_usd = fund
                    .and_then(|f| f.volume_24h_usd)
                    .or_else(|| active_live_q.map(|q| q.volume_24h).filter(|v| *v > 0.0));
                stat_cells.push((
                    "24h Vol",
                    vol_usd.map_or_else(|| "—".to_owned(), format_compact_usd),
                    pal.fg_bright,
                ));
                let funding = deriv
                    .map(|d| d.funding_rate)
                    .or_else(|| fund.and_then(|f| f.funding_rate));
                let (fund_txt, fund_col) = match funding {
                    Some(r) => (
                        format!("{:+.4}%", r * 100.0),
                        if r >= 0.0 {
                            t3_soft_emerald(pal)
                        } else {
                            t3_soft_rose(pal)
                        },
                    ),
                    None => ("—".to_owned(), pal.fg_muted),
                };
                stat_cells.push(("Funding", fund_txt, fund_col));

                let oi_usd = deriv
                    .map(|d| d.open_interest_usd)
                    .filter(|v| *v > 0.0)
                    .or_else(|| fund.and_then(|f| f.open_interest_usd));
                stat_cells.push((
                    "Open Int",
                    oi_usd.map_or_else(|| "—".to_owned(), format_compact_usd),
                    pal.fg_bright,
                ));

                let btc_d = fund
                    .and_then(|f| f.btc_dominance_pct)
                    .or_else(|| macro_snap.and_then(|m| m.btc_dominance_pct));
                stat_cells.push((
                    "BTC Dom",
                    btc_d.map_or_else(|| "—".to_owned(), |v| format!("{v:.2}%")),
                    pal.flare_warm,
                ));

                if let Some(d) = deriv.filter(|d| d.long_short_ratio > 0.0) {
                    stat_cells.push((
                        "L/S Ratio",
                        format!("{:.2} ({:.0}% L)", d.long_short_ratio, d.long_account_pct),
                        if d.long_short_ratio >= 1.0 {
                            pal.up_text
                        } else {
                            pal.down
                        },
                    ));
                }
                if let Some(fg) = fund
                    .and_then(|f| f.fear_greed_index)
                    .or_else(|| macro_snap.and_then(|m| m.fear_greed_value))
                {
                    let fg_lbl = fund
                        .and_then(|f| f.fear_greed_label.as_deref())
                        .or_else(|| macro_snap.and_then(|m| m.fear_greed_label.as_deref()))
                        .unwrap_or("");
                    stat_cells.push((
                        "Fear & Greed",
                        if fg_lbl.is_empty() {
                            format!("{fg}/100")
                        } else {
                            format!("{fg} · {fg_lbl}")
                        },
                        if fg >= 60 {
                            t3_soft_emerald(pal)
                        } else if fg <= 40 {
                            t3_soft_rose(pal)
                        } else {
                            t3_soft_amber(pal)
                        },
                    ));
                }
            } else {
                stat_cells.push((
                    "Mkt Cap",
                    fund.and_then(|f| f.market_cap)
                        .map_or_else(|| "—".to_owned(), format_compact_usd),
                    pal.fg_bright,
                ));
                stat_cells.push((
                    "P/E (TTM)",
                    fund.and_then(|f| f.pe_ratio)
                        .map_or_else(|| "—".to_owned(), |v| format!("{v:.2}x")),
                    pal.fg_bright,
                ));
                stat_cells.push((
                    "EPS (TTM)",
                    fund.and_then(|f| f.eps_ttm)
                        .map_or_else(|| "—".to_owned(), |v| format!("${v:.2}")),
                    pal.fg_soft,
                ));
                let range_52w = match (
                    fund.and_then(|f| f.low_52w),
                    fund.and_then(|f| f.high_52w),
                ) {
                    (Some(lo), Some(hi)) => format!("{}–{}", format_price(lo), format_price(hi)),
                    _ => "—".to_owned(),
                };
                stat_cells.push(("52W Range", range_52w, pal.fg_soft));
                stat_cells.push((
                    "Avg Vol",
                    fund.and_then(|f| f.avg_volume)
                        .or_else(|| fund.and_then(|f| f.volume))
                        .map_or_else(|| "—".to_owned(), format_compact_num),
                    pal.fg_soft,
                ));
                let div_beta = match (
                    fund.and_then(|f| f.dividend_yield_pct),
                    fund.and_then(|f| f.beta),
                ) {
                    (Some(d), Some(b)) => format!("{d:.2}% · β{b:.2}"),
                    (Some(d), None) => format!("{d:.2}%"),
                    (None, Some(b)) => format!("β {b:.2}"),
                    (None, None) => "—".to_owned(),
                };
                stat_cells.push(("Div / Beta", div_beta, pal.fg_soft));
            }

            let mut stats_grid = div().flex().flex_wrap().gap(px(4.0));
            for (k, v, col) in stat_cells {
                stats_grid = stats_grid.child(
                    div()
                        .w(px(130.0))
                        .px(px(6.0))
                        .py(px(3.5))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(8.5))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(k),
                        )
                        .child(
                            div()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgba(col))
                                .child(v),
                        ),
                );
            }

            // Clickable top 3 live headlines for the active symbol
            let live_hl: Vec<(String, String, String)> = self
                .engine
                .live_news_for_symbol(&sym_key)
                .into_iter()
                .take(3)
                .map(|h| (h.published_ago.clone(), h.title.clone(), h.url.clone()))
                .collect();

            let mut hl_col = div().flex().flex_col().gap(px(3.0));
            if live_hl.is_empty() {
                hl_col = hl_col.child(
                    div()
                        .text_size(px(9.5))
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(if self.offline_mode {
                            "Offline mode — live headlines paused"
                        } else {
                            "Syncing live headlines…"
                        }),
                );
            } else {
                for (h_idx, (age, title, url)) in live_hl.into_iter().enumerate() {
                    let row = div()
                        .id(SharedString::from(format!("wl-hl-{h_idx}")))
                        .flex()
                        .gap(px(5.0))
                        .px(px(4.0))
                        .py(px(2.5))
                        .rounded(px(4.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .text_size(px(9.5))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if !url.is_empty() {
                                    this.open_external_url_async(url.clone(), cx);
                                }
                            }),
                        )
                        .child(
                            div()
                                .font_family(crate::MONO_FONT)
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(age),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_color(to_gpui_rgba(pal.fg_soft))
                                .child(truncate_chars(&title, 44)),
                        );
                    hl_col = hl_col.child(motion::interactive_row(row, pal.surface_elev, pal));
                }
            }

            let research = div()
                .id("wl-research-scroll")
                .flex_shrink_0()
                .max_h(px(268.0))
                .overflow_y_scroll()
                .p(px(9.0))
                .border_t_1()
                .border_color(to_gpui_rgba(pal.chrome_line))
                .bg(to_gpui_rgba(pal.surface_elev))
                .flex()
                .flex_col()
                .gap(px(6.0))
                // Active symbol header + live session badge
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(10.5))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_bright))
                                .child(format!("{sym_short} · {sym_class}")),
                        )
                        .child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(to_gpui_rgba(as_bg))
                                .font_family(crate::MONO_FONT)
                                .text_size(px(8.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(as_fg))
                                .child(active_sess.badge_label()),
                        ),
                )
                // Live Fundamentals / Market Stats Grid
                .child(stats_grid)
                // Today range visual low..high dot bar
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(format!(
                                    "L {}",
                                    if day_low.is_finite() {
                                        format_price(day_low)
                                    } else {
                                        "—".to_owned()
                                    }
                                ))
                                .child(format!(
                                    "H {}",
                                    if day_high.is_finite() {
                                        format_price(day_high)
                                    } else {
                                        "—".to_owned()
                                    }
                                )),
                        )
                        .child(
                            div()
                                .relative()
                                .w(px(268.0))
                                .h(px(6.0))
                                .rounded(px(99.0))
                                .bg(to_gpui_rgba(pal.border))
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(-2.0))
                                        .left(px(dot_left))
                                        .w(px(10.0))
                                        .h(px(10.0))
                                        .rounded(px(99.0))
                                        .bg(to_gpui_rgba(pal.fg_bright)),
                                ),
                        ),
                )
                // Technical reading (live RSI-14 + EMA-20/50 Buy/Sell/Neutral meter)
                .child(
                    div()
                        .pt(px(2.0))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(10.0))
                                .child(
                                    div()
                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                        .child("Technical reading"),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgba(tech_col))
                                        .child(tech_lbl),
                                ),
                        )
                        .child(
                            div()
                                .relative()
                                .flex()
                                .w(px(268.0))
                                .h(px(5.0))
                                .rounded(px(99.0))
                                .child(div().flex_1().h_full().bg(to_gpui_rgba(pal.down)))
                                .child(div().flex_1().h_full().bg(to_gpui_rgba(pal.border_strong)))
                                .child(div().flex_1().h_full().bg(to_gpui_rgba(pal.up)))
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(-2.0))
                                        .left(px(tech_norm * 258.0))
                                        .w(px(8.0))
                                        .h(px(9.0))
                                        .rounded(px(2.0))
                                        .bg(to_gpui_rgba(pal.fg_bright)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child(format!(
                                    "RSI14 {}",
                                    rsi_val.map_or_else(|| "—".to_owned(), |v| format!("{v:.1}"))
                                ))
                                .child(format!(
                                    "EMA20/50 {}",
                                    match (ema20_val, ema50_val) {
                                        (Some(a), Some(b)) if a >= b => "Bull",
                                        (Some(_), Some(_)) => "Bear",
                                        _ => "—",
                                    }
                                )),
                        ),
                )
                .child(div().h(px(1.0)).bg(to_gpui_rgba(pal.border_faint)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("Live Headlines"),
                        )
                        .child(motion::interactive_pill(
                            div()
                                .id("wl-open-all-news")
                                .px(px(4.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .text_size(px(9.0))
                                .text_color(to_gpui_rgba(pal.quant_text))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.watchlist_dock_tab = WatchlistDockTab::News;
                                        cx.notify();
                                    }),
                                )
                                .child("All News →"),
                            pal.surface_elev,
                            pal,
                        )),
                )
                .child(hl_col);

            root = root.child(research);
        }

        root
    }

    /// Order Panel (Paper Equity bar, BUY/SELL, Market/Limit/Stop, editable Qty/Limit/SL/TP, Smart Router).
    fn render_order_panel(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let acct = compute_paper_account(self);
        let qty = self
            .inputs
            .get(InputTarget::OrderQty)
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(self.order_qty);
        let side_buy = self.order_ticket.side_buy;
        let kind = self.order_ticket.kind;

        let equity_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(to_gpui_rgba(pal.surface_elev))
            .border_1()
            .border_color(to_gpui_rgba(pal.border))
            .font_family(crate::MONO_FONT)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Paper Account Equity"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(format!("${:.2}", acct.equity)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Unrealized PnL"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(if acct.unrealized_pnl >= 0.0 {
                                pal.up_text
                            } else {
                                pal.down
                            }))
                            .child(format!("{:+.2}", acct.unrealized_pnl)),
                    ),
            );

        let buy_tab_base = div()
            .id("ord-side-buy")
            .flex_1()
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(to_gpui_rgba(if side_buy { pal.up } else { pal.surface_elev }))
            .flex()
            .justify_center()
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(to_gpui_rgba(if side_buy {
                Rgba8::rgb(255, 255, 255)
            } else {
                pal.fg_soft
            }))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.order_ticket.side_buy = true;
                    this.clear_cached_route_plan();
                    cx.notify();
                }),
            )
            .child("BUY");
        let sell_tab_base = div()
            .id("ord-side-sell")
            .flex_1()
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(to_gpui_rgba(if !side_buy { pal.down } else { pal.surface_elev }))
            .flex()
            .justify_center()
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(to_gpui_rgba(if !side_buy {
                Rgba8::rgb(255, 255, 255)
            } else {
                pal.fg_soft
            }))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.order_ticket.side_buy = false;
                    this.clear_cached_route_plan();
                    cx.notify();
                }),
            )
            .child("SELL");

        let side_tabs = div()
            .flex()
            .gap(px(5.0))
            .child(if side_buy {
                motion::interactive_primary_btn(buy_tab_base, pal.up)
            } else {
                motion::interactive_pill(buy_tab_base, pal.surface_elev, pal)
            })
            .child(if !side_buy {
                motion::interactive_primary_btn(sell_tab_base, pal.down)
            } else {
                motion::interactive_pill(sell_tab_base, pal.surface_elev, pal)
            });

        let stop_limit_on = self.order_ticket.stop_limit_mode;
        let trailing_on = self.order_ticket.trailing_stop_mode;
        let tif_active = self.order_ticket.tif.clone();
        let reduce_only = self.order_ticket.reduce_only;
        let post_only = self.order_ticket.post_only;

        let mut kind_tabs = div().flex().flex_wrap().gap(px(3.0));
        let pro_types: [(&str, OrderKind, bool, bool); 5] = [
            ("Market", OrderKind::Market, false, false),
            ("Limit", OrderKind::Limit, false, false),
            ("Stop", OrderKind::Stop, false, false),
            ("Stop-Lim", OrderKind::Stop, true, false),
            ("Trail", OrderKind::Stop, false, true),
        ];
        for (idx, (lbl, k, sl_m, tr_m)) in pro_types.into_iter().enumerate() {
            let sel = kind == k && stop_limit_on == sl_m && trailing_on == tr_m;
            let k_bg = if sel { pal.selected_bg } else { pal.bg };
            let k_bdr = if sel {
                pal.border_strong
            } else {
                pal.border_faint
            };
            kind_tabs = kind_tabs.child(motion::interactive_outlined(
                div()
                    .id(SharedString::from(format!("ord-k-{idx}")))
                    .flex_1()
                    .min_w(px(46.0))
                    .py(px(3.5))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(k_bg))
                    .border_1()
                    .border_color(to_gpui_rgba(k_bdr))
                    .flex()
                    .justify_center()
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgba(if sel { pal.fg_bright } else { pal.fg_muted }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.order_ticket.kind = k;
                            this.order_ticket.stop_limit_mode = sl_m;
                            this.order_ticket.trailing_stop_mode = tr_m;
                            this.clear_cached_route_plan();
                            cx.notify();
                        }),
                    )
                    .child(lbl),
                k_bg,
                k_bdr,
                pal,
            ));
        }

        let mut tif_flags_row = div().flex().items_center().justify_between().gap(px(4.0));
        let mut tif_pills = div().flex().items_center().gap(px(3.0));
        for (t_idx, tif_lbl) in ["GTC", "IOC", "FOK"].into_iter().enumerate() {
            let sel = tif_active.eq_ignore_ascii_case(tif_lbl);
            let tif_el = div()
                .id(SharedString::from(format!("ord-tif-{t_idx}")))
                .px(px(5.5))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.bg }))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .font_family(crate::MONO_FONT)
                .text_size(px(9.0))
                .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_muted }))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.order_ticket.tif = tif_lbl.to_owned();
                        this.clear_cached_route_plan();
                        cx.notify();
                    }),
                )
                .child(tif_lbl);
            tif_pills = tif_pills.child(if sel {
                motion::interactive_primary_btn(tif_el, pal.fg_bright)
            } else {
                motion::interactive_outlined(tif_el, pal.bg, pal.border_faint, pal)
            });
        }
        let ro_bg = if reduce_only { pal.selected_bg } else { pal.bg };
        let ro_bdr = if reduce_only {
            pal.accent_bright
        } else {
            pal.border_faint
        };
        let po_bg = if post_only { pal.selected_bg } else { pal.bg };
        let po_bdr = if post_only {
            pal.accent_bright
        } else {
            pal.border_faint
        };
        tif_flags_row = tif_flags_row
            .child(tif_pills)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(motion::interactive_outlined(
                        div()
                            .id("ord-reduce-only")
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(ro_bg))
                            .border_1()
                            .border_color(to_gpui_rgba(ro_bdr))
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgba(if reduce_only {
                                pal.fg_bright
                            } else {
                                pal.fg_muted
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.order_ticket.reduce_only = !this.order_ticket.reduce_only;
                                    this.clear_cached_route_plan();
                                    cx.notify();
                                }),
                            )
                            .child("RO"),
                        ro_bg,
                        ro_bdr,
                        pal,
                    ))
                    .child(motion::interactive_outlined(
                        div()
                            .id("ord-post-only")
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(po_bg))
                            .border_1()
                            .border_color(to_gpui_rgba(po_bdr))
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgba(if post_only {
                                pal.fg_bright
                            } else {
                                pal.fg_muted
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.order_ticket.post_only = !this.order_ticket.post_only;
                                    this.clear_cached_route_plan();
                                    cx.notify();
                                }),
                            )
                            .child("PO"),
                        po_bg,
                        po_bdr,
                        pal,
                    )),
            );

        let mut qty_row = div().flex().gap(px(4.0));
        for (idx, preset) in [0.1_f64, 0.25, 0.5, 1.0, 2.0].into_iter().enumerate() {
            let active = (qty - preset).abs() < 1e-6;
            let qty_el = div()
                .id(SharedString::from(format!("ord-qty-{idx}")))
                .flex_1()
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(if active {
                    pal.fg_bright
                } else {
                    pal.surface_elev
                }))
                .font_family(crate::MONO_FONT)
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(if active { pal.bg } else { pal.fg_soft }))
                .flex()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.order_qty = preset;
                        this.inputs.set(InputTarget::OrderQty, format!("{preset}"));
                        this.clear_cached_route_plan();
                        cx.notify();
                    }),
                )
                .child(format!("{preset}"));
            qty_row = qty_row.child(if active {
                motion::interactive_primary_btn(qty_el, pal.fg_bright)
            } else {
                motion::interactive_pill(qty_el, pal.surface_elev, pal)
            });
        }

        let mut body = div()
            .flex()
            .flex_col()
            .p(px(9.0))
            .gap(px(7.0))
            .overflow_hidden()
            .child(equity_bar)
            .child(side_tabs)
            .child(kind_tabs)
            .child(tif_flags_row)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("Quantity"),
                    )
                    .child(render_compact_input(
                        self,
                        "in-order-qty",
                        InputTarget::OrderQty,
                        "0.50",
                        pal,
                        cx,
                    ))
                    .child(qty_row),
            )
            .when(stop_limit_on || trailing_on, |el| {
                if stop_limit_on {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Stop Trigger Price"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-order-stop-px",
                                InputTarget::OrderStopPrice,
                                "Trigger price",
                                pal,
                                cx,
                            )),
                    )
                } else {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Trailing Offset (bps)"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-order-trail-bps",
                                InputTarget::OrderTrailingBps,
                                "50",
                                pal,
                                cx,
                            )),
                    )
                }
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(if stop_limit_on {
                                "Limit Execution Price"
                            } else if trailing_on {
                                "Optional Activation Price"
                            } else {
                                match kind {
                                    OrderKind::Market => {
                                        "Limit / Reference Price (Click Book to fill)"
                                    }
                                    OrderKind::Limit => "Limit Price",
                                    OrderKind::Stop => "Stop Trigger Price",
                                }
                            }),
                    )
                    .child(render_compact_input(
                        self,
                        "in-order-limit",
                        InputTarget::OrderLimitPrice,
                        "Market NBBO",
                        pal,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Stop Loss"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-order-sl",
                                InputTarget::OrderStopLoss,
                                "Optional",
                                pal,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                    .child("Take Profit"),
                            )
                            .child(render_compact_input(
                                self,
                                "in-order-tp",
                                InputTarget::OrderTakeProfit,
                                "Optional",
                                pal,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(motion::interactive_outlined(
                        div()
                            .id("router-plan-btn")
                            .flex_1()
                            .py(px(7.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border_strong))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let live_qty = this
                                        .inputs
                                        .get(InputTarget::OrderQty)
                                        .trim()
                                        .parse::<f64>()
                                        .ok()
                                        .filter(|v| v.is_finite() && *v > 0.0)
                                        .unwrap_or(this.order_qty);
                                    let live_side = if this.order_ticket.side_buy {
                                        "buy"
                                    } else {
                                        "sell"
                                    };
                                    this.dispatch_command(
                                        "router:plan",
                                        json!({ "side": live_side, "quantity": live_qty }),
                                        cx,
                                    );
                                }),
                            )
                            .child("Plan Route"),
                        pal.surface_elev,
                        pal.border_strong,
                        pal,
                    ))
                    .child(motion::interactive_primary_btn(
                        div()
                            .id("router-exec-paper")
                            .flex_1()
                            .py(px(7.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(if side_buy { pal.up } else { pal.down }))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let parse_opt = |t: InputTarget| -> Option<f64> {
                                        this.inputs
                                            .get(t)
                                            .trim()
                                            .replace(',', "")
                                            .parse::<f64>()
                                            .ok()
                                            .filter(|v| v.is_finite() && *v > 0.0)
                                    };
                                    let live_qty = parse_opt(InputTarget::OrderQty)
                                        .unwrap_or(this.order_qty);
                                    let live_side_buy = this.order_ticket.side_buy;
                                    let live_side_str = if live_side_buy { "buy" } else { "sell" };
                                    let live_kind = this.order_ticket.kind;
                                    let order_type = if this.order_ticket.stop_limit_mode {
                                        "stop-limit"
                                    } else if this.order_ticket.trailing_stop_mode {
                                        "trailing-stop"
                                    } else {
                                        match live_kind {
                                            OrderKind::Market => "market",
                                            OrderKind::Limit => "limit",
                                            OrderKind::Stop => "stop",
                                        }
                                    };
                                    let limit_px = parse_opt(InputTarget::OrderLimitPrice);
                                    let stop_px = parse_opt(InputTarget::OrderStopPrice);
                                    let trail_bps = parse_opt(InputTarget::OrderTrailingBps);
                                    let sl_px = parse_opt(InputTarget::OrderStopLoss);
                                    let tp_px = parse_opt(InputTarget::OrderTakeProfit);
                                    let matching_plan_id = if order_type == "market"
                                        && limit_px.is_none()
                                        && !this.order_ticket.reduce_only
                                        && !this.order_ticket.post_only
                                    {
                                        this.cached_route_plan_matches(live_side_buy, live_qty)
                                            .map(|p| p.plan_id.clone())
                                    } else {
                                        None
                                    };
                                    let mut payload = if let Some(plan_id) = matching_plan_id {
                                        json!({
                                            "planId": plan_id,
                                            "orderType": "market",
                                            "timeInForce": this.order_ticket.tif
                                        })
                                    } else {
                                        json!({
                                            "side": live_side_str,
                                            "quantity": live_qty,
                                            "orderType": order_type,
                                            "timeInForce": this.order_ticket.tif,
                                            "reduceOnly": this.order_ticket.reduce_only,
                                            "postOnly": this.order_ticket.post_only
                                        })
                                    };
                                    if let Some(obj) = payload.as_object_mut() {
                                        if let Some(lp) = limit_px {
                                            obj.insert("limitPrice".to_owned(), json!(lp));
                                        }
                                        if let Some(sp) = stop_px {
                                            obj.insert("stopPrice".to_owned(), json!(sp));
                                            obj.insert("triggerPrice".to_owned(), json!(sp));
                                        }
                                        if let Some(tb) = trail_bps
                                            && this.order_ticket.trailing_stop_mode
                                        {
                                            obj.insert("trailingOffsetBps".to_owned(), json!(tb));
                                        }
                                        if let Some(sl) = sl_px {
                                            obj.insert("stopLoss".to_owned(), json!(sl));
                                        }
                                        if let Some(tp) = tp_px {
                                            obj.insert("takeProfit".to_owned(), json!(tp));
                                        }
                                    }
                                    this.dispatch_command("router:executePaper", payload, cx);
                                    this.dispatch_command(
                                        "bottom:set",
                                        json!({ "tab": "orders", "open": true }),
                                        cx,
                                    );
                                }),
                            )
                            .child(if stop_limit_on {
                                if side_buy { "Stop-Limit BUY" } else { "Stop-Limit SELL" }
                            } else if trailing_on {
                                if side_buy { "Trailing BUY" } else { "Trailing SELL" }
                            } else {
                                match (kind, side_buy) {
                                    (OrderKind::Market, true) => "Execute BUY",
                                    (OrderKind::Market, false) => "Execute SELL",
                                    (OrderKind::Limit, true) => "Place Limit BUY",
                                    (OrderKind::Limit, false) => "Place Limit SELL",
                                    (OrderKind::Stop, true) => "Place Stop BUY",
                                    (OrderKind::Stop, false) => "Place Stop SELL",
                                }
                            }),
                        if side_buy { pal.up } else { pal.down },
                    )),
            );

        if let Some(plan) = self.cached_route_plan_matches(side_buy, qty) {
            let mut legs = div()
                .p(px(7.0))
                .rounded(px(7.0))
                .bg(to_gpui_rgba(pal.surface_elev))
                .border_1()
                .border_color(to_gpui_rgba(pal.border))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .font_family(crate::MONO_FONT)
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_bright))
                        .child(format!(
                            "{} · VWAP {} · {:.2}bp",
                            plan.plan_id,
                            format_price(plan.vwap_price),
                            plan.estimated_slippage_bps
                        )),
                );
            for leg in &plan.legs {
                legs = legs.child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(10.0))
                        .text_color(to_gpui_rgba(pal.fg_soft))
                        .child(format!("{} ({}ms)", leg.venue.as_str().to_uppercase(), leg.latency_ms))
                        .child(format!("{:.3} @ {}", leg.quantity, format_price(leg.expected_price))),
                );
            }
            body = body.child(legs);
        }

        // 4-Venue NBBO Breakdown
        if let Some(sym_id) = self.engine.active_symbol() {
            let books = self.engine.liquidity.fresh_books_for(&sym_id);
            if !books.is_empty() {
                let mut v_card = div()
                    .p(px(8.0))
                    .rounded(px(7.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .font_family(crate::MONO_FONT)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("4-Venue NBBO · Fee · RTT")
                            .child("Bid / Ask"),
                    );
                for book in books {
                    let b_px = book.best_bid().map_or(0.0, |l| l.price);
                    let a_px = book.best_ask().map_or(0.0, |l| l.price);
                    v_card = v_card.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(10.0))
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(format!(
                                        "{} {:.1}bp {}ms",
                                        book.venue.as_str().to_uppercase(),
                                        book.fee_bps,
                                        book.latency_ms
                                    )),
                            )
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                    .child(format!("{} / {}", format_price(b_px), format_price(a_px))),
                            ),
                    );
                }
                body = body.child(v_card);
            }
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .child(self.dock_panel_header("Order Panel · Smart Router", pal, cx))
            .child(body)
    }

    /// Alerts Panel with editable Price/Message, 4 condition pills, Create/Evaluate, rule toggle/delete, and fired events.
    fn render_alerts_panel(&self, pal: ThemePalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut cond_pills = div().flex().flex_wrap().gap(px(4.0));
        for (idx, c) in AlertConditionKind::ALL.into_iter().enumerate() {
            let sel = self.alert_condition == c;
            let pill_base = div()
                .id(SharedString::from(format!("alr-cond-{idx}")))
                .px(px(6.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.surface_elev }))
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.alert_condition = c;
                        cx.notify();
                    }),
                )
                .child(c.label());
            cond_pills = cond_pills.child(if sel {
                motion::interactive_primary_btn(pill_base, pal.fg_bright)
            } else {
                motion::interactive_pill(pill_base, pal.surface_elev, pal)
            });
        }

        let mut body = div()
            .flex()
            .flex_col()
            .p(px(9.0))
            .gap(px(7.0))
            .overflow_hidden()
            .child(cond_pills)
            .child(
                div()
                    .flex()
                    .gap(px(5.0))
                    .child(render_compact_input(
                        self,
                        "in-alert-px",
                        InputTarget::AlertPrice,
                        "Target Price...",
                        pal,
                        cx,
                    )),
            )
            .child(render_compact_input(
                self,
                "in-alert-msg",
                InputTarget::AlertMessage,
                "Alert message...",
                pal,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(motion::interactive_primary_btn(
                        div()
                            .id("alert-add")
                            .flex_1()
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(pal.fg_bright))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.bg))
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    submit_input(this, InputTarget::AlertPrice, cx);
                                }),
                            )
                            .child("Create Alert"),
                        pal.fg_bright,
                    ))
                    .child(motion::interactive_outlined(
                        div()
                            .id("alert-eval")
                            .flex_1()
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border))
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg))
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command("alerts:evaluate", json!({}), cx);
                                }),
                            )
                            .child("Evaluate"),
                        pal.surface_elev,
                        pal.border,
                        pal,
                    )),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(format!("Active Rules ({})", self.engine.alerts.rules.len())),
            );

        for (idx, rule) in self.engine.alerts.rules.iter().enumerate() {
            let rid_tog = rule.id.clone();
            let rid_del = rule.id.clone();
            let active = rule.active;
            let status_dot: AnyElement = if active {
                motion::pulsing_dot(
                    SharedString::from(format!("alr-dot-{}", rule.id)),
                    7.0,
                    pal.up,
                )
                .into_any_element()
            } else {
                div()
                    .w(px(7.0))
                    .h(px(7.0))
                    .flex_shrink_0()
                    .rounded(px(99.0))
                    .bg(to_gpui_rgba(pal.fg_muted))
                    .into_any_element()
            };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .p(px(5.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .child(motion::interactive_row(
                        div()
                            .id(SharedString::from(format!("alr-tog-{idx}")))
                            .flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .px(px(4.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(is_now_active) =
                                        this.engine.toggle_alert_rule(&rid_tog)
                                    {
                                        this.status_banner = format!(
                                            "Alert {rid_tog} {}",
                                            if is_now_active { "resumed" } else { "paused" }
                                        );
                                        this.flush_storage_async(cx);
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(status_dot)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w(px(0.0))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .child(rule.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .font_family(crate::MONO_FONT)
                                                    .text_size(px(9.5))
                                                    .text_color(to_gpui_rgba(pal.fg_muted))
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .child(format!(
                                                        "{} · {:?}",
                                                        rule.instrument.symbol_part(),
                                                        rule.condition
                                                    )),
                                            ),
                                    ),
                            )
                            .child(motion::spring_toggle_visual(
                                SharedString::from(format!("alr-sw-{}", rule.id)),
                                active,
                                28.0,
                                16.0,
                                12.0,
                                pal.up,
                                pal.border_strong,
                                Rgba8::rgb(255, 255, 255),
                            )),
                        pal.surface_elev,
                        pal,
                    ))
                    .child(motion::interactive_icon_btn(
                        div()
                            .id(SharedString::from(format!("alr-del-{idx}")))
                            .p(px(4.0))
                            .rounded(px(4.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if this.engine.remove_alert_rule(&rid_del) {
                                        this.status_banner = format!("Deleted alert {rid_del}");
                                        this.flush_storage_async(cx);
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(icon(IconKind::Trash, 12.0, to_gpui_rgba(pal.fg_muted))),
                        false,
                        pal,
                    )),
            );
        }

        if !self.engine.alerts.events.is_empty() {
            body = body.child(
                div()
                    .pt(px(4.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.flare_warm))
                    .child(format!("Fired Events ({})", self.engine.alerts.events.len())),
            );
            for ev in self.engine.alerts.events.iter().rev().take(4) {
                body = body.child(
                    div()
                        .p(px(6.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .text_size(px(10.0))
                        .text_color(to_gpui_rgba(pal.fg_soft))
                        .child(ev.message.clone()),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .child(self.dock_panel_header("Alerts", pal, cx))
            .child(body)
    }

    /// Trade Journal with editable Note input, Tag pills, saved journal_entries, and paper receipts.
    fn render_journal_panel(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tags = ["Breakout", "Liquidity Sweep", "Mean Reversion", "Execution"];
        let mut tag_row = div().flex().flex_wrap().gap(px(4.0));
        for (idx, tag) in tags.into_iter().enumerate() {
            let sel = self.journal_tag == tag;
            let tag_el = div()
                .id(SharedString::from(format!("jrn-tag-{idx}")))
                .px(px(6.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(to_gpui_rgba(if sel { pal.fg_bright } else { pal.surface_elev }))
                .text_size(px(10.0))
                .text_color(to_gpui_rgba(if sel { pal.bg } else { pal.fg_soft }))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.journal_tag = tag.to_owned();
                        cx.notify();
                    }),
                )
                .child(tag);
            tag_row = tag_row.child(if sel {
                motion::interactive_primary_btn(tag_el, pal.fg_bright)
            } else {
                motion::interactive_pill(tag_el, pal.surface_elev, pal)
            });
        }

        let mut body = div()
            .flex()
            .flex_col()
            .p(px(9.0))
            .gap(px(7.0))
            .overflow_hidden()
            .child(tag_row)
            .child(render_text_input(
                self,
                "in-journal-note",
                InputTarget::JournalNote,
                "Record trade thesis, execution note, or post-trade review...",
                pal,
                false,
                cx,
            ))
            .child(motion::interactive_primary_btn(
                div()
                    .id("jrn-save-btn")
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.fg_bright))
                    .flex()
                    .justify_center()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.bg))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            submit_input(this, InputTarget::JournalNote, cx);
                        }),
                    )
                    .child("Save Note"),
                pal.fg_bright,
            ))
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(format!(
                        "Journal Notes ({})",
                        self.engine.workspace.journal_entries.len()
                    )),
            );

        for (j_idx, entry) in self.engine.workspace.journal_entries.iter().rev().take(8).enumerate() {
            let entry_id_del = entry.id.clone();
            body = body.child(
                div()
                    .p(px(7.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(10.0))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.quant_text))
                                    .child(entry.tag.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .font_family(crate::MONO_FONT)
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .child(entry.symbol.clone()),
                                    )
                                    .child(motion::tactile_active(
                                        div()
                                            .id(SharedString::from(format!("jrn-del-{j_idx}")))
                                            .px(px(4.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .text_size(px(10.0))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .hover(move |s| {
                                                s.bg(to_gpui_rgba(motion::hover_tint(
                                                    pal.surface_elev,
                                                    pal,
                                                )))
                                                .text_color(to_gpui_rgba(pal.down))
                                            })
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.dispatch_command(
                                                        "journal:delete",
                                                        json!({ "id": entry_id_del }),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("×"),
                                        motion::active_tint(pal.surface_elev, pal),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg))
                            .child(entry.note.clone()),
                    ),
            );
        }

        if !self.engine.router.receipts.is_empty() {
            body = body.child(
                div()
                    .pt(px(4.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child("Paper Execution Receipts"),
            );
            for r in self.engine.router.receipts.iter().rev().take(4) {
                body = body.child(
                    div()
                        .p(px(6.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.bg))
                        .border_1()
                        .border_color(to_gpui_rgba(pal.border_faint))
                        .font_family(crate::MONO_FONT)
                        .text_size(px(10.0))
                        .text_color(to_gpui_rgba(pal.fg_soft))
                        .child(format!(
                            "{} {:?} {:.3} {} @ {:.2}",
                            r.receipt_id,
                            r.side,
                            r.filled_qty,
                            r.instrument.symbol_part(),
                            r.avg_price
                        )),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .child(self.dock_panel_header("Journal", pal, cx))
            .child(body)
    }

    /// Pine v6 Strategy Editor with real multiline input, Run/Save/Copy/+New/Maximize, and collapsible Logs drawer.
    fn render_pine_panel(&self, pal: ThemePalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let logs_open = self.pine_logs_open;
        let max_on = self.pine_maximized;

        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(motion::interactive_primary_btn(
                        div()
                            .id("pine-run-bt")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(to_gpui_rgba(pal.fg_bright))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.bg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let src = this.inputs.get(InputTarget::PineEditor).to_owned();
                                    this.dispatch_command(
                                        "pine:updateScript",
                                        json!({ "source": src }),
                                        cx,
                                    );
                                    this.dispatch_command(
                                        "quant:backtest",
                                        json!({ "usePine": true }),
                                        cx,
                                    );
                                    if let Some(bt) = &this.engine.last_backtest {
                                        for log_line in &bt.logs {
                                            this.pine_logs.push(log_line.clone());
                                        }
                                        this.pine_logs.push(format!(
                                            "[Pine v6] {}: PnL ${:+.2} ({:+.2}%) · Win {:.1}% · Sharpe {:.2} · DD {:.2}%",
                                            bt.script_title,
                                            bt.summary.net_profit,
                                            bt.metrics.net_profit_pct,
                                            bt.metrics.win_rate_pct,
                                            bt.metrics.sharpe_ratio,
                                            bt.summary.max_drawdown * 100.0
                                        ));
                                    }
                                    this.pine_logs_open = true;
                                    this.dispatch_command(
                                        "bottom:set",
                                        json!({ "tab": "backtest", "open": true }),
                                        cx,
                                    );
                                }),
                            )
                            .child("Run"),
                        pal.fg_bright,
                    ))
                    .child(motion::interactive_outlined(
                        div()
                            .id("pine-save")
                            .px(px(7.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border))
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let src = this.inputs.get(InputTarget::PineEditor).to_owned();
                                    this.dispatch_command(
                                        "pine:updateScript",
                                        json!({ "source": src }),
                                        cx,
                                    );
                                    this.dispatch_command(
                                        "quant:saveStrategy",
                                        json!({ "name": "GALER Pine v6 Strategy" }),
                                        cx,
                                    );
                                    this.pine_logs
                                        .push("[Pine v6] Saved script to workspace.".to_owned());
                                    cx.notify();
                                }),
                            )
                            .child("Save"),
                        pal.surface_elev,
                        pal.border,
                        pal,
                    ))
                    .child(motion::interactive_pill(
                        div()
                            .id("pine-new")
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.inputs.set(
                                        InputTarget::PineEditor,
                                        "//@version=6\nstrategy(\"GALER Momentum SL/TP\", overlay=true)\nfast = ta.ema(close, 8)\nslow = ta.ema(close, 21)\nif ta.crossover(fast, slow)\n    strategy.entry(\"Long\", strategy.long)\n    strategy.exit(\"TP/SL\", \"Long\", stop=close * 0.985, limit=close * 1.03)\nif ta.crossunder(fast, slow)\n    strategy.close(\"Long\")\nplot(fast, title=\"EMA 8\", color=color.aqua)\nplot(slow, title=\"EMA 21\", color=color.orange)".to_owned(),
                                    );
                                    this.focused_input = Some(InputTarget::PineEditor);
                                    cx.notify();
                                }),
                            )
                            .child("+ New"),
                        pal.surface_elev,
                        pal,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(motion::interactive_icon_btn(
                        div()
                            .id("pine-copy")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let src = this.inputs.get(InputTarget::PineEditor).to_owned();
                                    let len = src.len();
                                    cx.write_to_clipboard(ClipboardItem::new_string(src));
                                    this.status_banner =
                                        format!("Copied Pine v6 script to clipboard ({len} bytes)");
                                    cx.notify();
                                }),
                            )
                            .child(icon(IconKind::Copy, 12.0, to_gpui_rgba(pal.fg_muted))),
                        false,
                        pal,
                    ))
                    .child(motion::interactive_icon_btn(
                        div()
                            .id("pine-max")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(if max_on { pal.selected_bg } else { pal.bg }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.pine_maximized = !this.pine_maximized;
                                    cx.notify();
                                }),
                            )
                            .child(icon(
                                IconKind::Fullscreen,
                                12.0,
                                to_gpui_rgba(if max_on {
                                    pal.fg_bright
                                } else {
                                    pal.fg_muted
                                }),
                            )),
                        max_on,
                        pal,
                    )),
            );

        let mut logs_section = div()
            .border_t_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .bg(to_gpui_rgba(pal.surface_elev))
            .flex()
            .flex_col()
            .child(motion::interactive_row(
                div()
                    .id("pine-logs-toggle")
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(9.0))
                    .py(px(5.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.pine_logs_open = !this.pine_logs_open;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child("Logs · Pine v6"),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(if logs_open { "▾" } else { "▸" }),
                    ),
                pal.surface_elev,
                pal,
            ));

        if logs_open {
            let mut log_rows = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(9.0))
                .pb(px(8.0))
                .font_family(crate::MONO_FONT)
                .text_size(px(9.5));
            for line in self.pine_logs.iter().rev().take(6).rev() {
                log_rows = log_rows.child(
                    div()
                        .text_color(to_gpui_rgba(pal.quant_text))
                        .child(line.clone()),
                );
            }
            logs_section = logs_section.child(motion::animate_enter_y(
                "pine-logs-body",
                4.0,
                motion::DUR_FAST,
                log_rows,
            ));
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .child(self.dock_panel_header("Pine Editor", pal, cx))
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .p(px(8.0))
                    .overflow_hidden()
                    .child(render_text_input(
                        self,
                        "in-pine-editor",
                        InputTarget::PineEditor,
                        "//@version=6\nstrategy(\"GALER EMA Cross\", overlay=true)",
                        pal,
                        true,
                        cx,
                    )),
            )
            .child(logs_section)
    }

    /// Object Tree hierarchy: Main chart -> Symbol + Volume -> Indicators (Eye/Trash) -> Compares -> Drawings (Lock/Trash) + Clear All.
    fn render_object_tree_panel(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let cell = self.engine.workspace.active_cell();
        let sym_lbl = cell.map_or_else(
            || "BTCUSDT".to_owned(),
            |c| format!("{} · {}", c.symbol.symbol_part(), c.timeframe.label()),
        );
        let inds = cell.map(|c| c.indicators.clone()).unwrap_or_default();
        let hidden = cell.map(|c| c.hidden_indicators.clone()).unwrap_or_default();
        let compares = cell.map(|c| c.compares.clone()).unwrap_or_default();
        let drawing_ids: Vec<String> = self
            .engine
            .drawings
            .objects
            .iter()
            .map(|d| d.id.clone())
            .collect();

        let mut body = div()
            .flex()
            .flex_col()
            .p(px(9.0))
            .gap(px(5.0))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(7.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.selected_bg))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child("Main chart")
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.quant_text))
                            .child(sym_lbl),
                    ),
            )
            .child(
                div()
                    .pl(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .child("├─ Price Series (OHLC)")
                    .child("└─ Volume Histogram"),
            )
            .child(
                div()
                    .pt(px(4.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(format!("Indicators ({})", inds.len())),
            );

        for (idx, slug) in inds.into_iter().enumerate() {
            let is_hidden = hidden.iter().any(|h| h == &slug);
            let s_vis = slug.clone();
            let s_rem = slug.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(if is_hidden {
                                pal.fg_muted
                            } else {
                                pal.fg_bright
                            }))
                            .child(slug),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(motion::interactive_icon_btn(
                                div()
                                    .id(SharedString::from(format!("ot-ind-eye-{idx}")))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.dispatch_command(
                                                "chart:toggleIndicatorVisibility",
                                                json!({ "slug": s_vis }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(icon(
                                        if is_hidden {
                                            IconKind::EyeOff
                                        } else {
                                            IconKind::Eye
                                        },
                                        12.0,
                                        to_gpui_rgba(if is_hidden {
                                            pal.fg_muted
                                        } else {
                                            pal.fg_soft
                                        }),
                                    )),
                                false,
                                pal,
                            ))
                            .child(motion::interactive_icon_btn(
                                div()
                                    .id(SharedString::from(format!("ot-ind-del-{idx}")))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.dispatch_command(
                                                "chart:removeIndicator",
                                                json!({ "slug": s_rem }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(icon(IconKind::Trash, 12.0, to_gpui_rgba(pal.fg_muted))),
                                false,
                                pal,
                            )),
                    ),
            );
        }

        if !compares.is_empty() {
            body = body.child(
                div()
                    .pt(px(4.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgba(pal.fg_muted))
                    .child(format!("Compare Overlays ({})", compares.len())),
            );
            for (idx, cmp) in compares.into_iter().enumerate() {
                let c_id = cmp.symbol.as_str().to_owned();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(to_gpui_rgba(pal.surface_elev))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded(px(99.0))
                                        .bg(hex_color(cmp.color_hex)),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(to_gpui_rgba(pal.fg_bright))
                                        .child(cmp.symbol.symbol_part().to_owned()),
                                ),
                        )
                        .child(motion::interactive_icon_btn(
                            div()
                                .id(SharedString::from(format!("ot-cmp-del-{idx}")))
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.dispatch_command(
                                            "chart:removeCompare",
                                            json!({ "symbol": c_id }),
                                            cx,
                                        );
                                    }),
                                )
                                .child("×"),
                            false,
                            pal,
                        )),
                );
            }
        }

        body = body.child(
            div()
                .pt(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgba(pal.fg_muted))
                        .child(format!("Drawings ({})", self.engine.drawings.objects.len())),
                )
                .when(!drawing_ids.is_empty(), |el| {
                    el.child(motion::interactive_pill(
                        div()
                            .id("ot-clear-all-drw")
                            .px(px(5.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.down))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    for id in &drawing_ids {
                                        this.dispatch_command(
                                            "chart:removeDrawing",
                                            json!({ "id": id }),
                                            cx,
                                        );
                                    }
                                }),
                            )
                            .child("Clear all"),
                        pal.bg,
                        pal,
                    ))
                }),
        );

        for (idx, drw) in self.engine.drawings.objects.iter().enumerate() {
            let did_lock = drw.id.clone();
            let did_del = drw.id.clone();
            let locked = drw.locked;
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(format!("{} · {}", drw.kind.label(), drw.id)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(motion::interactive_icon_btn(
                                div()
                                    .id(SharedString::from(format!("ot-drw-lock-{idx}")))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(o) = this
                                                .engine
                                                .drawings
                                                .objects
                                                .iter_mut()
                                                .find(|o| o.id == did_lock)
                                            {
                                                o.locked = !o.locked;
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(icon(
                                        IconKind::Lock,
                                        11.0,
                                        to_gpui_rgba(if locked {
                                            pal.flare_warm
                                        } else {
                                            pal.fg_muted
                                        }),
                                    )),
                                false,
                                pal,
                            ))
                            .child(motion::interactive_icon_btn(
                                div()
                                    .id(SharedString::from(format!("ot-drw-del-{idx}")))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.dispatch_command(
                                                "chart:removeDrawing",
                                                json!({ "id": did_del }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(icon(IconKind::Trash, 12.0, to_gpui_rgba(pal.fg_muted))),
                                false,
                                pal,
                            )),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .child(self.dock_panel_header("Object Tree", pal, cx))
            .child(body)
    }

    /// Data Window: live hovered-bar OHLCV + change % + computed attached indicator values at hovered bar + NBBO spread.
    fn render_data_window_panel(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let cell = self.engine.workspace.active_cell();
        let sym = cell.map(|c| c.symbol.clone());
        let tf = self.engine.active_timeframe();
        let nbbo = sym.as_ref().and_then(|s| self.engine.liquidity.nbbo(s).ok());
        let series = sym.as_ref().and_then(|s| {
            self.engine
                .series_cache
                .get(&(s.as_str().to_owned(), tf.seconds))
        });

        let mut rows: Vec<(String, String, Option<Rgba8>)> = Vec::new();
        rows.push((
            "Symbol".to_owned(),
            sym.as_ref()
                .map_or_else(|| "-".to_owned(), |s| format!("{} · {}", s.as_str(), tf.label())),
            None,
        ));

        if let Some(s) = series {
            let all_bars: Vec<Bar> = s.iter().collect();
            let total = all_bars.len();
            let vis = cell.map_or(120, |c| c.visible_bars).clamp(15, total.max(15));
            let back_shift = cell.map_or(0, |c| (-c.right_offset).max(0) as usize);
            let end_idx = total.saturating_sub(back_shift).max(vis.min(total));
            let start_idx = end_idx.saturating_sub(vis);

            let vis_len = end_idx.saturating_sub(start_idx).max(1);
            let rm_frac = effective_right_margin_frac(
                vis_len,
                self.engine.workspace.chart_settings.right_margin_bars,
            );
            let bar_idx = if let Some((_h_cell, rx, _ry)) = self.hover_state {
                let local = bar_index_for_x_frac(rx, vis_len, rm_frac)
                    .unwrap_or_else(|| vis_len.saturating_sub(1));
                start_idx.saturating_add(local).min(total.saturating_sub(1))
            } else {
                total.saturating_sub(1)
            };

            if let Some(b) = all_bars.get(bar_idx) {
                let delta = b.close - b.open;
                let pct = if b.open > 0.0 {
                    (delta / b.open) * 100.0
                } else {
                    0.0
                };
                let chg_col = if b.is_bullish() { pal.up } else { pal.down };
                rows.push(("Open".to_owned(), format_price(b.open), None));
                rows.push(("High".to_owned(), format_price(b.high), None));
                rows.push(("Low".to_owned(), format_price(b.low), None));
                rows.push(("Close".to_owned(), format_price(b.close), Some(chg_col)));
                rows.push((
                    "Change".to_owned(),
                    format!("{delta:+.2} ({pct:+.2}%)"),
                    Some(chg_col),
                ));
                rows.push(("Volume".to_owned(), format!("{:.2}", b.volume), None));
            }

            // Always show EMA 20, EMA 50, RSI 14 + any other attached indicator at `bar_idx`
            let mut slugs = vec!["ema-20".to_owned(), "ema-50".to_owned(), "rsi-14".to_owned()];
            if let Some(c) = cell {
                for ind in &c.indicators {
                    if !slugs.contains(ind) {
                        slugs.push(ind.clone());
                    }
                }
            }
            for slug in slugs {
                for plot in evaluate_slug(s, &slug) {
                    if let Some(Some(v)) = plot.values.get(bar_idx) {
                        let fmt = if slug == "rsi-14" {
                            format!("{v:.2}")
                        } else {
                            format_price(*v)
                        };
                        rows.push((plot.name, fmt, Some(Rgba8::from_hex(plot.color_hex))));
                    }
                }
            }
        }

        if let Some(n) = nbbo {
            rows.push((
                "NBBO Bid".to_owned(),
                format!("{} ({})", format_price(n.best_bid), n.best_bid_venue),
                Some(pal.up),
            ));
            rows.push((
                "NBBO Ask".to_owned(),
                format!("{} ({})", format_price(n.best_ask), n.best_ask_venue),
                Some(pal.down),
            ));
            rows.push((
                "NBBO Spread".to_owned(),
                format!("{:.2} bps", n.spread_bps),
                Some(pal.quant_text),
            ));
        }

        let mut body = div()
            .flex()
            .flex_col()
            .p(px(9.0))
            .gap(px(4.0))
            .font_family(crate::MONO_FONT)
            .overflow_hidden();

        for (r_idx, (k, v, col_opt)) in rows.into_iter().enumerate() {
            let hover_bg = motion::hover_tint(pal.surface_elev, pal);
            body = body.child(
                div()
                    .id(SharedString::from(format!("dw-row-{r_idx}")))
                    .flex()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .hover(move |s| s.bg(to_gpui_rgba(hover_bg)))
                    .text_size(px(10.5))
                    .child(div().text_color(to_gpui_rgba(pal.fg_muted)).child(k))
                    .child(
                        div()
                            .text_color(to_gpui_rgba(col_opt.unwrap_or(pal.fg_bright)))
                            .child(v),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .child(self.dock_panel_header("Data Window", pal, cx))
            .child(body)
    }

    /// Tables & Live Multi-Market Screener Panel with Asset-Class filters (`All`, `Crypto`, `Stocks`,
    /// `Forex`, `Indices`, `Commodities`, `Bonds`), Sort by Price / % / Volume, Live Macro Strip,
    /// and direct `Screener | News | Calendar` sub-tabs.
    fn render_tables_panel(&self, pal: ThemePalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dock_tab = self.tables_dock_tab;
        let asset_filter = self.screener_asset_filter;
        let sort_field = self.screener_sort_field;
        let sort_desc = self.screener_sort_desc;
        let now_ms = now_wall_ms();

        let header_title = match dock_tab {
            TablesDockTab::Screener => "Screener & Markets",
            TablesDockTab::News => "Live News",
            TablesDockTab::Calendar => "Economic Calendar",
        };

        let mut subtabs = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(30.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line));
        for (t_idx, tab_v) in TablesDockTab::ALL.into_iter().enumerate() {
            let active = tab_v == dock_tab;
            subtabs = subtabs.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("tbl-dock-tab-{t_idx}")))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_b_2()
                    .border_color(to_gpui_rgba(if active { pal.fg_bright } else { pal.bg }))
                    .text_size(px(10.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.tables_dock_tab = tab_v;
                            match tab_v {
                                TablesDockTab::News if this.engine.live_news().is_empty() => {
                                    this.dispatch_command("markets:news", json!({}), cx);
                                }
                                TablesDockTab::Calendar
                                    if this.engine.live_calendar().is_empty() =>
                                {
                                    this.dispatch_command("markets:calendar", json!({}), cx);
                                }
                                _ => cx.notify(),
                            }
                        }),
                    )
                    .child(tab_v.label()),
                pal.bg,
                pal,
            ));
        }

        let macro_strip = self.render_live_macro_strip("tbl", pal, cx);

        if dock_tab == TablesDockTab::News {
            return div()
                .flex()
                .flex_col()
                .h_full()
                .min_h(px(0.0))
                .child(self.dock_panel_header(header_title, pal, cx))
                .child(subtabs)
                .child(macro_strip)
                .child(self.render_live_news_feed("tbl", pal, cx));
        }
        if dock_tab == TablesDockTab::Calendar {
            return div()
                .flex()
                .flex_col()
                .h_full()
                .min_h(px(0.0))
                .child(self.dock_panel_header(header_title, pal, cx))
                .child(subtabs)
                .child(macro_strip)
                .child(self.render_live_economic_calendar("tbl", pal, cx));
        }

        // Asset-class filter pills (`All | Crypto | Stocks | Forex | Indices | Commodities | Bonds`)
        let mut class_bar = div()
            .flex()
            .flex_shrink_0()
            .flex_wrap()
            .items_center()
            .gap(px(3.0))
            .px(px(8.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint));
        for (c_idx, flt) in ScreenerAssetFilter::ALL.into_iter().enumerate() {
            let active = flt == asset_filter;
            let bg = if active {
                pal.selected_bg
            } else {
                pal.surface_elev
            };
            let bdr = if active {
                pal.accent_bright
            } else {
                pal.border_faint
            };
            class_bar = class_bar.child(motion::interactive_outlined(
                div()
                    .id(SharedString::from(format!("scr-cls-{c_idx}")))
                    .px(px(5.5))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(bg))
                    .border_1()
                    .border_color(to_gpui_rgba(bdr))
                    .text_size(px(9.0))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.screener_asset_filter = flt;
                            cx.notify();
                        }),
                    )
                    .child(flt.label()),
                bg,
                bdr,
                pal,
            ));
        }

        // Sort header bar (`Sym | Price | Chg% | Vol` + Refresh button)
        let mut sort_hdr = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .py(px(4.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.border_faint))
            .font_family(crate::MONO_FONT)
            .text_size(px(9.0));
        let mut sort_btns = div().flex().items_center().gap(px(4.0));
        for (s_idx, sf) in ScreenerSortField::ALL.into_iter().enumerate() {
            let active = sf == sort_field;
            let arrow = if active {
                if sort_desc { " ▾" } else { " ▴" }
            } else {
                ""
            };
            let bg = if active {
                pal.selected_bg
            } else {
                pal.bg
            };
            sort_btns = sort_btns.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("scr-sort-{s_idx}")))
                    .px(px(4.5))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(bg))
                    .text_color(to_gpui_rgba(if active {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.screener_sort_field == sf {
                                this.screener_sort_desc = !this.screener_sort_desc;
                            } else {
                                this.screener_sort_field = sf;
                                this.screener_sort_desc = sf != ScreenerSortField::Symbol;
                            }
                            cx.notify();
                        }),
                    )
                    .child(format!("{}{arrow}", sf.label())),
                bg,
                pal,
            ));
        }
        sort_hdr = sort_hdr
            .child(sort_btns)
            .child(motion::interactive_outlined(
                div()
                    .id("scr-refresh-btn")
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border_faint))
                    .text_size(px(8.5))
                    .text_color(to_gpui_rgba(pal.fg_soft))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dispatch_command("markets:refreshQuotes", json!({}), cx);
                        }),
                    )
                    .child("Sync"),
                pal.surface_elev,
                pal.border_faint,
                pal,
            ));

        // Assemble live Screener universe:
        // - Online (`!offline_mode`): ONLY `all_watched_symbols()` + `live_quotes` (never leaking
        //   unhydrated 2025 seed `engine.quotes` mocks!), deduplicated by canonical `(ticker, asset_class)`
        //   (preferring live quote, `BINANCE` venue for crypto, and freshest timestamp).
        // - Offline (`offline_mode`): falls back cleanly to `engine.quotes`.
        struct ScreenerRow {
            id: InstrumentId,
            ticker: String,
            asset_class: &'static str,
            price: f64,
            change_pct: f64,
            volume: f64,
            volume_display: f64,
            has_quote: bool,
            session: Option<MarketSession>,
            tick_dir: i8,
            updated_at_ms: i64,
            rsi_opt: Option<f64>,
        }

        let mut universe_map: BTreeMap<String, InstrumentId> = BTreeMap::new();
        for inst in self.engine.all_watched_symbols() {
            universe_map.insert(inst.as_str().to_owned(), inst);
        }
        for sym_k in self.engine.live_quotes.keys() {
            if !universe_map.contains_key(sym_k)
                && let Ok(inst) = InstrumentId::new(sym_k.as_str())
            {
                universe_map.insert(sym_k.clone(), inst);
            }
        }
        if self.offline_mode {
            for q in self.engine.quotes.values() {
                universe_map
                    .entry(q.id.as_str().to_owned())
                    .or_insert_with(|| q.id.clone());
            }
        }

        // Deduplicate multi-venue aliases (e.g. BINANCE:BTCUSDT vs BYBIT:BTCUSDT vs OKX:BTCUSDT)
        let mut deduped: BTreeMap<(String, &'static str), ScreenerRow> = BTreeMap::new();
        for inst in universe_map.into_values() {
            let asset_class = classify_instrument_asset_class(&inst);
            if !asset_filter.matches_asset_class(asset_class) {
                continue;
            }
            let sym_k = inst.as_str();
            let lq = self.engine.live_quote(sym_k);
            let offline_q = if self.offline_mode {
                self.engine.quotes.get(sym_k)
            } else {
                None
            };
            let has_quote = lq.is_some() || offline_q.is_some();
            let price = lq
                .map(|v| v.price)
                .or_else(|| offline_q.map(|v| v.last))
                .unwrap_or(0.0);
            let change_pct = lq
                .map(|v| v.change_pct)
                .or_else(|| offline_q.map(|v| v.change_pct))
                .unwrap_or(0.0);
            let volume = lq
                .map(|v| v.volume_24h)
                .or_else(|| offline_q.map(|v| v.volume_24h))
                .unwrap_or(0.0);
            // `LiveQuoteState.volume_24h` for Crypto is already USD/USDT quote volume (never multiply by price again!)
            let volume_display = if lq.is_some() {
                volume
            } else if asset_class == "Crypto" && price > 0.0 {
                volume * price
            } else {
                volume
            };
            let session = lq.map(|v| v.session).or_else(|| {
                if is_crypto_instrument(&inst) {
                    Some(MarketSession::Crypto24x7)
                } else if self.offline_mode {
                    Some(MarketSession::Regular)
                } else {
                    None
                }
            });
            let tick_dir = lq.map_or(0, |v| v.last_tick_dir);
            let updated_at_ms = lq.map_or(0, |v| v.updated_at_ms);
            let rsi_opt = self
                .engine
                .series_cache
                .values()
                .find(|s| s.instrument == inst)
                .and_then(|s| {
                    let b: Vec<Bar> = s.iter().collect();
                    rsi(&b, 14).last().copied().flatten()
                });
            let ticker = inst.symbol_part().to_owned();
            let dedup_key = (ticker.to_ascii_uppercase(), asset_class);
            let candidate = ScreenerRow {
                ticker,
                id: inst,
                asset_class,
                price,
                change_pct,
                volume,
                volume_display,
                has_quote,
                session,
                tick_dir,
                updated_at_ms,
                rsi_opt,
            };
            let should_replace = match deduped.get(&dedup_key) {
                None => true,
                Some(existing) => {
                    let cand_rank = screener_venue_priority(
                        &candidate.id,
                        candidate.has_quote,
                        candidate.updated_at_ms,
                    );
                    let cur_rank = screener_venue_priority(
                        &existing.id,
                        existing.has_quote,
                        existing.updated_at_ms,
                    );
                    cand_rank > cur_rank
                }
            };
            if should_replace {
                deduped.insert(dedup_key, candidate);
            }
        }
        let mut rows: Vec<ScreenerRow> = deduped.into_values().collect();

        rows.sort_by(|a, b| {
            let ord = match sort_field {
                ScreenerSortField::Symbol => a.ticker.cmp(&b.ticker),
                ScreenerSortField::Price => a.price.total_cmp(&b.price),
                ScreenerSortField::ChangePct => a.change_pct.total_cmp(&b.change_pct),
                ScreenerSortField::Volume => a.volume_display.total_cmp(&b.volume_display),
            };
            if sort_desc { ord.reverse() } else { ord }
        });

        let mut body = div()
            .id("tbl-screener-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .p(px(7.0))
            .gap(px(4.0))
            .overflow_y_scroll();

        // Compact Strategy KPI card when a backtest has been run
        if let Some(bt) = &self.engine.last_backtest {
            let win_rate = if bt.summary.total_trades > 0 {
                (f64::from(bt.summary.wins) / f64::from(bt.summary.total_trades)) * 100.0
            } else {
                0.0
            };
            body = body.child(
                div()
                    .p(px(7.0))
                    .rounded(px(6.0))
                    .bg(to_gpui_rgba(pal.surface_elev))
                    .border_1()
                    .border_color(to_gpui_rgba(pal.border))
                    .font_family(crate::MONO_FONT)
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(9.5))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgba(pal.quant_text))
                                    .child(format!("Strategy · {}", bt.run_token)),
                            )
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(if bt.summary.net_profit >= 0.0 {
                                        pal.up_text
                                    } else {
                                        pal.down
                                    }))
                                    .child(format!("${:+.2}", bt.summary.net_profit)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(format!(
                                "WR {win_rate:.1}% · PF {:.2}",
                                bt.summary.profit_factor.unwrap_or(0.0)
                            ))
                            .child(format!(
                                "DD {:.1}% · {}T",
                                bt.summary.max_drawdown * 100.0,
                                bt.summary.total_trades
                            )),
                    ),
            );
        }

        for (idx, row) in rows.into_iter().enumerate() {
            let sid = row.id.as_str().to_owned();
            let row_bg = tick_flash_bg(
                pal.surface_elev,
                row.tick_dir,
                row.updated_at_ms,
                now_ms,
                pal,
            );
            let recent_tick =
                row.updated_at_ms > 0 && now_ms.saturating_sub(row.updated_at_ms) <= 1_500;
            let px_col = if recent_tick && row.tick_dir > 0 {
                pal.up_text
            } else if recent_tick && row.tick_dir < 0 {
                pal.down_text
            } else {
                pal.fg
            };
            let px_txt = if row.has_quote && row.price > 0.0 && row.price.is_finite() {
                format_price(row.price)
            } else {
                "—".to_owned()
            };
            let (chg_txt, chg_col) = if row.has_quote {
                (
                    format!("{:+.1}%", row.change_pct),
                    if row.change_pct >= 0.0 {
                        pal.up
                    } else {
                        pal.down
                    },
                )
            } else {
                ("—".to_owned(), pal.fg_muted)
            };
            let vol_txt = if !row.has_quote {
                "—".to_owned()
            } else if row.asset_class == "Crypto" {
                format_compact_usd(row.volume_display)
            } else {
                format_compact_num(row.volume)
            };
            let (rsi_txt, rsi_col) = match row.rsi_opt {
                Some(r) => {
                    let c = if r >= 58.0 {
                        pal.up_text
                    } else if r <= 42.0 {
                        pal.down
                    } else {
                        pal.fg_muted
                    };
                    (format!("{r:.0}"), c)
                }
                None => ("—".to_owned(), pal.fg_muted),
            };
            let sess_pill = row
                .session
                .map(|s| (session_badge_colors(s, pal), s.badge_label()));

            body = body.child(motion::interactive_row(
                div()
                    .id(SharedString::from(format!("tbl-row-{idx}")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(6.0))
                    .py(px(4.5))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(row_bg))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(9.5))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command("chart:setSymbol", json!({ "symbol": sid }), cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px(72.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(truncate_chars(&row.ticker, 9)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .when_some(sess_pill, |el, ((s_bg, s_fg), lbl)| {
                                        el.child(
                                            div()
                                                .px(px(3.0))
                                                .rounded(px(2.5))
                                                .bg(to_gpui_rgba(s_bg))
                                                .text_size(px(7.5))
                                                .text_color(to_gpui_rgba(s_fg))
                                                .child(lbl),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(7.5))
                                            .text_color(to_gpui_rgba(pal.fg_muted))
                                            .child(truncate_chars(row.asset_class, 5)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(58.0))
                            .flex()
                            .justify_end()
                            .text_color(to_gpui_rgba(px_col))
                            .child(px_txt),
                    )
                    .child(
                        div()
                            .w(px(46.0))
                            .flex()
                            .justify_end()
                            .text_color(to_gpui_rgba(chg_col))
                            .child(chg_txt),
                    )
                    .child(
                        div()
                            .w(px(44.0))
                            .flex()
                            .justify_end()
                            .text_size(px(8.5))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(vol_txt),
                    )
                    .child(
                        div()
                            .w(px(22.0))
                            .flex()
                            .justify_end()
                            .text_color(to_gpui_rgba(rsi_col))
                            .child(rsi_txt),
                    ),
                row_bg,
                pal,
            ));
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .min_h(px(0.0))
            .child(self.dock_panel_header(header_title, pal, cx))
            .child(subtabs)
            .child(macro_strip)
            .child(class_bar)
            .child(sort_hdr)
            .child(body)
    }

    fn dock_panel_header(
        &self,
        title: &'static str,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .h(px(39.0))
            .px(px(10.0))
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .child(title),
            )
            .child(motion::interactive_icon_btn(
                div()
                    .id("dock-close")
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dispatch_command("inspector:set", json!({ "open": false }), cx);
                        }),
                    )
                    .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                false,
                pal,
            ))
    }

    /// Bottom Range & UTC Clock Bar (`36px` tall).
    pub(crate) fn render_bottom_range_bar(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_range = self.engine.workspace.active_range.as_str();
        let quant_open = self.engine.workspace.quant_chat_open;
        let tz_offset_mins = self
            .engine
            .workspace
            .chart_settings
            .appearance
            .timezone_offset_mins;
        let tz_label = crate::state::TIMEZONE_PRESETS
            .iter()
            .find(|(_, _, _, off)| *off == tz_offset_mins)
            .map_or_else(
                || self.engine.workspace.chart_settings.appearance.timezone_label(),
                |(_, short, _, _)| (*short).to_owned(),
            );
        let utc_secs = (self
            .engine
            .quotes
            .values()
            .next()
            .map_or(34_484, |q| q.timestamp_ms / 1_000))
        .saturating_add(i64::from(tz_offset_mins).saturating_mul(60))
        .rem_euclid(86_400);
        let clock = format!(
            "{:02}:{:02}:{:02} {}",
            utc_secs / 3_600,
            (utc_secs % 3_600) / 60,
            utc_secs % 60,
            tz_label
        );

        let agents_bg = if quant_open { pal.selected_bg } else { pal.bg };
        let mut bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .w_full()
            .h(px(36.0))
            .px(px(10.0))
            .gap(px(10.0))
            .overflow_hidden()
            .bg(to_gpui_rgba(pal.bg))
            .border_t_1()
            .border_color(to_gpui_rgba(pal.chrome_line))
            .child(motion::interactive_pill(
                div()
                    .id("bot-agents-btn")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(agents_bg))
                    .text_size(px(11.5))
                    .text_color(to_gpui_rgba(if quant_open {
                        pal.quant_text
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            toggle_popover(this, PopoverKind::ConnectAgentModal, cx);
                        }),
                    )
                    .child(icon(
                        IconKind::Agents,
                        13.0,
                        to_gpui_rgba(if quant_open {
                            pal.quant_text
                        } else {
                            pal.fg_muted
                        }),
                    ))
                    .child("Agents"),
                agents_bg,
                pal,
            ));

        for preset in ["1D", "7D", "1M", "3M", "6M", "YTD", "1Y", "5Y", "ALL"] {
            let selected = active_range == preset;
            let rng_bg = if selected { pal.selected_bg } else { pal.bg };
            bar = bar.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("rng-{preset}")))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(rng_bg))
                    .text_size(px(11.5))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if selected {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command("chart:setRange", json!({ "range": preset }), cx);
                        }),
                    )
                    .child(preset),
                rng_bg,
                pal,
            ));
        }

        let goto_bg = if self.active_popover == Some(PopoverKind::GoToDateModal) {
            pal.selected_bg
        } else {
            pal.bg
        };
        let goto_hover_bg = motion::hover_tint(goto_bg, pal);
        bar = bar.child(motion::tactile_active(
            div()
                .id("bot-goto-date-btn")
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .bg(to_gpui_rgba(goto_bg))
                .border_1()
                .border_color(to_gpui_rgba(pal.border_faint))
                .text_size(px(11.0))
                .text_color(to_gpui_rgba(pal.fg_soft))
                .hover(move |s| {
                    s.bg(to_gpui_rgba(goto_hover_bg))
                        .border_color(to_gpui_rgba(pal.border_strong))
                        .text_color(to_gpui_rgba(pal.fg_bright))
                })
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_popover(
                            PopoverKind::GoToDateModal,
                            Some(InputTarget::GoToDate),
                            cx,
                        );
                    }),
                )
                .child("Go to…"),
            motion::active_tint(goto_bg, pal),
        ));

        let active_scale_mode = self.active_cell_scale_mode();
        let mut scale_strip = div().flex().items_center().gap(px(3.0));
        for (s_idx, mode) in PriceScaleMode::ALL.into_iter().enumerate() {
            let sel = mode == active_scale_mode;
            let scale_bg = if sel { pal.selected_bg } else { pal.bg };
            scale_strip = scale_strip.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("scale-mode-{s_idx}")))
                    .px(px(5.5))
                    .py(px(2.5))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(scale_bg))
                    .border_1()
                    .border_color(to_gpui_rgba(if sel {
                        pal.border_strong
                    } else {
                        pal.bg
                    }))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.0))
                    .font_weight(if sel {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if sel {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if mode == PriceScaleMode::Linear {
                                let cell_idx = this
                                    .engine
                                    .workspace
                                    .active_tab()
                                    .map_or(0, |t| t.active_cell);
                                this.auto_scale_by_cell.insert(cell_idx, true);
                                this.manual_y_range_by_cell.remove(&cell_idx);
                                this.dispatch_command(
                                    "chart:updateSettings",
                                    json!({ "key": "autoScale", "value": true }),
                                    cx,
                                );
                                this.dispatch_command("chart:setYZoom", json!({ "zoom": 1.0 }), cx);
                            }
                            this.set_active_cell_scale_mode(mode, cx);
                        }),
                    )
                    .child(mode.short_label()),
                scale_bg,
                pal,
            ));
        }

        let tz_bg = if self.active_popover == Some(PopoverKind::TimezoneMenu) {
            pal.selected_bg
        } else {
            pal.bg
        };
        bar.child(div().flex_1())
            .child(scale_strip)
            .child(div().w(px(1.0)).h(px(14.0)).bg(to_gpui_rgba(pal.chrome_line)))
            .child(motion::interactive_pill(
                div()
                    .id("bot-tz-btn")
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(to_gpui_rgba(tz_bg))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgba(pal.fg_bright))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            toggle_popover(this, PopoverKind::TimezoneMenu, cx);
                        }),
                    )
                    .child(clock),
                tz_bg,
                pal,
            ))
    }

    /// Collapsible Bottom Trading & Strategy Backtester Drawer with `$100k` Paper Account Summary.
    pub(crate) fn render_bottom_drawer(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_tab = self.engine.workspace.bottom_tab;
        let acct = compute_paper_account(self);

        let mut header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(32.0))
            .px(px(10.0))
            .gap(px(8.0))
            .bg(to_gpui_rgba(pal.bg))
            .border_t_1()
            .border_b_1()
            .border_color(to_gpui_rgba(pal.chrome_line));

        for (key, label, tab_enum) in [
            ("orders", "Positions & Orders", BottomTab::Orders),
            ("backtest", "Strategy Backtester", BottomTab::Backtest),
            ("console", "Account Summary & Ledger", BottomTab::Console),
        ] {
            let selected = active_tab == tab_enum;
            let tab_bg = if selected { pal.selected_bg } else { pal.bg };
            header = header.child(motion::interactive_pill(
                div()
                    .id(SharedString::from(format!("bot-{key}")))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .bg(to_gpui_rgba(tab_bg))
                    .text_size(px(11.0))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(to_gpui_rgba(if selected {
                        pal.fg_bright
                    } else {
                        pal.fg_muted
                    }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_command(
                                "bottom:set",
                                json!({ "tab": key, "open": true }),
                                cx,
                            );
                        }),
                    )
                    .child(label),
                tab_bg,
                pal,
            ));
        }

        header = header
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(10.5))
                    .child(
                        div()
                            .text_color(to_gpui_rgba(pal.fg_bright))
                            .child(format!("Paper Equity ${:.2}", acct.equity)),
                    )
                    .child(
                        div()
                            .text_color(to_gpui_rgba(if acct.unrealized_pnl >= 0.0 {
                                pal.up_text
                            } else {
                                pal.down
                            }))
                            .child(format!("uPnL {:+.2}", acct.unrealized_pnl)),
                    ),
            )
            .child(motion::interactive_icon_btn(
                div()
                    .id("bot-close")
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dispatch_command("bottom:set", json!({ "open": false }), cx);
                        }),
                    )
                    .child(icon(IconKind::Close, 12.0, to_gpui_rgba(pal.fg_muted))),
                false,
                pal,
            ));

        let content = match active_tab {
            BottomTab::Backtest => {
                let active_bt_tab = self.strategy_tester_tab;
                let bt_sub_key: u64 = match active_bt_tab {
                    StrategyTesterTab::Overview => 1,
                    StrategyTesterTab::Performance => 2,
                    StrategyTesterTab::Trades => 3,
                    StrategyTesterTab::LiveScorecard => 4,
                };
                let mut box_el = div().flex().flex_col().gap(px(5.0)).h_full().overflow_hidden();

                let mut sub_tabs = div().flex().items_center().gap(px(4.0)).flex_shrink_0();
                for (t_idx, st) in StrategyTesterTab::ALL.into_iter().enumerate() {
                    let sel = st == active_bt_tab;
                    let st_bg = if sel { pal.selected_bg } else { pal.bg };
                    sub_tabs = sub_tabs.child(motion::interactive_pill(
                        div()
                            .id(SharedString::from(format!("bt-subtab-{t_idx}")))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(st_bg))
                            .text_size(px(10.0))
                            .font_weight(if sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(to_gpui_rgba(if sel {
                                pal.fg_bright
                            } else {
                                pal.fg_muted
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.strategy_tester_tab = st;
                                    cx.notify();
                                }),
                            )
                            .child(st.label()),
                        st_bg,
                        pal,
                    ));
                }

                let scorecard = if active_bt_tab == StrategyTesterTab::LiveScorecard {
                    Some(self.engine.shadow_scorecard())
                } else {
                    None
                };
                let cal_summary = if active_bt_tab == StrategyTesterTab::LiveScorecard {
                    Some(self.orchestrator.calibration_summary())
                } else {
                    None
                };

                let summary = if let Some(ref sc) = scorecard {
                    let bss_txt = cal_summary
                        .as_ref()
                        .and_then(|c| c.brier_skill_score)
                        .map_or_else(|| "—".to_owned(), |v| format!("{v:+.3}"));
                    format!(
                        "Shadow A/B ({} records) · ΔEV {:+.2}R · Friction Saved {:+.2}R · Settled {} · BSS {bss_txt}",
                        sc.total_records,
                        sc.ev_delta_r,
                        sc.friction_saved_r,
                        cal_summary.as_ref().map_or(0, |c| c.settled_count),
                    )
                } else if let Some(bt) = &self.engine.last_backtest {
                    let title_lbl = if bt.script_title.is_empty() {
                        bt.run_token.as_str()
                    } else {
                        bt.script_title.as_str()
                    };
                    format!(
                        "{title_lbl} ({} bars) · PnL ${:+.2} ({:+.2}%) · B&H {:+.1}% · Win {:.1}% ({}W/{}L) · Sharpe {:.2}",
                        bt.bars,
                        bt.summary.net_profit,
                        bt.metrics.net_profit_pct,
                        bt.metrics.buy_and_hold_pct,
                        bt.metrics.win_rate_pct,
                        bt.summary.wins,
                        bt.summary.losses,
                        bt.metrics.sharpe_ratio,
                    )
                } else {
                    "No backtest run yet — click Re-run or inspect Live Scorecard".to_owned()
                };

                let right_cta: AnyElement = if active_bt_tab == StrategyTesterTab::LiveScorecard {
                    motion::interactive_outlined(
                        div()
                            .id("bt-shadow-reset")
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_gpui_rgba(t3_soft_rose(pal)))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command("shadow:reset", json!({}), cx);
                                }),
                            )
                            .child("Reset Shadow"),
                        pal.bg,
                        pal.border,
                        pal,
                    )
                    .into_any_element()
                } else {
                    motion::interactive_primary_btn(
                        div()
                            .id("bt-rerun")
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(pal.fg_bright))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgba(pal.bg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_command(
                                        "quant:backtest",
                                        json!({ "usePine": true }),
                                        cx,
                                    );
                                }),
                            )
                            .child("Re-run"),
                        pal.fg_bright,
                    )
                    .into_any_element()
                };

                box_el = box_el.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .child(sub_tabs)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_size(px(10.5))
                                        .text_color(to_gpui_rgba(pal.fg_soft))
                                        .child(summary),
                                ),
                        )
                        .child(right_cta),
                );

                let sub_body: AnyElement = match active_bt_tab {
                    StrategyTesterTab::LiveScorecard => {
                        let sc = scorecard.unwrap_or_else(|| self.engine.shadow_scorecard());
                        let cal = cal_summary.unwrap_or_else(|| self.orchestrator.calibration_summary());
                        render_live_scorecard_panel(&sc, &cal, pal)
                    }
                    other_tab => {
                        if let Some(bt) = &self.engine.last_backtest {
                            match other_tab {
                                StrategyTesterTab::Overview => {
                                    let eq_data = EquityPaintData {
                                        equity: bt.equity.clone(),
                                        initial_capital: bt.summary.initial_capital,
                                        palette: pal,
                                    };
                                    let bh_curve = bt.buy_and_hold_equity.clone();
                                    let eq_canvas = canvas(
                                        move |bounds, _window, _cx| bounds,
                                        move |bounds: Bounds<Pixels>, _prepaint, window: &mut Window, _cx| {
                                            let bh_opt = (!bh_curve.is_empty()).then_some(bh_curve.as_slice());
                                            paint_equity_curve_with_benchmark(bounds, &eq_data, bh_opt, window);
                                        },
                                    )
                                    .size_full();
                                    let mut trades_col = div()
                                        .id("bt-overview-trades")
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .h_full()
                                        .overflow_y_scroll()
                                        .gap(px(2.0));
                                    for t in bt.trades.iter().rev().take(12) {
                                        trades_col = trades_col.child(
                                            div()
                                                .flex()
                                                .justify_between()
                                                .px(px(6.0))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(to_gpui_rgba(pal.surface_elev))
                                                .font_family(crate::MONO_FONT)
                                                .text_size(px(10.0))
                                                .text_color(to_gpui_rgba(if t.delta >= 0.0 {
                                                    pal.up
                                                } else {
                                                    pal.down
                                                }))
                                                .child(format!(
                                                    "{:?} · {:.2} -> {:.2} ({} bars)",
                                                    t.direction,
                                                    t.entry_price,
                                                    t.exit_price.unwrap_or(t.entry_price),
                                                    t.duration_bars
                                                ))
                                                .child(format!("{:+.2}", t.delta)),
                                        );
                                    }
                                    div()
                                        .flex()
                                        .gap(px(8.0))
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .child(
                                            div()
                                                .w(px(340.0))
                                                .h_full()
                                                .rounded(px(6.0))
                                                .border_1()
                                                .border_color(to_gpui_rgba(pal.border_faint))
                                                .child(eq_canvas),
                                        )
                                        .child(trades_col)
                                        .into_any_element()
                                }
                                StrategyTesterTab::Performance => {
                                    let pf_val = bt
                                        .metrics
                                        .profit_factor
                                        .or(bt.summary.profit_factor)
                                        .unwrap_or(0.0);
                                    let total_tr = if bt.metrics.total_trades > 0 {
                                        bt.metrics.total_trades as usize
                                    } else {
                                        bt.trade_records.len().max(bt.trades.len())
                                    };
                                    let kpis: [(&str, String, Option<Rgba8>); 12] = [
                                        (
                                            "Net Profit",
                                            format!(
                                                "${:+.2} ({:+.2}%)",
                                                bt.summary.net_profit, bt.metrics.net_profit_pct
                                            ),
                                            Some(if bt.summary.net_profit >= 0.0 {
                                                pal.up
                                            } else {
                                                pal.down
                                            }),
                                        ),
                                        (
                                            "Buy & Hold",
                                            format!("{:+.2}%", bt.metrics.buy_and_hold_pct),
                                            Some(pal.quant_text),
                                        ),
                                        (
                                            "Gross Profit / Loss",
                                            format!(
                                                "+${:.0} / -${:.0}",
                                                bt.metrics.gross_profit,
                                                bt.metrics.gross_loss.abs()
                                            ),
                                            None,
                                        ),
                                        (
                                            "Win Rate",
                                            format!(
                                                "{:.1}% ({}W / {}L)",
                                                bt.metrics.win_rate_pct, bt.summary.wins, bt.summary.losses
                                            ),
                                            None,
                                        ),
                                        ("Profit Factor", format!("{pf_val:.2}"), None),
                                        ("Sharpe Ratio", format!("{:.2}", bt.metrics.sharpe_ratio), None),
                                        ("Sortino Ratio", format!("{:.2}", bt.metrics.sortino_ratio), None),
                                        (
                                            "Max Drawdown",
                                            format!("{:.2}%", bt.summary.max_drawdown * 100.0),
                                            Some(pal.down),
                                        ),
                                        (
                                            "Avg Win / Avg Loss",
                                            format!(
                                                "${:+.2} / ${:+.2}",
                                                bt.metrics.avg_win, bt.metrics.avg_loss
                                            ),
                                            None,
                                        ),
                                        (
                                            "Largest Win",
                                            format!("${:+.2}", bt.metrics.largest_win),
                                            Some(pal.up),
                                        ),
                                        (
                                            "Largest Loss",
                                            format!("${:+.2}", bt.metrics.largest_loss),
                                            Some(pal.down),
                                        ),
                                        ("Total Trades", format!("{total_tr}"), None),
                                    ];
                                    let mut grid = div()
                                        .id("bt-perf-scroll")
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .flex_1()
                                        .overflow_y_scroll();
                                    for (k, v, col_opt) in kpis {
                                        grid = grid.child(
                                            div()
                                                .w(px(164.0))
                                                .px(px(8.0))
                                                .py(px(5.0))
                                                .rounded(px(6.0))
                                                .bg(to_gpui_rgba(pal.surface_elev))
                                                .border_1()
                                                .border_color(to_gpui_rgba(pal.border_faint))
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .text_color(to_gpui_rgba(pal.fg_muted))
                                                        .child(k),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(crate::MONO_FONT)
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(to_gpui_rgba(
                                                            col_opt.unwrap_or(pal.fg_bright),
                                                        ))
                                                        .child(v),
                                                ),
                                        );
                                    }
                                    grid.into_any_element()
                                }
                                StrategyTesterTab::Trades | StrategyTesterTab::LiveScorecard => {
                                    let mut all_trades = div()
                                        .id("bt-all-trades-scroll")
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .overflow_y_scroll()
                                        .gap(px(2.5))
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(10.0));
                                    if !bt.trade_records.is_empty() {
                                        for rec in bt.trade_records.iter().rev() {
                                            all_trades = all_trades.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(4.0))
                                                    .bg(to_gpui_rgba(pal.surface_elev))
                                                    .text_color(to_gpui_rgba(if rec.pnl >= 0.0 {
                                                        pal.up
                                                    } else {
                                                        pal.down
                                                    }))
                                                    .child(format!(
                                                        "#{} {:?} · {:.2} -> {:.2} ({} bars · MAE {:.1} / MFE {:.1})",
                                                        rec.trade_no,
                                                        rec.direction,
                                                        rec.entry_price,
                                                        rec.exit_price.unwrap_or(rec.entry_price),
                                                        rec.duration_bars,
                                                        rec.mae.unwrap_or(0.0),
                                                        rec.mfe.unwrap_or(0.0)
                                                    ))
                                                    .child(format!(
                                                        "${:+.2} ({:+.2}%)",
                                                        rec.pnl, rec.pnl_pct
                                                    )),
                                            );
                                        }
                                    } else {
                                        for (t_idx, t) in bt.trades.iter().enumerate().rev() {
                                            all_trades = all_trades.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(4.0))
                                                    .bg(to_gpui_rgba(pal.surface_elev))
                                                    .text_color(to_gpui_rgba(if t.delta >= 0.0 {
                                                        pal.up
                                                    } else {
                                                        pal.down
                                                    }))
                                                    .child(format!(
                                                        "#{} {:?} · Entry {:.2} -> Exit {:.2} ({} bars)",
                                                        t_idx.saturating_add(1),
                                                        t.direction,
                                                        t.entry_price,
                                                        t.exit_price.unwrap_or(t.entry_price),
                                                        t.duration_bars
                                                    ))
                                                    .child(format!("${:+.2}", t.delta)),
                                            );
                                        }
                                    }
                                    all_trades.into_any_element()
                                }
                            }
                        } else {
                            div()
                                .flex_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(to_gpui_rgba(pal.fg_muted))
                                .child("Click Re-run to execute Pine/Strategy backtest, or switch to Live Scorecard.")
                                .into_any_element()
                        }
                    }
                };
                box_el = box_el.child(motion::animate_fade(
                    ("bt-subtab-fade", bt_sub_key),
                    motion::DUR_FAST,
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_hidden()
                        .child(sub_body),
                ));
                box_el.into_any_element()
            }
            BottomTab::Orders => {
                let mut el = div()
                    .id("bot-orders-scroll")
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .h_full()
                    .overflow_y_scroll()
                    .font_family(crate::MONO_FONT);
                let open_pos: Vec<_> = self
                    .engine
                    .router
                    .positions
                    .values()
                    .filter(|p| p.net_qty.abs() > 1e-12)
                    .collect();
                if open_pos.is_empty()
                    && self.engine.router.pending_orders.is_empty()
                    && self.engine.router.receipts.is_empty()
                {
                    el = el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child("No open paper positions or working orders yet. Open Order Panel or click '+ Trade' to place Market/Limit/Stop orders."),
                    );
                }
                for (p_idx, pos) in open_pos.into_iter().enumerate() {
                    let sym_close = pos.instrument.as_str().to_owned();
                    let sym_half = sym_close.clone();
                    let sym_rev = sym_close.clone();
                    let mark = self
                        .engine
                        .quotes
                        .get(pos.instrument.as_str())
                        .map_or(pos.avg_entry_price, |q| q.last);
                    let u_pnl = (mark - pos.avg_entry_price) * pos.net_qty;
                    let bracket_str = match (pos.stop_loss, pos.take_profit) {
                        (Some(sl), Some(tp)) => format!(" · SL {} / TP {}", format_price(sl), format_price(tp)),
                        (Some(sl), None) => format!(" · SL {}", format_price(sl)),
                        (None, Some(tp)) => format!(" · TP {}", format_price(tp)),
                        (None, None) => String::new(),
                    };
                    el = el.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .text_size(px(10.5))
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(format!(
                                        "POS {} · Qty {:.4} @ {} (Mark {}){bracket_str}",
                                        pos.instrument.symbol_part(),
                                        pos.net_qty,
                                        format_price(pos.avg_entry_price),
                                        format_price(mark)
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_color(to_gpui_rgba(if u_pnl >= 0.0 {
                                                pal.up_text
                                            } else {
                                                pal.down
                                            }))
                                            .child(format!(
                                                "uPnL {:+.2} · rPnL {:+.2}",
                                                u_pnl, pos.realized_pnl
                                            )),
                                    )
                                    .child(motion::interactive_outlined(
                                        div()
                                            .id(SharedString::from(format!("pos-half-{p_idx}")))
                                            .px(px(5.5))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(to_gpui_rgba(pal.bg))
                                            .border_1()
                                            .border_color(to_gpui_rgba(pal.border))
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(pal.fg_soft))
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.dispatch_command(
                                                        "router:partialClose",
                                                        json!({ "symbol": sym_half, "percent": 50 }),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("50%"),
                                        pal.bg,
                                        pal.border,
                                        pal,
                                    ))
                                    .child(motion::interactive_outlined(
                                        div()
                                            .id(SharedString::from(format!("pos-rev-{p_idx}")))
                                            .px(px(5.5))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(to_gpui_rgba(pal.bg))
                                            .border_1()
                                            .border_color(to_gpui_rgba(pal.border))
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(pal.quant_text))
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.dispatch_command(
                                                        "router:reversePosition",
                                                        json!({ "symbol": sym_rev }),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("Reverse"),
                                        pal.bg,
                                        pal.border,
                                        pal,
                                    ))
                                    .child(motion::interactive_primary_btn(
                                        div()
                                            .id(SharedString::from(format!("pos-close-{p_idx}")))
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(to_gpui_rgba(pal.down))
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgba(Rgba8::rgb(255, 255, 255)))
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.dispatch_command(
                                                        "router:closePosition",
                                                        json!({ "symbol": sym_close }),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("Close"),
                                        pal.down,
                                    )),
                            ),
                    );
                }
                for (o_idx, ord) in self.engine.router.pending_orders.iter().enumerate() {
                    let cancel_id = ord.order_id.clone();
                    el = el.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(pal.surface_elev))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border))
                            .text_size(px(10.0))
                            .child(
                                div()
                                    .text_color(to_gpui_rgba(pal.quant_text))
                                    .child(format!(
                                        "WORKING {} · {:?} {:?} {:.4} {} @ {}",
                                        ord.order_id,
                                        ord.kind,
                                        ord.side,
                                        ord.quantity,
                                        ord.instrument.symbol_part(),
                                        format_price(ord.trigger_price)
                                    )),
                            )
                            .child(motion::interactive_outlined(
                                div()
                                    .id(SharedString::from(format!("ord-cancel-{o_idx}")))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(to_gpui_rgba(pal.bg))
                                    .border_1()
                                    .border_color(to_gpui_rgba(pal.border_strong))
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.dispatch_command(
                                                "router:cancelOrder",
                                                json!({ "orderId": cancel_id }),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child("Cancel"),
                                pal.bg,
                                pal.border_strong,
                                pal,
                            )),
                    );
                }
                for r in self.engine.router.receipts.iter().rev().take(40) {
                    el = el.child(
                        div()
                            .flex()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(to_gpui_rgba(pal.bg))
                            .border_1()
                            .border_color(to_gpui_rgba(pal.border_faint))
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_soft))
                            .child(format!(
                                "FILL {} · {:?} {:.4} {} @ {}",
                                r.receipt_id,
                                r.side,
                                r.filled_qty,
                                r.instrument.symbol_part(),
                                format_price(r.avg_price)
                            ))
                            .child(format!("{} venues · Fee ${:.2}", r.legs.len(), r.total_fees)),
                    );
                }
                el.into_any_element()
            }
            BottomTab::Console => {
                let recent: Vec<String> = self
                    .engine
                    .command_log
                    .iter()
                    .rev()
                    .take(10)
                    .cloned()
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .font_family(crate::MONO_FONT)
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .p(px(7.0))
                                    .rounded(px(6.0))
                                    .bg(to_gpui_rgba(pal.surface_elev))
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_bright))
                                    .child(format!(
                                        "Starting: ${:.2} · Equity: ${:.2}",
                                        PAPER_STARTING_EQUITY, acct.equity
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .p(px(7.0))
                                    .rounded(px(6.0))
                                    .bg(to_gpui_rgba(pal.surface_elev))
                                    .text_size(px(10.5))
                                    .text_color(to_gpui_rgba(pal.fg_soft))
                                    .child(format!(
                                        "Realized: {:+.2} · Unrealized: {:+.2} · Fees: ${:.2} · Open: {}",
                                        acct.realized_pnl,
                                        acct.unrealized_pnl,
                                        acct.total_fees,
                                        acct.open_positions
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(to_gpui_rgba(pal.quant_text))
                            .child(format!("Status: {}", self.status_banner)),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgba(pal.fg_muted))
                            .child(format!("Command Ledger: {}", recent.join(" -> "))),
                    )
                    .into_any_element()
            }
        };

        let bottom_tab_key: u64 = match active_tab {
            BottomTab::Orders => 1,
            BottomTab::Backtest => 2,
            BottomTab::Console => 3,
        };
        let drawer_h = 186.0_f32;
        motion::spring_height_container(
            "bottom-drawer-spring",
            0.0,
            drawer_h,
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .w_full()
                .overflow_hidden()
                .bg(to_gpui_rgba(pal.bg))
                .child(header)
                .child(motion::animate_fade(
                    ("bot-drawer-tab", bottom_tab_key),
                    motion::DUR_FAST,
                    div()
                        .h(px(154.0))
                        .flex_shrink_0()
                        .p(px(8.0))
                        .overflow_hidden()
                        .child(content),
                )),
        )
    }

    /// Delegates active popovers & legacy modal flags to `popovers.rs`.
    pub(crate) fn render_overlays(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(el) = self.render_active_popover(pal, cx) {
            out.push(el);
            return out;
        }
        // Fallback compatibility for legacy `show_*` flags in `lib.rs` until Coordinator migrates all triggers
        if self.show_symbol_modal {
            out.push(self.render_popover_kind(&PopoverKind::SymbolSearch, pal, cx));
        } else if self.show_indicators_modal {
            out.push(self.render_popover_kind(&PopoverKind::IndicatorsModal, pal, cx));
        } else if self.show_settings_modal {
            out.push(self.render_popover_kind(&PopoverKind::ChartSettingsModal, pal, cx));
        } else if self.show_tray_popover {
            out.push(self.render_popover_kind(&PopoverKind::TrayPopover, pal, cx));
        } else if self.show_palette_modal {
            out.push(self.render_popover_kind(&PopoverKind::CommandPalette, pal, cx));
        }
        out
    }

    /// Public alias delegating to [`Self::render_overlays`].
    pub fn render_modal_overlays(
        &self,
        pal: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.render_overlays(pal, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InlineSpan, MarkdownBlock, compute_signed_spread, format_compact_num, format_compact_usd,
        format_elapsed_age, parse_inline_spans, parse_markdown_blocks, screener_venue_priority,
        tick_flash_bg,
    };
    use crate::GalerWorkstationView;
    use galer_theme::palette_for;
    use galer_types::{ColorScheme, InstrumentId};
    use std::time::Duration;

    #[test]
    fn screener_dedup_priority_and_single_venue_book_filter_are_honest()
    -> galer_types::GalerResult<()> {
        let binance_btc = InstrumentId::new("BINANCE:BTCUSDT")?;
        let bybit_btc = InstrumentId::new("BYBIT:BTCUSDT")?;
        let okx_btc = InstrumentId::new("OKX:BTCUSDT")?;

        assert!(
            screener_venue_priority(&binance_btc, true, 1_000)
                > screener_venue_priority(&bybit_btc, true, 1_000)
        );
        assert!(
            screener_venue_priority(&bybit_btc, true, 1_000)
                > screener_venue_priority(&okx_btc, true, 1_000)
        );
        assert!(
            screener_venue_priority(&okx_btc, true, 1_000)
                > screener_venue_priority(&binance_btc, false, 0),
            "live hydrated quote must always beat unhydrated primary venue"
        );

        // Single-venue order book filter must return `None` when filtered venue has no live book
        // (never silently falling back to cross-venue combined books under a single-venue label!).
        let mut engine = galer_engine::GalerEngine::new_seeded()?;
        engine.workspace.orderbook_config.venue_filter = Some("nonexistent-venue".to_owned());
        let view = GalerWorkstationView::new(engine);
        assert!(
            view.build_filtered_grouped_book(&binance_btc).is_none(),
            "missing venue filter must return None instead of leaking cross-venue books"
        );
        Ok(())
    }

    #[test]
    fn compact_market_formatters_and_tick_flash_behave_honestly() {
        assert_eq!(format_compact_usd(0.0), "—");
        assert_eq!(format_compact_usd(2_450_000_000_000.0), "$2.45T");
        assert_eq!(format_compact_usd(1_520_000_000.0), "$1.52B");
        assert_eq!(format_compact_usd(42_500_000.0), "$42.50M");
        assert_eq!(format_compact_usd(12_300.0), "$12.3K");
        assert_eq!(format_compact_num(5_400_000.0), "5.40M");
        assert_eq!(format_compact_num(-1.0), "—");

        let pal = palette_for(ColorScheme::Dark);
        let base = pal.bg;
        let up_tint = tick_flash_bg(base, 1, 10_000, 10_500, pal);
        let dn_tint = tick_flash_bg(base, -1, 10_000, 10_500, pal);
        let stale = tick_flash_bg(base, 1, 10_000, 12_000, pal);
        assert_ne!(up_tint, base, "recent uptick must flash green tint");
        assert_ne!(dn_tint, base, "recent downtick must flash red tint");
        assert_ne!(up_tint, dn_tint);
        assert_eq!(stale, base, "stale tick >1.5s must settle cleanly back to base");
    }

    #[test]
    fn elapsed_age_formats_real_durations() {
        assert_eq!(format_elapsed_age(Duration::from_secs(0)), "now");
        assert_eq!(format_elapsed_age(Duration::from_secs(44)), "now");
        assert_eq!(format_elapsed_age(Duration::from_secs(45)), "1m");
        assert_eq!(format_elapsed_age(Duration::from_secs(125)), "2m");
        assert_eq!(format_elapsed_age(Duration::from_secs(3_600)), "1h");
        assert_eq!(format_elapsed_age(Duration::from_secs(90_000)), "1d");
    }

    #[test]
    fn signed_spread_preserves_negative_crossed_books() {
        let (mid_ok, abs_ok, bps_ok, crossed_ok) = compute_signed_spread(100.0, 100.5);
        assert!(!crossed_ok);
        assert!((mid_ok - 100.25).abs() < 1e-9);
        assert!((abs_ok - 0.5).abs() < 1e-9);
        assert!(bps_ok > 0.0);

        let (mid_x, abs_x, bps_x, crossed_x) = compute_signed_spread(101.0, 100.0);
        assert!(crossed_x);
        assert!((mid_x - 100.5).abs() < 1e-9);
        assert!((abs_x - (-1.0)).abs() < 1e-9);
        assert!(bps_x < 0.0, "crossed book must report negative bps, not .abs()");
    }

    #[test]
    fn markdown_parser_handles_headings_lists_tables_and_code_blocks() {
        let md = "## Thesis\n\n- **Bullish** bias on `BTCUSDT`\n- Target 98k\n\n| Metric | Value |\n| --- | --- |\n| RSI | 62.4 |\n\n```rust\nlet x = 1;\n```\n\n---";
        let blocks = parse_markdown_blocks(md);
        assert!(matches!(
            blocks.first(),
            Some(MarkdownBlock::Heading { level: 2, text }) if text == "Thesis"
        ));
        assert!(blocks
            .iter()
            .any(|b| matches!(b, MarkdownBlock::BulletList(items) if items.len() == 2)));
        assert!(blocks
            .iter()
            .any(|b| matches!(b, MarkdownBlock::Table { headers, rows } if headers.len() == 2 && rows.len() == 1)));
        assert!(blocks
            .iter()
            .any(|b| matches!(b, MarkdownBlock::CodeBlock { lang, code } if lang == "rust" && code == "let x = 1;")));
        assert!(blocks.iter().any(|b| matches!(b, MarkdownBlock::HorizontalRule)));

        let spans = parse_inline_spans("Buy **BTC** via `router:plan` *now*");
        assert!(spans.contains(&InlineSpan::Bold("BTC".to_owned())));
        assert!(spans.contains(&InlineSpan::Code("router:plan".to_owned())));
        assert!(spans.contains(&InlineSpan::Italic("now".to_owned())));
    }

    #[test]
    fn calibrated_quant_decision_formatters_render_probability_ev_wfe_and_scaled_plan() {
        let meta = galer_acp::QuantDecisionMeta {
            p_tp_pct: Some(46.2),
            p_tp_lower_90_pct: Some(37.4),
            effective_n: Some(34.0),
            ev_r: Some(0.31),
            ev_r_lower_90: Some(0.12),
            wfe_pct: Some(68.1),
            dsr: Some(0.91),
            regime: "TREND_UP".to_owned(),
            htf_alignment: "ALIGNED_BULL".to_owned(),
            entry_kind: "PULLBACK_LIMIT".to_owned(),
            entry_price: Some(95_120.0),
            stop_loss: Some(94_400.0),
            tp1_price: Some(95_900.0),
            be_ratchet_price: Some(95_180.0),
            tp2_price: Some(96_850.0),
            r_multiple: Some(2.4),
            max_hold_bars: Some(24),
            calendar_blackout: None,
            abstention_reasons: Vec::new(),
            gate_passed: true,
            is_synthetic: false,
        };
        let edge = super::format_calibrated_edge_line(&meta).unwrap_or_default();
        assert!(edge.contains("P(TP) 46% [LB 37%, n=34]"), "edge={edge}");
        assert!(edge.contains("EV +0.31R"), "edge={edge}");
        assert!(edge.contains("WFE 68%"), "edge={edge}");

        let plan = super::format_scaled_plan_line(&meta).unwrap_or_default();
        assert!(plan.contains("TP1 "), "plan={plan}");
        assert!(plan.contains("BE "), "plan={plan}");
        assert!(plan.contains("TP2 "), "plan={plan}");
        assert!(plan.contains("Max 24b"), "plan={plan}");

        let pal = palette_for(ColorScheme::Dark);
        assert_eq!(super::entry_kind_badge("PULLBACK_LIMIT", pal).0, "Pullback Limit");
        assert_eq!(super::entry_kind_badge("STOP_LIMIT", pal).0, "Stop-Limit");
        assert_eq!(super::entry_kind_badge("WAIT", pal).0, "WAIT");

        assert_eq!(
            super::format_htf_alignment_pill("HTF 4h NEUTRAL (+0.00)").as_deref(),
            Some("HTF: 4h NEUTRAL (+0.00)")
        );
        assert_eq!(
            super::format_htf_alignment_pill("HTF: 4h BULL").as_deref(),
            Some("HTF: 4h BULL")
        );
        assert_eq!(
            super::format_htf_alignment_pill("ALIGNED_BULL").as_deref(),
            Some("HTF: ALIGNED_BULL")
        );
    }
}
