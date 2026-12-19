//! Shared GPUI `0.3.0` Motion, Spring Physics, Elevation & Tactile Interaction System for GALER.
//!
//! Centralizes timing tokens, damped harmonic springs (`SpringConfig`), color interpolation,
//! elevation shadows, tactile `.hover()` / `.active()` styling helpers, and zero-jitter
//! `with_animation` / `with_spring` element wrappers.
//!
//! Every animation and spring automatically respects [`gpui::App::reduce_motion`] and uses
//! deterministic keys or static spring IDs so 60 FPS market-data repaints never trigger replay jitter.

use crate::chart::to_gpui_rgba;
use crate::state::PopoverKind;
use galer_theme::{Rgba8, ThemePalette};
use galer_types::ColorScheme;
use gpui::{
    Animation, AnimationElement, AnimationExt, AnimationPhase, BoxShadow, Div, ElementId, Hsla,
    InteractiveElement, IntoElement, ParentElement, Pixels, Rgba, SpringAnimation,
    SpringAnimationElement, SpringConfig, Stateful, StatefulInteractiveElement, Styled, div,
    ease_in_out, ease_out_quint, linear_color_stop, linear_gradient, px, relative,
};
use std::f32::consts::PI;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Motion Timing Tokens
// ---------------------------------------------------------------------------

/// Micro-interaction feedback duration (`110ms`).
pub(crate) const DUR_FAST: Duration = Duration::from_millis(110);
/// Standard control & crossfade transition duration (`160ms`).
pub(crate) const DUR_NORMAL: Duration = Duration::from_millis(160);
/// Modal, popover, flyout, and floating toolbar entrance duration (`180ms`).
pub(crate) const DUR_ENTER: Duration = Duration::from_millis(180);
/// Modal backdrop dim fade duration (`140ms`).
pub(crate) const DUR_BACKDROP: Duration = Duration::from_millis(140);
/// Continuous T3 working shimmer sweep period (`1400ms`).
pub(crate) const DUR_SHIMMER: Duration = Duration::from_millis(1400);
/// Breathing status-dot pulse period (`1800ms`).
pub(crate) const DUR_PULSE: Duration = Duration::from_millis(1800);
/// Editable text input caret blink period (`1060ms`, 530ms on / 530ms off).
pub(crate) const DUR_CARET: Duration = Duration::from_millis(1060);

// ---------------------------------------------------------------------------
// Damped Harmonic Spring Presets
// ---------------------------------------------------------------------------

/// Crisp, tactile spring for toggle switches, pills, and micro-indicators.
pub(crate) const SPRING_SNAPPY: SpringConfig = SpringConfig::new(420.0, 30.0, 1.0);
/// Smooth, balanced spring for collapsible sidebars, right dock resizing, and bottom drawers.
pub(crate) const SPRING_PANEL: SpringConfig = SpringConfig::new(290.0, 28.0, 1.0);
/// Fluid spring for live quota meters and installer download progress bars.
pub(crate) const SPRING_BAR: SpringConfig = SpringConfig::new(240.0, 26.0, 1.0);
/// Responsive spring for editable input focus rings and border transitions.
pub(crate) const SPRING_FOCUS: SpringConfig = SpringConfig::new(360.0, 28.0, 1.0);

// ---------------------------------------------------------------------------
// Scalar, Color & Deterministic Key Helpers
// ---------------------------------------------------------------------------

/// Linearly interpolates between `a` and `b` with `t` clamped to `[0.0, 1.0]`.
#[inline]
pub(crate) fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    a + (b - a) * t
}

/// Linearly interpolates all four RGBA channels between `a` and `b` (`t` clamped to `[0.0, 1.0]`).
pub(crate) fn lerp_rgba8(a: Rgba8, b: Rgba8, t: f32) -> Rgba8 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 {
        lerp_f32(f32::from(x), f32::from(y), t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgba8::rgba(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b), ch(a.a, b.a))
}

#[inline]
fn perceived_luma(c: Rgba8) -> f32 {
    0.299 * f32::from(c.r) + 0.587 * f32::from(c.g) + 0.114 * f32::from(c.b)
}

/// Computes a theme-aware hover tint for a surface, row, or pill background.
pub(crate) fn hover_tint(base: Rgba8, pal: ThemePalette) -> Rgba8 {
    let is_dark = pal.scheme == ColorScheme::Dark;
    if base.a == 0 {
        return if is_dark {
            Rgba8::rgba(255, 255, 255, 16)
        } else {
            Rgba8::rgba(15, 23, 42, 12)
        };
    }
    if is_dark {
        if base == pal.bg || base == pal.surface {
            return pal.surface_elev;
        }
        if perceived_luma(base) > 185.0 {
            lerp_rgba8(base, Rgba8::rgba(20, 22, 28, base.a), 0.10)
        } else {
            lerp_rgba8(base, Rgba8::rgba(255, 255, 255, base.a), 0.09)
        }
    } else {
        if base == pal.bg {
            return pal.surface;
        }
        if base == pal.surface {
            return pal.surface_elev;
        }
        if perceived_luma(base) < 70.0 {
            lerp_rgba8(base, Rgba8::rgba(255, 255, 255, base.a), 0.12)
        } else {
            lerp_rgba8(base, Rgba8::rgba(15, 23, 42, base.a), 0.06)
        }
    }
}

/// Computes a theme-aware pressed/active tint for a surface, row, or pill background.
pub(crate) fn active_tint(base: Rgba8, pal: ThemePalette) -> Rgba8 {
    let is_dark = pal.scheme == ColorScheme::Dark;
    if base.a == 0 {
        return if is_dark {
            Rgba8::rgba(255, 255, 255, 28)
        } else {
            Rgba8::rgba(15, 23, 42, 22)
        };
    }
    if is_dark {
        if base == pal.bg || base == pal.surface {
            return pal.selected_bg;
        }
        if perceived_luma(base) > 185.0 {
            lerp_rgba8(base, Rgba8::rgba(15, 17, 22, base.a), 0.20)
        } else {
            lerp_rgba8(base, Rgba8::rgba(255, 255, 255, base.a), 0.16)
        }
    } else {
        if base == pal.bg || base == pal.surface {
            return pal.selected_bg;
        }
        if perceived_luma(base) < 70.0 {
            lerp_rgba8(base, Rgba8::rgba(255, 255, 255, base.a), 0.20)
        } else {
            lerp_rgba8(base, Rgba8::rgba(15, 23, 42, base.a), 0.12)
        }
    }
}

/// Computes a subtle hover lift for primary/accent buttons (lightens dark/saturated fills,
/// gently softens near-white inverted buttons so contrast feedback is always perceptible).
pub(crate) fn accent_hover(c: Rgba8) -> Rgba8 {
    if perceived_luma(c) > 200.0 {
        lerp_rgba8(c, Rgba8::rgba(24, 28, 36, c.a), 0.10)
    } else {
        lerp_rgba8(c, Rgba8::rgba(255, 255, 255, c.a), 0.12)
    }
}

/// Computes a crisp depressed/active tone for primary/accent buttons.
pub(crate) fn accent_active(c: Rgba8) -> Rgba8 {
    if perceived_luma(c) > 200.0 {
        lerp_rgba8(c, Rgba8::rgba(18, 20, 26, c.a), 0.22)
    } else {
        lerp_rgba8(c, Rgba8::rgba(10, 12, 16, c.a), 0.16)
    }
}

/// Deterministic 64-bit FNV-1a hash for stable zero-allocation animation element keys.
pub(crate) fn fnv_hash_str(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in s.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Returns a stable deterministic `u64` key per [`PopoverKind`] (including parameterized
/// flyout group / indicator slug / provider ID) so enter animations replay when opening or
/// switching popovers while staying 100% invariant across 60 FPS live-data repaints.
pub(crate) fn popover_anim_key(kind: &PopoverKind) -> u64 {
    const TAG_SHIFT: u64 = 56;
    const PAYLOAD_MASK: u64 = 0x00ff_ffff_ffff_ffff;
    let mix = |tag: u64, payload: &str| -> u64 {
        (tag << TAG_SHIFT) | (fnv_hash_str(payload) & PAYLOAD_MASK)
    };
    match kind {
        PopoverKind::SymbolSearch => 1 << TAG_SHIFT,
        PopoverKind::CompareSymbol => 2 << TAG_SHIFT,
        PopoverKind::TimeframeMenu => 3 << TAG_SHIFT,
        PopoverKind::ChartStyleMenu => 4 << TAG_SHIFT,
        PopoverKind::LayoutMenu => 5 << TAG_SHIFT,
        PopoverKind::IndicatorsModal => 6 << TAG_SHIFT,
        PopoverKind::FavoriteIndicatorsMenu => 7 << TAG_SHIFT,
        PopoverKind::IndicatorTemplatesMenu => 8 << TAG_SHIFT,
        PopoverKind::WorkspacesMenu => 9 << TAG_SHIFT,
        PopoverKind::DrawingGroupFlyout(group) => mix(10, group),
        PopoverKind::MagnetMenu => 11 << TAG_SHIFT,
        PopoverKind::OrderBookVenueMenu => 12 << TAG_SHIFT,
        PopoverKind::OrderBookTickMenu => 13 << TAG_SHIFT,
        PopoverKind::OrderBookSettingsMenu => 14 << TAG_SHIFT,
        PopoverKind::WatchlistViewMenu => 15 << TAG_SHIFT,
        PopoverKind::QuantChatOptionsMenu => 16 << TAG_SHIFT,
        PopoverKind::QuantModelMenu => 17 << TAG_SHIFT,
        PopoverKind::QuantPermissionsMenu => 18 << TAG_SHIFT,
        PopoverKind::QuantAttachmentsMenu => 19 << TAG_SHIFT,
        PopoverKind::QuantQuickActionsMenu => 20 << TAG_SHIFT,
        PopoverKind::ChartSettingsModal => 21 << TAG_SHIFT,
        PopoverKind::ConnectAgentModal => 22 << TAG_SHIFT,
        PopoverKind::WorkflowsModal => 23 << TAG_SHIFT,
        PopoverKind::CommandPalette => 24 << TAG_SHIFT,
        PopoverKind::TrayPopover => 25 << TAG_SHIFT,
        PopoverKind::IndicatorParamsPopover(slug) => mix(26, slug),
        PopoverKind::ProviderSignInMenu(pid) => mix(27, pid),
        PopoverKind::UpdatePopover => 28 << TAG_SHIFT,
        PopoverKind::GoToDateModal => 29 << TAG_SHIFT,
        PopoverKind::TimezoneMenu => 30 << TAG_SHIFT,
        PopoverKind::PriceAxisActionMenu => 31 << TAG_SHIFT,
    }
}

// ---------------------------------------------------------------------------
// Elevation & Focus Ring Shadows (Zed ElevationIndex contact-lip + ambient layers)
// ---------------------------------------------------------------------------

/// Scales every shadow layer's alpha by `factor` (clamped to `[0.0, 1.0]`).
///
/// Use with `t.powi(3)` inside enter animations so semi-transparent surfaces never reveal
/// a dark shadow slab mid-fade (`gpui-component` popover pattern).
pub(crate) fn scale_shadows(shadows: &[BoxShadow], factor: f32) -> Vec<BoxShadow> {
    let f = factor.clamp(0.0, 1.0);
    if f <= 0.002 {
        return Vec::new();
    }
    shadows
        .iter()
        .map(|s| {
            let mut next = s.clone();
            next.color.a *= f;
            next
        })
        .collect()
}

/// Medium elevation shadow for floating pills, scroll-to-bottom badges, and toast banners.
pub(crate) fn surface_shadow_md(is_dark: bool) -> Vec<BoxShadow> {
    let lip = if is_dark { 0.08 } else { 0.04 };
    let primary = if is_dark { 0.36 } else { 0.12 };
    let ambient = if is_dark { 0.20 } else { 0.06 };
    vec![
        // 1px crisp contact lip (Zed ElevationIndex)
        BoxShadow::new(px(0.0), px(1.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: lip })),
        BoxShadow::new(px(0.0), px(3.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: primary }))
            .blur_radius(px(8.0))
            .spread_radius(px(-2.0)),
        BoxShadow::new(px(0.0), px(2.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: ambient }))
            .blur_radius(px(3.0)),
    ]
}

/// Large elevation shadow for dropdown popovers, context menus, flyouts, and floating toolbars.
pub(crate) fn surface_shadow_lg(is_dark: bool) -> Vec<BoxShadow> {
    let lip = if is_dark { 0.10 } else { 0.04 };
    let primary = if is_dark { 0.48 } else { 0.16 };
    let ambient = if is_dark { 0.24 } else { 0.08 };
    vec![
        // 1px crisp contact lip (Zed ElevationIndex)
        BoxShadow::new(px(0.0), px(1.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: lip })),
        BoxShadow::new(px(0.0), px(8.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: primary }))
            .blur_radius(px(20.0))
            .spread_radius(px(-4.0)),
        BoxShadow::new(px(0.0), px(3.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: ambient }))
            .blur_radius(px(6.0))
            .spread_radius(px(-1.0)),
    ]
}

/// Deep elevation shadow for centered modal dialogs (`Symbol Search`, `Chart Settings`, `Workflows`, etc.).
pub(crate) fn surface_shadow_xl(is_dark: bool) -> Vec<BoxShadow> {
    let lip = if is_dark { 0.14 } else { 0.05 };
    let mid = if is_dark { 0.24 } else { 0.08 };
    let primary = if is_dark { 0.60 } else { 0.20 };
    let ambient = if is_dark { 0.30 } else { 0.10 };
    vec![
        // 1px crisp contact lip + progressive ambient blurs (Zed ModalSurface)
        BoxShadow::new(px(0.0), px(1.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: lip })),
        BoxShadow::new(px(0.0), px(3.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: mid }))
            .blur_radius(px(6.0)),
        BoxShadow::new(px(0.0), px(18.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: primary }))
            .blur_radius(px(40.0))
            .spread_radius(px(-8.0)),
        BoxShadow::new(px(0.0), px(7.0), Hsla::from(Rgba { r: 0.0, g: 0.0, b: 0.0, a: ambient }))
            .blur_radius(px(14.0))
            .spread_radius(px(-3.0)),
    ]
}

/// Soft outer focus ring glow around focused inputs and composers.
pub(crate) fn focus_ring_shadow(accent: Rgba8, alpha: f32) -> Vec<BoxShadow> {
    let clamped = alpha.clamp(0.0, 1.0);
    if clamped <= 0.005 {
        return Vec::new();
    }
    let ring = Hsla::from(to_gpui_rgba(accent)).alpha(clamped);
    vec![
        BoxShadow::new(px(0.0), px(0.0), ring)
            .blur_radius(px(6.0))
            .spread_radius(px(1.0)),
    ]
}

// ---------------------------------------------------------------------------
// Tactile Interactive Style Helpers (Zed zero-opacity-bleed color + border shifts)
// ---------------------------------------------------------------------------
// NOTE:
// 1. GPUI debug-asserts that `.hover()` is never called twice on the same element.
//    Use `interactive_*` on elements without an existing `.hover()`, and `tactile_active`
//    on elements that already specify a custom `.hover(...)`.
// 2. Avoid `.opacity(<1.0)` inside `.hover()`/`.active()` on container controls: GPUI
//    multiplies opacity per primitive rather than compositing subtrees, causing background
//    bleed-through. Pure fill/border shifts stay razor sharp.

/// Adds consistent hover & active press response to a pill, chip, tab, or compact button.
pub(crate) fn interactive_pill(
    el: Stateful<Div>,
    base_bg: Rgba8,
    pal: ThemePalette,
) -> Stateful<Div> {
    let h_bg = hover_tint(base_bg, pal);
    let a_bg = active_tint(base_bg, pal);
    el.hover(move |s| s.bg(to_gpui_rgba(h_bg)))
        .active(move |s| s.bg(to_gpui_rgba(a_bg)))
}

/// Adds hover fill + border contrast boost (`border -> border_strong`) & crisp press response
/// for bordered pills and outlined buttons (Zed `ButtonStyle::Outlined` pattern).
pub(crate) fn interactive_outlined(
    el: Stateful<Div>,
    base_bg: Rgba8,
    base_border: Rgba8,
    pal: ThemePalette,
) -> Stateful<Div> {
    let h_bg = hover_tint(base_bg, pal);
    let a_bg = active_tint(base_bg, pal);
    let h_border = if base_border == pal.border_faint || base_border == pal.border {
        pal.border_strong
    } else {
        hover_tint(base_border, pal)
    };
    el.hover(move |s| {
        s.bg(to_gpui_rgba(h_bg))
            .border_color(to_gpui_rgba(h_border))
    })
    .active(move |s| {
        s.bg(to_gpui_rgba(a_bg))
            .border_color(to_gpui_rgba(base_border))
    })
}

/// Adds subtle hover highlight & crisp press response to a list/table/menu row.
pub(crate) fn interactive_row(
    el: Stateful<Div>,
    base_bg: Rgba8,
    pal: ThemePalette,
) -> Stateful<Div> {
    let h_bg = hover_tint(base_bg, pal);
    let a_bg = active_tint(base_bg, pal);
    el.hover(move |s| s.bg(to_gpui_rgba(h_bg)))
        .active(move |s| s.bg(to_gpui_rgba(a_bg)))
}

/// Adds hover & press feedback to square/rail icon buttons while preserving active-state fill colors
/// without subtree opacity bleed.
pub(crate) fn interactive_icon_btn(
    el: Stateful<Div>,
    active_state: bool,
    pal: ThemePalette,
) -> Stateful<Div> {
    if active_state {
        let is_dark = pal.scheme == ColorScheme::Dark;
        let hover_rim = Hsla::from(Rgba {
            r: if is_dark { 1.0 } else { 0.0 },
            g: if is_dark { 1.0 } else { 0.0 },
            b: if is_dark { 1.0 } else { 0.0 },
            a: if is_dark { 0.14 } else { 0.08 },
        });
        let press_rim = Hsla::from(Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: if is_dark { 0.22 } else { 0.14 },
        });
        el.hover(move |s| {
            s.shadow(vec![
                BoxShadow::new(px(0.0), px(0.0), hover_rim)
                    .spread_radius(px(1.0))
                    .inset(),
            ])
        })
        .active(move |s| {
            s.shadow(vec![
                BoxShadow::new(px(0.0), px(1.0), press_rim)
                    .blur_radius(px(3.0))
                    .inset(),
            ])
        })
    } else {
        let h_bg = hover_tint(pal.bg, pal);
        let a_bg = active_tint(pal.bg, pal);
        el.hover(move |s| s.bg(to_gpui_rgba(h_bg)))
            .active(move |s| s.bg(to_gpui_rgba(a_bg)))
    }
}

/// Adds crisp hover lift & pressed depth to solid primary/CTA buttons (`BUY`, `SELL`, `ACP`, `Download`).
pub(crate) fn interactive_primary_btn(el: Stateful<Div>, accent: Rgba8) -> Stateful<Div> {
    let h_bg = accent_hover(accent);
    let a_bg = accent_active(accent);
    el.hover(move |s| s.bg(to_gpui_rgba(h_bg)))
        .active(move |s| s.bg(to_gpui_rgba(a_bg)))
}

/// Adds active/pressed feedback ONLY — safe for elements that already define `.hover(...)`.
pub(crate) fn tactile_active(el: Stateful<Div>, press_bg: Rgba8) -> Stateful<Div> {
    el.active(move |s| s.bg(to_gpui_rgba(press_bg)))
}

// ---------------------------------------------------------------------------
// GPUI `with_animation` & `with_spring` Element Wrappers
// ---------------------------------------------------------------------------

/// Smoothly fades an element in from opacity `0.0 -> 1.0` using `ease_out_quint()`.
pub(crate) fn animate_fade<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    dur: Duration,
    el: E,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(dur).with_easing(ease_out_quint()),
        |el, t| el.opacity(t.clamp(0.0, 1.0)),
    )
}

/// Smoothly fades an element in (`0.35 -> 1.0` so frame 1 never blinks blank) while gliding
/// vertically from `offset_y -> 0px` (`ease_out_quint()`).
pub(crate) fn animate_enter_y<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    offset_y: f32,
    dur: Duration,
    el: E,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(dur).with_easing(ease_out_quint()),
        move |el, t| {
            let t = t.clamp(0.0, 1.0);
            el.opacity(lerp_f32(0.35, 1.0, t))
                .mt(px(offset_y * (1.0 - t)))
        },
    )
}

/// Smoothly enters an elevated surface vertically while ramping shadow alpha by `t^3`
/// so semi-transparent surfaces never flash a dark shadow slab mid-fade.
pub(crate) fn animate_enter_y_elevated<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    offset_y: f32,
    dur: Duration,
    shadows: Vec<BoxShadow>,
    el: E,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(dur).with_easing(ease_out_quint()),
        move |el, t| {
            let t = t.clamp(0.0, 1.0);
            el.opacity(lerp_f32(0.35, 1.0, t))
                .mt(px(offset_y * (1.0 - t)))
                .shadow(scale_shadows(&shadows, t * t * t))
        },
    )
}

/// Smoothly enters an elevated surface horizontally while ramping shadow alpha by `t^3`
/// (ideal for `DrawingGroupFlyout` and side popovers).
pub(crate) fn animate_enter_x_elevated<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    offset_x: f32,
    dur: Duration,
    shadows: Vec<BoxShadow>,
    el: E,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(dur).with_easing(ease_out_quint()),
        move |el, t| {
            let t = t.clamp(0.0, 1.0);
            el.opacity(lerp_f32(0.35, 1.0, t))
                .ml(px(offset_x * (1.0 - t)))
                .shadow(scale_shadows(&shadows, t * t * t))
        },
    )
}

/// Drives a container's width smoothly with [`SPRING_PANEL`] (preserves velocity across target updates).
pub(crate) fn spring_width_container<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    from_w: f32,
    to_w: f32,
    el: E,
) -> SpringAnimationElement<E> {
    el.with_spring(
        id,
        SpringAnimation::new(SPRING_PANEL)
            .to(px(to_w.max(0.0)))
            .from(px(from_w.max(0.0)))
            .with_epsilon(0.25),
        |el, w: Pixels| el.w(px(f32::from(w).max(0.0))),
    )
}

/// Drives a container's height smoothly with [`SPRING_PANEL`] (preserves velocity across target updates).
pub(crate) fn spring_height_container<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    from_h: f32,
    to_h: f32,
    el: E,
) -> SpringAnimationElement<E> {
    el.with_spring(
        id,
        SpringAnimation::new(SPRING_PANEL)
            .to(px(to_h.max(0.0)))
            .from(px(from_h.max(0.0)))
            .with_epsilon(0.25),
        |el, h: Pixels| el.h(px(f32::from(h).max(0.0))),
    )
}

/// Spring-driven sliding toggle switch track + thumb with smooth RGBA track color interpolation.
///
/// Starts settled at `enabled` on initial mount (zero false flip on modal open) and smoothly
/// glides with preserved velocity on every toggle.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spring_toggle_visual(
    id: impl Into<ElementId>,
    enabled: bool,
    track_w: f32,
    track_h: f32,
    thumb_sz: f32,
    on_bg: Rgba8,
    off_bg: Rgba8,
    thumb_bg: Rgba8,
) -> SpringAnimationElement<Div> {
    let travel = (track_w - thumb_sz - 4.0).max(0.0);
    let top_inset = ((track_h - thumb_sz) * 0.5).max(1.0);
    let off_col = to_gpui_rgba(off_bg);
    let on_col = to_gpui_rgba(on_bg);
    let thumb_col = to_gpui_rgba(thumb_bg);

    div()
        .relative()
        .w(px(track_w))
        .h(px(track_h))
        .rounded(px(99.0))
        .flex_shrink_0()
        .with_spring(
            id,
            SpringAnimation::new(SPRING_SNAPPY)
                .to(enabled)
                .with_epsilon(0.004),
            move |track, phase: AnimationPhase| {
                let bg = phase.interpolate_clamped(off_col, on_col);
                let left_px = phase
                    .interpolate(2.0_f32, 2.0 + travel)
                    .clamp(1.0, 3.0 + travel);
                track.bg(bg).child(
                    div()
                        .absolute()
                        .top(px(top_inset))
                        .left(px(left_px))
                        .w(px(thumb_sz))
                        .h(px(thumb_sz))
                        .rounded(px(99.0))
                        .bg(thumb_col)
                        .shadow_xs(),
                )
            },
        )
}

/// Smoothly animates a horizontal progress/quota fill bar's relative width via [`SPRING_BAR`].
pub(crate) fn spring_progress_fill(
    id: impl Into<ElementId>,
    fraction: f32,
    height: f32,
    fill_color: Rgba8,
) -> SpringAnimationElement<Div> {
    let target = fraction.clamp(0.0, 1.0);
    div()
        .h(px(height))
        .rounded(px(99.0))
        .bg(to_gpui_rgba(fill_color))
        .with_spring(
            id,
            SpringAnimation::new(SPRING_BAR)
                .to(target)
                .from(0.0_f32)
                .with_epsilon(0.002),
            |bar, frac: f32| bar.w(relative(frac.clamp(0.0, 1.0))),
        )
}

/// Cosine breathing pulse easing that starts at `1.0` (`delta == 0.0`, so GPUI's
/// `reduce_motion` static state stays solid `1.0`!) and smoothly breathes `1.0 -> min_alpha -> 1.0`.
#[inline]
pub(crate) fn breathing_pulse(delta: f32, min_alpha: f32) -> f32 {
    if !delta.is_finite() {
        return 1.0;
    }
    let phase = delta.rem_euclid(1.0);
    let wave = 0.5 * (1.0 + (2.0 * PI * phase).cos());
    lerp_f32(min_alpha.clamp(0.0, 1.0), 1.0, wave)
}

/// App-clock-synced breathing status dot (`1.0 -> 0.45 -> 1.0` at capped 30 FPS;
/// settles at crisp solid `1.0` when system `reduce_motion` is enabled).
pub(crate) fn pulsing_dot(
    id: impl Into<ElementId>,
    size: f32,
    color: Rgba8,
) -> AnimationElement<Div> {
    div()
        .w(px(size))
        .h(px(size))
        .rounded(px(99.0))
        .flex_shrink_0()
        .bg(to_gpui_rgba(color))
        .with_animation(
            id,
            Animation::new(DUR_PULSE)
                .repeat_synced()
                .with_easing(|delta| breathing_pulse(delta, 0.45))
                .with_max_fps(30.0),
            |dot, alpha| dot.opacity(alpha.clamp(0.0, 1.0)),
        )
}

/// Smooth 60 FPS GPU-accelerated T3 shimmer sweep bar (`width <= 0.0` fills parent width).
pub(crate) fn shimmer_text_bar(
    id: impl Into<ElementId>,
    width: f32,
    height: f32,
    base: Rgba8,
    highlight: Rgba8,
) -> AnimationElement<Div> {
    let mut track = div()
        .relative()
        .h(px(height))
        .rounded(px(99.0))
        .overflow_hidden()
        .bg(to_gpui_rgba(base));
    if width > 0.0 {
        track = track.w(px(width));
    } else {
        track = track.w_full();
    }

    let edge_transparent = Hsla::from(to_gpui_rgba(highlight)).alpha(0.0);
    let peak = Hsla::from(to_gpui_rgba(highlight));

    track.with_animation(
        id,
        Animation::new(DUR_SHIMMER)
            .repeat_synced()
            .with_easing(ease_in_out),
        move |bar, t| {
            let sweep_left = -0.44 + t.clamp(0.0, 1.0) * 1.44;
            let lead = linear_gradient(
                90.0,
                linear_color_stop(edge_transparent, 0.0),
                linear_color_stop(peak, 1.0),
            );
            let trail = linear_gradient(
                90.0,
                linear_color_stop(peak, 0.0),
                linear_color_stop(edge_transparent, 1.0),
            );
            bar.child(
                div()
                    .absolute()
                    .top(px(0.0))
                    .left(relative(sweep_left))
                    .w(relative(0.44))
                    .h_full()
                    .flex()
                    .child(div().flex_1().h_full().bg(lead))
                    .child(div().flex_1().h_full().bg(trail)),
            )
        },
    )
}

/// Low-CPU app-synced blinking text caret (`with_steps(2)` schedules only 2 frames/sec;
/// renders solid `1.0` when system `reduce_motion` is enabled).
pub(crate) fn blinking_caret(
    id: impl Into<ElementId>,
    height: f32,
    color: Rgba8,
) -> AnimationElement<Div> {
    div()
        .w(px(1.5))
        .h(px(height))
        .flex_shrink_0()
        .rounded(px(1.0))
        .bg(to_gpui_rgba(color))
        .with_animation(
            id,
            Animation::new(DUR_CARET)
                .repeat_synced()
                .with_steps(2)
                .with_easing(|t| if t < 0.25 { 1.0 } else { 0.08 }),
            |caret, alpha| caret.opacity(alpha),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn lerp_f32_clamps_and_interpolates() {
        assert!((lerp_f32(10.0, 20.0, 0.0) - 10.0).abs() < 1e-6);
        assert!((lerp_f32(10.0, 20.0, 0.5) - 15.0).abs() < 1e-6);
        assert!((lerp_f32(10.0, 20.0, 1.0) - 20.0).abs() < 1e-6);
        assert!((lerp_f32(10.0, 20.0, -0.5) - 10.0).abs() < 1e-6);
        assert!((lerp_f32(10.0, 20.0, 2.5) - 20.0).abs() < 1e-6);
    }

    #[test]
    fn lerp_rgba8_interpolates_all_channels_cleanly() {
        let a = Rgba8::rgba(0, 100, 200, 50);
        let b = Rgba8::rgba(100, 200, 0, 250);
        assert_eq!(lerp_rgba8(a, b, 0.0), a);
        assert_eq!(lerp_rgba8(a, b, 1.0), b);
        assert_eq!(lerp_rgba8(a, b, 0.5), Rgba8::rgba(50, 150, 100, 150));
        assert_eq!(lerp_rgba8(a, b, -1.0), a);
        assert_eq!(lerp_rgba8(a, b, 3.0), b);
    }

    #[test]
    fn fnv_hash_str_is_deterministic_and_distinct() {
        let h1 = fnv_hash_str("Lines");
        let h2 = fnv_hash_str("Lines");
        let h3 = fnv_hash_str("Shapes");
        let h4 = fnv_hash_str("");
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
        assert_ne!(h1, h4);
        assert_ne!(h3, h4);
    }

    #[test]
    fn popover_anim_keys_are_unique_across_all_variants_and_payloads() {
        let samples = vec![
            PopoverKind::SymbolSearch,
            PopoverKind::CompareSymbol,
            PopoverKind::TimeframeMenu,
            PopoverKind::ChartStyleMenu,
            PopoverKind::LayoutMenu,
            PopoverKind::IndicatorsModal,
            PopoverKind::FavoriteIndicatorsMenu,
            PopoverKind::IndicatorTemplatesMenu,
            PopoverKind::WorkspacesMenu,
            PopoverKind::DrawingGroupFlyout("Lines".to_owned()),
            PopoverKind::DrawingGroupFlyout("Shapes".to_owned()),
            PopoverKind::MagnetMenu,
            PopoverKind::OrderBookVenueMenu,
            PopoverKind::OrderBookTickMenu,
            PopoverKind::OrderBookSettingsMenu,
            PopoverKind::WatchlistViewMenu,
            PopoverKind::QuantChatOptionsMenu,
            PopoverKind::QuantModelMenu,
            PopoverKind::QuantPermissionsMenu,
            PopoverKind::QuantAttachmentsMenu,
            PopoverKind::QuantQuickActionsMenu,
            PopoverKind::ChartSettingsModal,
            PopoverKind::ConnectAgentModal,
            PopoverKind::WorkflowsModal,
            PopoverKind::CommandPalette,
            PopoverKind::TrayPopover,
            PopoverKind::IndicatorParamsPopover("ema".to_owned()),
            PopoverKind::IndicatorParamsPopover("rsi".to_owned()),
            PopoverKind::ProviderSignInMenu("claude-code".to_owned()),
            PopoverKind::ProviderSignInMenu("codex".to_owned()),
            PopoverKind::UpdatePopover,
            PopoverKind::GoToDateModal,
            PopoverKind::TimezoneMenu,
            PopoverKind::PriceAxisActionMenu,
        ];

        let mut keys = BTreeSet::new();
        for kind in &samples {
            let key = popover_anim_key(kind);
            assert!(keys.insert(key), "duplicate popover_anim_key for {kind:?}");
            // Deterministic across repeated calls
            assert_eq!(key, popover_anim_key(kind));
        }
        assert_eq!(keys.len(), samples.len());
    }

    #[test]
    fn breathing_pulse_starts_solid_for_reduce_motion_and_bounds_cleanly() {
        assert!((breathing_pulse(0.0, 0.45) - 1.0).abs() < 1e-6);
        assert!((breathing_pulse(0.5, 0.45) - 0.45).abs() < 1e-6);
        assert!((breathing_pulse(1.0, 0.45) - 1.0).abs() < 1e-6);
        assert!((breathing_pulse(f32::NAN, 0.45) - 1.0).abs() < 1e-6);
        let scaled = scale_shadows(&surface_shadow_lg(true), 0.5);
        assert_eq!(scaled.len(), 3);
        assert!(scale_shadows(&surface_shadow_lg(true), 0.0).is_empty());
    }
}
