//! Crisp pure-Rust monochrome vector icons rendered directly via GPUI `PathBuilder`.
//!
//! Zero colored OS emojis, zero missing Unicode glyphs, razor-sharp at any DPI scale.

use galer_theme::{Rgba8, ThemePalette};
use galer_types::ColorScheme;
use gpui::{
    AnyElement, Bounds, Image, ImageFormat, IntoElement, ObjectFit, PathBuilder, Pixels, Rgba,
    Window, canvas, img, point, prelude::*, px, svg,
};
use std::sync::{Arc, OnceLock};

const GALER_LOGO_SVG: &[u8] = include_bytes!("../assets/galer-logo.svg");
const ANTIGRAVITY_LOGO_PNG: &[u8] = include_bytes!("../assets/providers/antigravity.png");
const GEMINI_LOGO_PNG: &[u8] = include_bytes!("../assets/providers/gemini.png");
const CLAUDE_LOGO_SVG: &[u8] = include_bytes!("../assets/providers/claude.svg");
const CODEX_LOGO_SVG: &[u8] = include_bytes!("../assets/providers/codex.svg");
const OPENCODE_DARK_LOGO_SVG: &[u8] = include_bytes!("../assets/providers/opencode-dark.svg");
const OPENCODE_LIGHT_LOGO_SVG: &[u8] = include_bytes!("../assets/providers/opencode-light.svg");
const ACP_REGISTRY_LOGO_SVG: &[u8] = include_bytes!("../assets/providers/acp-registry.svg");

fn cached_provider_image(
    slot: &OnceLock<Arc<Image>>,
    format: ImageFormat,
    bytes: &'static [u8],
) -> Arc<Image> {
    Arc::clone(slot.get_or_init(|| Arc::new(Image::from_bytes(format, bytes.to_vec()))))
}

fn rgba_from_u8(c: Rgba8) -> Rgba {
    Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: f32::from(c.a) / 255.0,
    }
}

/// Renders the minimalist geometric GALER brand emblem (open routing `G` + execution node)
/// directly from `assets/galer-logo.svg` in `color` at `size_px × size_px`.
pub fn galer_logo(size_px: f32, color: Rgba) -> AnyElement {
    svg()
        .data(GALER_LOGO_SVG)
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
        .into_any_element()
}

/// Renders the official provider brand logo (extracted directly from T3 Code's brand assets)
/// at `size_px × size_px`, adapting cleanly to Dark and Light themes.
pub fn provider_logo(provider_id: &str, size_px: f32, pal: ThemePalette) -> AnyElement {
    static AGY_IMG: OnceLock<Arc<Image>> = OnceLock::new();
    static GEMINI_IMG: OnceLock<Arc<Image>> = OnceLock::new();
    static OPENCODE_DARK_IMG: OnceLock<Arc<Image>> = OnceLock::new();
    static OPENCODE_LIGHT_IMG: OnceLock<Arc<Image>> = OnceLock::new();

    let family = galer_acp::provider_driver_family(provider_id);
    let lower = provider_id.to_ascii_lowercase();
    let is_dark = pal.scheme == ColorScheme::Dark;

    if family == "antigravity" || lower.contains("antigravity") {
        let image = cached_provider_image(&AGY_IMG, ImageFormat::Png, ANTIGRAVITY_LOGO_PNG);
        return img(image)
            .w(px(size_px))
            .h(px(size_px))
            .object_fit(ObjectFit::Contain)
            .flex_shrink_0()
            .into_any_element();
    }
    if family == "claude-code" || lower.contains("claude") {
        return svg()
            .data(CLAUDE_LOGO_SVG)
            .size(px(size_px))
            .text_color(rgba_from_u8(Rgba8::from_hex(0xD97757)))
            .flex_shrink_0()
            .into_any_element();
    }
    if family == "codex" || lower.contains("codex") || lower.contains("openai") {
        return svg()
            .data(CODEX_LOGO_SVG)
            .size(px(size_px))
            .text_color(rgba_from_u8(pal.fg_bright))
            .flex_shrink_0()
            .into_any_element();
    }
    if family == "gemini-cli" || lower.contains("gemini") {
        let image = cached_provider_image(&GEMINI_IMG, ImageFormat::Png, GEMINI_LOGO_PNG);
        return img(image)
            .w(px(size_px))
            .h(px(size_px))
            .object_fit(ObjectFit::Contain)
            .flex_shrink_0()
            .into_any_element();
    }
    if family == "opencode" || lower.contains("opencode") {
        let image = if is_dark {
            cached_provider_image(&OPENCODE_DARK_IMG, ImageFormat::Svg, OPENCODE_DARK_LOGO_SVG)
        } else {
            cached_provider_image(&OPENCODE_LIGHT_IMG, ImageFormat::Svg, OPENCODE_LIGHT_LOGO_SVG)
        };
        return img(image)
            .w(px(size_px))
            .h(px(size_px))
            .object_fit(ObjectFit::Contain)
            .flex_shrink_0()
            .into_any_element();
    }

    svg()
        .data(ACP_REGISTRY_LOGO_SVG)
        .w(px(size_px * 1.15))
        .h(px(size_px))
        .text_color(rgba_from_u8(pal.fg_bright))
        .flex_shrink_0()
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    // Brand & Header
    Sparkle,
    Sun,
    Moon,
    Close,
    ChevronDown,
    // Chart Topbar
    Search,
    PlusCircle,
    Candles,
    LayoutGrid,
    Indicators,
    Bookmark,
    Replay,
    Undo,
    Redo,
    Monitor,
    // Left Drawing Rail (all 26 drawing tools + rail controls, 100% distinct vector icons)
    Cursor,
    Trendline,
    HLine,
    Ray,
    ExtendedLine,
    VLine,
    HRay,
    CrossLine,
    ParallelChannel,
    Fib,
    FibExtension,
    Fvg,
    OrderBlock,
    ShortPosition,
    DatePriceRange,
    AnchoredVwap,
    Brush,
    Rect,
    Ellipse,
    Triangle,
    Arrow,
    Text,
    Callout,
    PriceLabel,
    Flag,
    Measure,
    Eraser,
    Magnet,
    Stay,
    Star,
    CollapseLeft,
    ExpandRight,
    // Order Book & Far-Right Rail
    Camera,
    Watchlist,
    Bell,
    OrderPanel,
    OrderBook,
    Journal,
    Code,
    Layers,
    DataWindow,
    Tables,
    BottomDrawer,
    Settings,
    Sliders,
    InfoCircle,
    // Bottom Bar & Extra Controls
    Agents,
    Eye,
    EyeOff,
    Trash,
    Lock,
    SyncArrows,
    CaptureFrame,
    Play,
    Pause,
    StepForward,
    Check,
    Copy,
    MoreDots,
    Fullscreen,
    LongShort,
    Patterns,
    Workflow,
    Shield,
    ShieldOff,
    PenLine,
    ChevronUp,
    StarFilled,
    Bolt,
}

/// Maps every drawing tool ID from `galer_drawings::catalog()` to its own unique,
/// unmistakable monochrome vector [`IconKind`] (zero duplicate icons across all 26 tools).
pub fn drawing_tool_icon(tool_id: &str) -> IconKind {
    match tool_id {
        // Lines (8)
        "trendline" => IconKind::Trendline,
        "hline" => IconKind::HLine,
        "ray" => IconKind::Ray,
        "extended-line" => IconKind::ExtendedLine,
        "vline" => IconKind::VLine,
        "hray" => IconKind::HRay,
        "cross-line" => IconKind::CrossLine,
        "channel" => IconKind::ParallelChannel,
        // Fibonacci & Price Action (4)
        "fib-retracement" => IconKind::Fib,
        "fib-extension" => IconKind::FibExtension,
        "fvg" => IconKind::Fvg,
        "order-block" => IconKind::OrderBlock,
        // Patterns (1)
        "xabcd" => IconKind::Patterns,
        // Measurements & Positions (4)
        "long-position" => IconKind::LongShort,
        "short-position" => IconKind::ShortPosition,
        "date-price-range" => IconKind::DatePriceRange,
        "anchored-vwap" => IconKind::AnchoredVwap,
        // Shapes & Brushes (5)
        "rect" => IconKind::Rect,
        "ellipse" => IconKind::Ellipse,
        "triangle" => IconKind::Triangle,
        "brush" => IconKind::Brush,
        "arrow" => IconKind::Arrow,
        // Text & Annotations (3)
        "text" => IconKind::Text,
        "callout" => IconKind::Callout,
        "price-label" => IconKind::PriceLabel,
        // Icons / Markers (1)
        "flag" => IconKind::Flag,
        _ => IconKind::Trendline,
    }
}

/// Renders a crisp monochrome vector icon of `size_px × size_px` in `color`.
pub fn icon(kind: IconKind, size_px: f32, color: Rgba) -> impl IntoElement + use<> {
    canvas(
        move |bounds, _window, _cx| bounds,
        move |bounds: Bounds<Pixels>, _prepaint, window: &mut Window, _cx| {
            paint_icon(kind, bounds, color, window);
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

#[derive(Clone, Copy)]
struct IconCtx {
    bx: f32,
    by: f32,
    s: f32,
    w: f32,
    color: Rgba,
}

impl IconCtx {
    fn pt(self, nx: f32, ny: f32) -> gpui::Point<Pixels> {
        point(px(self.bx + nx * self.s), px(self.by + ny * self.s))
    }

    fn stroke_w(self, width: f32, segments: &[&[(f32, f32)]], window: &mut Window) {
        let mut b = PathBuilder::stroke(px(width));
        for seg in segments {
            if let Some((x0, y0)) = seg.first() {
                b.move_to(self.pt(*x0, *y0));
                for (x, y) in seg.iter().skip(1) {
                    b.line_to(self.pt(*x, *y));
                }
            }
        }
        if let Ok(path) = b.build() {
            window.paint_path(path, self.color);
        }
    }

    fn stroke(self, segments: &[&[(f32, f32)]], window: &mut Window) {
        self.stroke_w(self.w, segments, window);
    }

    fn fill_poly(self, pts: &[(f32, f32)], window: &mut Window) {
        let mut b = PathBuilder::fill();
        if let Some((x0, y0)) = pts.first() {
            b.move_to(self.pt(*x0, *y0));
            for (x, y) in pts.iter().skip(1) {
                b.line_to(self.pt(*x, *y));
            }
            b.close();
        }
        if let Ok(path) = b.build() {
            window.paint_path(path, self.color);
        }
    }

    fn rect(self, x: f32, y: f32, w: f32, h: f32, window: &mut Window) {
        self.stroke(&[&[(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]], window);
    }

    fn circle(self, cx: f32, cy: f32, r: f32, window: &mut Window) {
        let mut pts = Vec::with_capacity(17);
        for i in 0..=16 {
            let a = (i as f32) * std::f32::consts::TAU / 16.0;
            pts.push((cx + r * a.cos(), cy + r * a.sin()));
        }
        self.stroke(&[&pts], window);
    }
}

fn paint_icon(kind: IconKind, bounds: Bounds<Pixels>, color: Rgba, window: &mut Window) {
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let s = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    let w = (s * 0.085).clamp(1.15, 1.75);
    let c = IconCtx { bx, by, s, w, color };

    match kind {
        IconKind::Sparkle => {
            c.fill_poly(
                &[
                    (0.50, 0.10),
                    (0.59, 0.41),
                    (0.90, 0.50),
                    (0.59, 0.59),
                    (0.50, 0.90),
                    (0.41, 0.59),
                    (0.10, 0.50),
                    (0.41, 0.41),
                ],
                window,
            );
        }
        IconKind::Sun => {
            c.circle(0.50, 0.50, 0.20, window);
            c.stroke(
                &[
                    &[(0.50, 0.10), (0.50, 0.20)],
                    &[(0.50, 0.80), (0.50, 0.90)],
                    &[(0.10, 0.50), (0.20, 0.50)],
                    &[(0.80, 0.50), (0.90, 0.50)],
                    &[(0.22, 0.22), (0.29, 0.29)],
                    &[(0.71, 0.71), (0.78, 0.78)],
                    &[(0.78, 0.22), (0.71, 0.29)],
                    &[(0.29, 0.71), (0.22, 0.78)],
                ],
                window,
            );
        }
        IconKind::Moon => {
            c.stroke(
                &[&[
                    (0.68, 0.18),
                    (0.48, 0.20),
                    (0.32, 0.34),
                    (0.28, 0.54),
                    (0.38, 0.74),
                    (0.58, 0.82),
                    (0.78, 0.74),
                    (0.62, 0.68),
                    (0.54, 0.52),
                    (0.58, 0.32),
                    (0.68, 0.18),
                ]],
                window,
            );
        }
        IconKind::Close => {
            c.stroke(&[&[(0.25, 0.25), (0.75, 0.75)], &[(0.75, 0.25), (0.25, 0.75)]], window);
        }
        IconKind::ChevronDown => {
            c.stroke(&[&[(0.25, 0.38), (0.50, 0.64), (0.75, 0.38)]], window);
        }
        IconKind::Search => {
            c.circle(0.44, 0.44, 0.26, window);
            c.stroke(&[&[(0.64, 0.64), (0.86, 0.86)]], window);
        }
        IconKind::PlusCircle => {
            c.circle(0.50, 0.50, 0.36, window);
            c.stroke(&[&[(0.34, 0.50), (0.66, 0.50)], &[(0.50, 0.34), (0.50, 0.66)]], window);
        }
        IconKind::Candles => {
            c.stroke(
                &[
                    &[(0.32, 0.14), (0.32, 0.30)],
                    &[(0.32, 0.68), (0.32, 0.86)],
                    &[(0.68, 0.18), (0.68, 0.36)],
                    &[(0.68, 0.74), (0.68, 0.88)],
                ],
                window,
            );
            c.rect(0.22, 0.30, 0.20, 0.38, window);
            c.rect(0.58, 0.36, 0.20, 0.38, window);
        }
        IconKind::LayoutGrid => c.rect(0.16, 0.18, 0.68, 0.64, window),
        IconKind::Indicators => {
            c.stroke(&[&[(0.12, 0.70), (0.36, 0.36), (0.56, 0.58), (0.86, 0.22)]], window);
        }
        IconKind::Bookmark => {
            c.stroke(
                &[&[
                    (0.26, 0.16),
                    (0.74, 0.16),
                    (0.74, 0.84),
                    (0.50, 0.66),
                    (0.26, 0.84),
                    (0.26, 0.16),
                ]],
                window,
            );
        }
        IconKind::Replay => {
            c.stroke(
                &[
                    &[(0.48, 0.24), (0.20, 0.50), (0.48, 0.76), (0.48, 0.24)],
                    &[(0.82, 0.24), (0.54, 0.50), (0.82, 0.76), (0.82, 0.24)],
                ],
                window,
            );
        }
        IconKind::Undo => {
            c.stroke(
                &[
                    &[(0.34, 0.24), (0.16, 0.40), (0.34, 0.56)],
                    &[(0.18, 0.40), (0.64, 0.40), (0.80, 0.50), (0.80, 0.68), (0.64, 0.78), (0.36, 0.78)],
                ],
                window,
            );
        }
        IconKind::Redo => {
            c.stroke(
                &[
                    &[(0.66, 0.24), (0.84, 0.40), (0.66, 0.56)],
                    &[(0.82, 0.40), (0.36, 0.40), (0.20, 0.50), (0.20, 0.68), (0.36, 0.78), (0.64, 0.78)],
                ],
                window,
            );
        }
        IconKind::Monitor => {
            c.rect(0.14, 0.18, 0.72, 0.48, window);
            c.stroke(&[&[(0.50, 0.66), (0.50, 0.82)], &[(0.32, 0.82), (0.68, 0.82)]], window);
        }
        IconKind::Cursor => {
            c.fill_poly(&[(0.22, 0.16), (0.82, 0.48), (0.54, 0.56), (0.44, 0.84)], window);
        }
        IconKind::Trendline => {
            c.stroke(&[&[(0.20, 0.80), (0.80, 0.20)]], window);
            c.circle(0.20, 0.80, 0.08, window);
            c.circle(0.80, 0.20, 0.08, window);
        }
        IconKind::HLine => {
            c.stroke(&[&[(0.12, 0.50), (0.42, 0.50)], &[(0.58, 0.50), (0.88, 0.50)]], window);
            c.circle(0.50, 0.50, 0.08, window);
        }
        IconKind::Ray => {
            c.stroke(
                &[
                    &[(0.22, 0.78), (0.82, 0.18)],
                    &[(0.62, 0.18), (0.82, 0.18), (0.82, 0.38)],
                ],
                window,
            );
            c.circle(0.22, 0.78, 0.08, window);
        }
        IconKind::ExtendedLine => {
            c.stroke(&[&[(0.12, 0.88), (0.88, 0.12)]], window);
            c.circle(0.36, 0.64, 0.075, window);
            c.circle(0.64, 0.36, 0.075, window);
        }
        IconKind::VLine => {
            c.stroke(&[&[(0.50, 0.12), (0.50, 0.42)], &[(0.50, 0.58), (0.50, 0.88)]], window);
            c.circle(0.50, 0.50, 0.08, window);
        }
        IconKind::HRay => {
            c.stroke(
                &[
                    &[(0.22, 0.50), (0.84, 0.50)],
                    &[(0.70, 0.36), (0.84, 0.50), (0.70, 0.64)],
                ],
                window,
            );
            c.circle(0.22, 0.50, 0.08, window);
        }
        IconKind::CrossLine => {
            c.stroke(
                &[
                    &[(0.14, 0.50), (0.42, 0.50)],
                    &[(0.58, 0.50), (0.86, 0.50)],
                    &[(0.50, 0.14), (0.50, 0.42)],
                    &[(0.50, 0.58), (0.50, 0.86)],
                ],
                window,
            );
            c.circle(0.50, 0.50, 0.08, window);
        }
        IconKind::ParallelChannel => {
            c.stroke(
                &[
                    &[(0.16, 0.62), (0.70, 0.18)],
                    &[(0.30, 0.82), (0.84, 0.38)],
                ],
                window,
            );
            c.circle(0.16, 0.62, 0.065, window);
            c.circle(0.70, 0.18, 0.065, window);
            c.circle(0.57, 0.60, 0.065, window);
        }
        IconKind::Fib => {
            c.stroke(
                &[
                    &[(0.16, 0.22), (0.84, 0.22)],
                    &[(0.16, 0.41), (0.84, 0.41)],
                    &[(0.16, 0.60), (0.84, 0.60)],
                    &[(0.16, 0.79), (0.84, 0.79)],
                ],
                window,
            );
            c.circle(0.24, 0.79, 0.06, window);
            c.circle(0.76, 0.22, 0.06, window);
        }
        IconKind::FibExtension => {
            c.stroke(
                &[
                    &[(0.14, 0.76), (0.38, 0.28), (0.54, 0.56)],
                    &[(0.54, 0.22), (0.88, 0.22)],
                    &[(0.54, 0.40), (0.88, 0.40)],
                    &[(0.54, 0.58), (0.88, 0.58)],
                ],
                window,
            );
        }
        IconKind::Fvg => {
            c.rect(0.14, 0.18, 0.16, 0.24, window);
            c.rect(0.14, 0.62, 0.16, 0.22, window);
            c.rect(0.36, 0.36, 0.50, 0.28, window);
            c.stroke(&[&[(0.42, 0.50), (0.80, 0.50)]], window);
        }
        IconKind::OrderBlock => {
            c.rect(0.14, 0.46, 0.20, 0.36, window);
            c.stroke(
                &[
                    &[(0.24, 0.32), (0.24, 0.46)],
                    &[(0.34, 0.46), (0.86, 0.46)],
                    &[(0.34, 0.82), (0.86, 0.82)],
                    &[(0.44, 0.64), (0.78, 0.64)],
                ],
                window,
            );
        }
        IconKind::ShortPosition => {
            // Short projection: compact stop zone above entry, tall downward target arrow below
            c.rect(0.20, 0.16, 0.60, 0.22, window);
            c.stroke(
                &[
                    &[(0.12, 0.38), (0.88, 0.38)],
                    &[(0.50, 0.44), (0.50, 0.84)],
                    &[(0.34, 0.68), (0.50, 0.84), (0.66, 0.68)],
                ],
                window,
            );
            c.circle(0.20, 0.38, 0.065, window);
        }
        IconKind::DatePriceRange => {
            c.rect(0.18, 0.18, 0.64, 0.64, window);
            c.stroke(
                &[
                    &[(0.50, 0.26), (0.50, 0.74)],
                    &[(0.40, 0.36), (0.50, 0.26), (0.60, 0.36)],
                    &[(0.26, 0.50), (0.74, 0.50)],
                    &[(0.64, 0.40), (0.74, 0.50), (0.64, 0.60)],
                ],
                window,
            );
        }
        IconKind::AnchoredVwap => {
            c.circle(0.20, 0.74, 0.08, window);
            c.stroke(
                &[&[(0.26, 0.70), (0.44, 0.58), (0.64, 0.46), (0.86, 0.24)]],
                window,
            );
            c.stroke(&[&[(0.20, 0.20), (0.20, 0.64)]], window);
        }
        IconKind::Brush => {
            // Angled artist paintbrush + flowing stroke (unmistakably distinct from Patterns M)
            c.stroke(
                &[
                    &[(0.76, 0.16), (0.42, 0.52), (0.50, 0.60), (0.84, 0.24), (0.76, 0.16)],
                    &[
                        (0.42, 0.52),
                        (0.30, 0.60),
                        (0.22, 0.74),
                        (0.16, 0.84),
                        (0.32, 0.80),
                        (0.46, 0.72),
                        (0.50, 0.60),
                    ],
                ],
                window,
            );
        }
        IconKind::Rect => {
            // Clean hollow shape rectangle with 4 subtle corner handles (zero middle bar!)
            c.rect(0.18, 0.24, 0.64, 0.52, window);
            c.circle(0.18, 0.24, 0.06, window);
            c.circle(0.82, 0.76, 0.06, window);
        }
        IconKind::Ellipse => {
            c.circle(0.50, 0.50, 0.32, window);
            c.circle(0.18, 0.50, 0.06, window);
            c.circle(0.82, 0.50, 0.06, window);
        }
        IconKind::Triangle => {
            c.stroke(
                &[&[(0.50, 0.18), (0.84, 0.80), (0.16, 0.80), (0.50, 0.18)]],
                window,
            );
            c.circle(0.50, 0.18, 0.06, window);
            c.circle(0.16, 0.80, 0.06, window);
            c.circle(0.84, 0.80, 0.06, window);
        }
        IconKind::Arrow => {
            c.stroke(
                &[
                    &[(0.20, 0.80), (0.80, 0.20)],
                    &[(0.48, 0.20), (0.80, 0.20), (0.80, 0.52)],
                ],
                window,
            );
        }
        IconKind::Text => {
            c.stroke(
                &[
                    &[(0.22, 0.22), (0.78, 0.22)],
                    &[(0.50, 0.22), (0.50, 0.82)],
                    &[(0.38, 0.82), (0.62, 0.82)],
                ],
                window,
            );
        }
        IconKind::Callout => {
            c.stroke(
                &[
                    &[
                        (0.16, 0.20),
                        (0.84, 0.20),
                        (0.84, 0.64),
                        (0.46, 0.64),
                        (0.26, 0.84),
                        (0.30, 0.64),
                        (0.16, 0.64),
                        (0.16, 0.20),
                    ],
                    &[(0.30, 0.38), (0.70, 0.38)],
                    &[(0.30, 0.50), (0.58, 0.50)],
                ],
                window,
            );
        }
        IconKind::PriceLabel => {
            c.stroke(
                &[&[
                    (0.14, 0.50),
                    (0.34, 0.26),
                    (0.86, 0.26),
                    (0.86, 0.74),
                    (0.34, 0.74),
                    (0.14, 0.50),
                ]],
                window,
            );
            c.circle(0.42, 0.50, 0.07, window);
            c.stroke(&[&[(0.56, 0.50), (0.76, 0.50)]], window);
        }
        IconKind::Flag => {
            c.stroke(
                &[
                    &[(0.28, 0.16), (0.28, 0.86)],
                    &[(0.28, 0.20), (0.76, 0.20), (0.66, 0.36), (0.76, 0.52), (0.28, 0.52)],
                ],
                window,
            );
        }
        IconKind::Measure => {
            c.stroke(
                &[
                    &[(0.18, 0.62), (0.62, 0.18), (0.82, 0.38), (0.38, 0.82), (0.18, 0.62)],
                    &[(0.34, 0.46), (0.42, 0.54)],
                    &[(0.48, 0.32), (0.56, 0.40)],
                ],
                window,
            );
        }
        IconKind::Eraser => {
            c.stroke(
                &[
                    &[(0.20, 0.64), (0.54, 0.24), (0.84, 0.48), (0.56, 0.80), (0.30, 0.80), (0.20, 0.64)],
                    &[(0.44, 0.80), (0.84, 0.80)],
                ],
                window,
            );
        }
        IconKind::Magnet => {
            c.stroke(
                &[
                    &[(0.26, 0.20), (0.26, 0.58), (0.34, 0.76), (0.50, 0.82), (0.66, 0.76), (0.74, 0.58), (0.74, 0.20)],
                    &[(0.20, 0.32), (0.34, 0.32)],
                    &[(0.66, 0.32), (0.80, 0.32)],
                ],
                window,
            );
        }
        IconKind::Stay => {
            c.stroke(
                &[&[(0.20, 0.78), (0.64, 0.22), (0.78, 0.34), (0.34, 0.84), (0.20, 0.78)]],
                window,
            );
            c.circle(0.70, 0.72, 0.12, window);
        }
        IconKind::Star => {
            c.stroke(
                &[&[
                    (0.50, 0.14),
                    (0.61, 0.38),
                    (0.86, 0.40),
                    (0.66, 0.58),
                    (0.72, 0.84),
                    (0.50, 0.70),
                    (0.28, 0.84),
                    (0.34, 0.58),
                    (0.14, 0.40),
                    (0.39, 0.38),
                    (0.50, 0.14),
                ]],
                window,
            );
        }
        IconKind::CollapseLeft => {
            c.stroke(
                &[
                    &[(0.48, 0.26), (0.24, 0.50), (0.48, 0.74)],
                    &[(0.76, 0.26), (0.52, 0.50), (0.76, 0.74)],
                ],
                window,
            );
        }
        IconKind::ExpandRight => {
            c.stroke(
                &[
                    &[(0.24, 0.26), (0.48, 0.50), (0.24, 0.74)],
                    &[(0.52, 0.26), (0.76, 0.50), (0.52, 0.74)],
                ],
                window,
            );
        }
        IconKind::Camera => {
            c.rect(0.14, 0.28, 0.72, 0.52, window);
            c.stroke(&[&[(0.34, 0.28), (0.40, 0.18), (0.60, 0.18), (0.66, 0.28)]], window);
            c.circle(0.50, 0.54, 0.14, window);
        }
        IconKind::Watchlist => {
            c.stroke(
                &[
                    &[(0.18, 0.28), (0.24, 0.28)],
                    &[(0.34, 0.28), (0.84, 0.28)],
                    &[(0.18, 0.50), (0.24, 0.50)],
                    &[(0.34, 0.50), (0.84, 0.50)],
                    &[(0.18, 0.72), (0.24, 0.72)],
                    &[(0.34, 0.72), (0.84, 0.72)],
                ],
                window,
            );
        }
        IconKind::Bell => {
            c.stroke(
                &[
                    &[(0.22, 0.70), (0.78, 0.70)],
                    &[(0.26, 0.70), (0.30, 0.42), (0.38, 0.24), (0.50, 0.20), (0.62, 0.24), (0.70, 0.42), (0.74, 0.70)],
                    &[(0.42, 0.78), (0.50, 0.84), (0.58, 0.78)],
                ],
                window,
            );
        }
        IconKind::OrderPanel => {
            c.rect(0.20, 0.16, 0.60, 0.68, window);
            c.stroke(
                &[
                    &[(0.32, 0.36), (0.68, 0.36)],
                    &[(0.32, 0.52), (0.56, 0.52)],
                    &[(0.32, 0.68), (0.64, 0.68)],
                ],
                window,
            );
        }
        IconKind::OrderBook => {
            c.stroke_w(
                w * 1.15,
                &[
                    &[(0.18, 0.24), (0.82, 0.24)],
                    &[(0.18, 0.42), (0.66, 0.42)],
                    &[(0.18, 0.60), (0.76, 0.60)],
                    &[(0.18, 0.78), (0.54, 0.78)],
                ],
                window,
            );
        }
        IconKind::Journal => {
            c.rect(0.22, 0.16, 0.56, 0.68, window);
            c.stroke(
                &[
                    &[(0.34, 0.16), (0.34, 0.84)],
                    &[(0.44, 0.36), (0.66, 0.36)],
                    &[(0.44, 0.52), (0.66, 0.52)],
                ],
                window,
            );
        }
        IconKind::Code => {
            c.stroke(
                &[
                    &[(0.40, 0.26), (0.16, 0.50), (0.40, 0.74)],
                    &[(0.60, 0.26), (0.84, 0.50), (0.60, 0.74)],
                ],
                window,
            );
        }
        IconKind::Layers => {
            c.stroke(
                &[
                    &[(0.50, 0.16), (0.84, 0.36), (0.50, 0.56), (0.16, 0.36), (0.50, 0.16)],
                    &[(0.16, 0.54), (0.50, 0.74), (0.84, 0.54)],
                    &[(0.16, 0.68), (0.50, 0.86), (0.84, 0.68)],
                ],
                window,
            );
        }
        IconKind::DataWindow => {
            c.stroke(
                &[
                    &[(0.18, 0.20), (0.18, 0.56), (0.32, 0.44), (0.46, 0.56), (0.18, 0.20)],
                    &[(0.54, 0.34), (0.84, 0.34)],
                    &[(0.54, 0.54), (0.84, 0.54)],
                    &[(0.34, 0.74), (0.84, 0.74)],
                ],
                window,
            );
        }
        IconKind::Tables => {
            c.rect(0.16, 0.20, 0.68, 0.60, window);
            c.stroke(
                &[
                    &[(0.16, 0.40), (0.84, 0.40)],
                    &[(0.16, 0.60), (0.84, 0.60)],
                    &[(0.44, 0.20), (0.44, 0.80)],
                ],
                window,
            );
        }
        IconKind::BottomDrawer => {
            c.rect(0.16, 0.20, 0.68, 0.60, window);
            c.stroke(&[&[(0.16, 0.58), (0.84, 0.58)]], window);
        }
        IconKind::Settings => {
            c.circle(0.50, 0.50, 0.16, window);
            c.circle(0.50, 0.50, 0.34, window);
        }
        IconKind::Sliders => {
            c.stroke(
                &[
                    &[(0.16, 0.32), (0.84, 0.32)],
                    &[(0.16, 0.68), (0.84, 0.68)],
                    &[(0.36, 0.22), (0.36, 0.42)],
                    &[(0.64, 0.58), (0.64, 0.78)],
                ],
                window,
            );
        }
        IconKind::InfoCircle => {
            c.circle(0.50, 0.50, 0.36, window);
            c.stroke(&[&[(0.50, 0.32), (0.50, 0.36)], &[(0.50, 0.46), (0.50, 0.70)]], window);
        }
        IconKind::Agents => {
            c.stroke(
                &[
                    &[(0.34, 0.16), (0.34, 0.36)],
                    &[(0.66, 0.16), (0.66, 0.36)],
                    &[(0.22, 0.36), (0.78, 0.36), (0.74, 0.58), (0.50, 0.72), (0.26, 0.58), (0.22, 0.36)],
                    &[(0.50, 0.72), (0.50, 0.88)],
                ],
                window,
            );
        }
        IconKind::Eye => {
            c.stroke(
                &[
                    &[(0.12, 0.50), (0.32, 0.28), (0.68, 0.28), (0.88, 0.50), (0.68, 0.72), (0.32, 0.72), (0.12, 0.50)],
                ],
                window,
            );
            c.circle(0.50, 0.50, 0.14, window);
        }
        IconKind::EyeOff => {
            c.stroke(
                &[
                    &[(0.12, 0.50), (0.32, 0.28), (0.68, 0.28), (0.88, 0.50)],
                    &[(0.18, 0.82), (0.82, 0.18)],
                ],
                window,
            );
        }
        IconKind::Trash => {
            c.stroke(
                &[
                    &[(0.20, 0.28), (0.80, 0.28)],
                    &[(0.38, 0.18), (0.62, 0.18)],
                    &[(0.28, 0.28), (0.32, 0.82), (0.68, 0.82), (0.72, 0.28)],
                    &[(0.44, 0.42), (0.44, 0.70)],
                    &[(0.56, 0.42), (0.56, 0.70)],
                ],
                window,
            );
        }
        IconKind::Lock => {
            c.rect(0.24, 0.46, 0.52, 0.38, window);
            c.stroke(&[&[(0.34, 0.46), (0.34, 0.28), (0.50, 0.20), (0.66, 0.28), (0.66, 0.46)]], window);
        }
        IconKind::SyncArrows => {
            c.stroke(
                &[
                    &[(0.22, 0.38), (0.50, 0.20), (0.78, 0.38)],
                    &[(0.78, 0.62), (0.50, 0.80), (0.22, 0.62)],
                    &[(0.66, 0.22), (0.78, 0.38), (0.62, 0.38)],
                    &[(0.34, 0.78), (0.22, 0.62), (0.38, 0.62)],
                ],
                window,
            );
        }
        IconKind::CaptureFrame => {
            c.stroke(
                &[
                    &[(0.16, 0.36), (0.16, 0.16), (0.36, 0.16)],
                    &[(0.64, 0.16), (0.84, 0.16), (0.84, 0.36)],
                    &[(0.84, 0.64), (0.84, 0.84), (0.64, 0.84)],
                    &[(0.36, 0.84), (0.16, 0.84), (0.16, 0.64)],
                ],
                window,
            );
            c.circle(0.50, 0.50, 0.12, window);
        }
        IconKind::Play => {
            c.fill_poly(&[(0.28, 0.20), (0.80, 0.50), (0.28, 0.80)], window);
        }
        IconKind::Pause => {
            c.stroke(&[&[(0.34, 0.20), (0.34, 0.80)], &[(0.66, 0.20), (0.66, 0.80)]], window);
        }
        IconKind::StepForward => {
            c.fill_poly(&[(0.22, 0.24), (0.62, 0.50), (0.22, 0.76)], window);
            c.stroke(&[&[(0.74, 0.24), (0.74, 0.76)]], window);
        }
        IconKind::Check => {
            c.stroke(&[&[(0.20, 0.52), (0.42, 0.74), (0.82, 0.28)]], window);
        }
        IconKind::Copy => {
            c.rect(0.34, 0.34, 0.48, 0.50, window);
            c.stroke(&[&[(0.66, 0.34), (0.66, 0.18), (0.18, 0.18), (0.18, 0.68), (0.34, 0.68)]], window);
        }
        IconKind::MoreDots => {
            c.circle(0.24, 0.50, 0.06, window);
            c.circle(0.50, 0.50, 0.06, window);
            c.circle(0.76, 0.50, 0.06, window);
        }
        IconKind::Fullscreen => {
            c.stroke(
                &[
                    &[(0.18, 0.38), (0.18, 0.18), (0.38, 0.18)],
                    &[(0.62, 0.18), (0.82, 0.18), (0.82, 0.38)],
                    &[(0.82, 0.62), (0.82, 0.82), (0.62, 0.82)],
                    &[(0.38, 0.82), (0.18, 0.82), (0.18, 0.62)],
                ],
                window,
            );
        }
        IconKind::LongShort => {
            // Long projection: upward target arrow above entry line + compact stop box below
            c.stroke(
                &[
                    &[(0.50, 0.56), (0.50, 0.16)],
                    &[(0.34, 0.32), (0.50, 0.16), (0.66, 0.32)],
                    &[(0.12, 0.62), (0.88, 0.62)],
                ],
                window,
            );
            c.rect(0.20, 0.62, 0.60, 0.22, window);
            c.circle(0.20, 0.62, 0.065, window);
        }
        IconKind::Patterns => {
            c.stroke(
                &[&[(0.14, 0.74), (0.34, 0.24), (0.52, 0.60), (0.70, 0.22), (0.86, 0.72)]],
                window,
            );
            c.circle(0.14, 0.74, 0.055, window);
            c.circle(0.34, 0.24, 0.055, window);
            c.circle(0.52, 0.60, 0.055, window);
            c.circle(0.70, 0.22, 0.055, window);
            c.circle(0.86, 0.72, 0.055, window);
        }
        IconKind::Workflow => {
            c.rect(0.14, 0.16, 0.24, 0.24, window);
            c.rect(0.62, 0.16, 0.24, 0.24, window);
            c.rect(0.62, 0.60, 0.24, 0.24, window);
            c.stroke(
                &[
                    &[(0.38, 0.28), (0.62, 0.28)],
                    &[(0.26, 0.40), (0.26, 0.72), (0.62, 0.72)],
                ],
                window,
            );
        }
        IconKind::Shield => {
            c.stroke(
                &[&[
                    (0.50, 0.14),
                    (0.82, 0.26),
                    (0.78, 0.56),
                    (0.50, 0.86),
                    (0.22, 0.56),
                    (0.18, 0.26),
                    (0.50, 0.14),
                ]],
                window,
            );
        }
        IconKind::ShieldOff => {
            c.stroke(
                &[
                    &[
                        (0.50, 0.14),
                        (0.82, 0.26),
                        (0.78, 0.56),
                        (0.50, 0.86),
                        (0.22, 0.56),
                        (0.18, 0.26),
                        (0.50, 0.14),
                    ],
                    &[(0.16, 0.16), (0.84, 0.84)],
                ],
                window,
            );
        }
        IconKind::PenLine => {
            c.stroke(
                &[
                    &[(0.20, 0.80), (0.32, 0.78), (0.80, 0.30), (0.70, 0.20), (0.22, 0.68), (0.20, 0.80)],
                    &[(0.52, 0.82), (0.84, 0.82)],
                ],
                window,
            );
        }
        IconKind::ChevronUp => {
            c.stroke(&[&[(0.24, 0.62), (0.50, 0.36), (0.76, 0.62)]], window);
        }
        IconKind::StarFilled => {
            c.fill_poly(
                &[
                    (0.50, 0.12),
                    (0.61, 0.36),
                    (0.88, 0.39),
                    (0.68, 0.57),
                    (0.73, 0.84),
                    (0.50, 0.71),
                    (0.27, 0.84),
                    (0.32, 0.57),
                    (0.12, 0.39),
                    (0.39, 0.36),
                ],
                window,
            );
        }
        IconKind::Bolt => {
            c.fill_poly(
                &[
                    (0.56, 0.12),
                    (0.24, 0.54),
                    (0.48, 0.54),
                    (0.42, 0.88),
                    (0.76, 0.44),
                    (0.52, 0.44),
                ],
                window,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::drawing_tool_icon;
    use std::collections::BTreeSet;

    #[test]
    fn all_26_drawing_tools_and_parent_groups_have_distinct_icons() {
        let catalog = galer_drawings::catalog();
        assert_eq!(catalog.len(), 26);
        let mut seen = BTreeSet::new();
        for spec in &catalog {
            let kind_dbg = format!("{:?}", drawing_tool_icon(&spec.id));
            assert!(
                seen.insert(kind_dbg.clone()),
                "duplicate IconKind `{kind_dbg}` for drawing tool `{}`",
                spec.id
            );
        }
        assert_eq!(seen.len(), 26);

        let parent_defaults = [
            "trendline",
            "fib-retracement",
            "xabcd",
            "long-position",
            "rect",
            "text",
            "flag",
        ];
        let parent_icons: BTreeSet<String> = parent_defaults
            .into_iter()
            .map(|id| format!("{:?}", drawing_tool_icon(id)))
            .collect();
        assert_eq!(parent_icons.len(), 7);
    }
}
