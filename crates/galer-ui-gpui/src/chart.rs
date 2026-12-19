//! GPU chart painting & TradingView Lightweight Charts-grade scale/tick/candle geometry.
//!
//! Clean-room pure-Rust implementation of financial charting algorithms inspired by
//! `tradingview/lightweight-charts` (Apache-2.0):
//! - `PriceTickSpanCalculator`: clean round 1/2/2.5/5 × 10^k price scale marks
//! - Weighted `TimeTickMarks`: priority-ranked Year/Month/Day/4h/Hour/30m labels
//! - `optimal_candlestick_width`: `atan`-damped body width with odd-parity symmetric wick alignment
//! - Split upper/lower wicks + pixel-snapped `round()` geometry + smooth GPU `PathBuilder` strokes
//! - All 12 `PriceStyle`s, compare overlays, all 26 `DrawingKind`s + live preview, measure ruler,
//!   capture-for-quant overlay, and exact normalized-space drawing hit-testing

use crate::state::{
    CanvasDrawing, CaptureRect, CompareOverlay, MeasureOverlay, PendingDrawing,
};
use galer_drawings::{ChartPoint, DrawingKind, DrawingStyle, LineStyle, position_levels};
use galer_liquidity::ConsolidatedDepth;
use galer_series::BarSeries;
use galer_theme::{Rgba8, ThemePalette};
use galer_types::{Bar, PriceStyle, SnapMode, Timeframe};
use galer_workspace::ChartSettings;
use gpui::{
    Bounds, Hsla, PathBuilder, Pixels, Point, SharedString, TextRun, Window, fill, font, point, px,
    rgba,
};
use std::collections::BTreeMap;

/// Shared fractional vertical layout constants so GPUI's price axis, horizontal gridlines,
/// live price pill, and crosshair price badge align to the single pixel at every window height.
pub const PLOT_TOP_FRAC: f32 = 0.035;
pub const PLOT_PRICE_FRAC: f32 = 0.775;
pub const PLOT_VOL_FRAC: f32 = 0.16;
pub const PLOT_RIGHT_MARGIN_FRAC: f32 = 0.09;

const FIB_RETRACEMENT_LEVELS: &[(f64, &str, u32)] = &[
    (0.0, "0%", 0x787B86),
    (0.236, "23.6%", 0xF23645),
    (0.382, "38.2%", 0xFF9800),
    (0.5, "50%", 0x4CAF50),
    (0.618, "61.8%", 0x089981),
    (0.786, "78.6%", 0x2962FF),
    (1.0, "100%", 0x787B86),
];

const FIB_EXTENSION_LEVELS: &[(f64, &str, u32)] = &[
    (0.0, "0%", 0x787B86),
    (0.236, "23.6%", 0xF23645),
    (0.382, "38.2%", 0xFF9800),
    (0.5, "50%", 0x4CAF50),
    (0.618, "61.8%", 0x089981),
    (0.786, "78.6%", 0x2962FF),
    (1.0, "100%", 0x787B86),
    (1.272, "127.2%", 0x9C27B0),
    (1.618, "161.8%", 0xE91E63),
];

pub fn to_gpui_rgba(c: Rgba8) -> gpui::Rgba {
    let packed = (u32::from(c.r) << 24)
        | (u32::from(c.g) << 16)
        | (u32::from(c.b) << 8)
        | u32::from(c.a);
    rgba(packed)
}

pub fn hex_color(hex: u32) -> gpui::Rgba {
    to_gpui_rgba(Rgba8::from_hex(hex))
}

pub fn hex_color_alpha(hex: u32, alpha: u8) -> gpui::Rgba {
    let c = Rgba8::from_hex(hex);
    to_gpui_rgba(Rgba8::rgba(c.r, c.g, c.b, alpha))
}

fn scale_alpha(alpha: u8, scale: f32) -> u8 {
    ((f32::from(alpha) * scale).round().clamp(0.0, 255.0)) as u8
}

/// Splits a market ticker into `(base, quote)` for Order Book column headers
/// (e.g. `BTCUSDT` -> `("BTC", "USDT")`, `NVDA` -> `("NVDA", "USD")`).
pub fn split_base_quote(symbol: &str) -> (String, String) {
    for quote in ["USDT", "USDC", "USD", "EUR", "BTC"] {
        if symbol.len() > quote.len()
            && let Some(base) = symbol.strip_suffix(quote)
        {
            return (base.to_owned(), quote.to_owned());
        }
    }
    (symbol.to_owned(), "USD".to_owned())
}

/// Clean-room port of TradingView Lightweight Charts `PriceTickSpanCalculator`:
/// chooses clean human-readable multiples (`1, 2, 2.5, 5 × 10^k`) so the price axis displays
/// round numbers (`98,000.00`, `96,000.00`, `148.00`, `1.0600`) instead of raw float divisions.
pub fn nice_price_tick_span(high: f64, low: f64, target_ticks: usize) -> f64 {
    let range = (high - low).abs();
    if range <= 1e-12 {
        return 1.0;
    }
    let min_movement = if high.abs() >= 10.0 { 0.01 } else { 0.0001 };
    let max_tick_span = (range / (target_ticks.max(2) as f64)) * 0.65;
    let integral_dividers = [2.0_f64, 2.5_f64, 2.0_f64];
    let fractional_dividers = [2.0_f64, 2.5_f64, 2.0_f64];
    let eps = 1e-12_f64;

    let mut span = 10.0_f64.powf(range.log10().ceil().max(0.0));
    let mut idx = 0_usize;
    loop {
        let c = integral_dividers
            .get(idx % integral_dividers.len())
            .copied()
            .unwrap_or(2.0);
        if span > min_movement + eps && span + eps >= max_tick_span * c && span + eps >= 1.0 {
            span /= c;
            idx = idx.saturating_add(1);
        } else {
            break;
        }
    }
    if span <= min_movement + eps {
        span = min_movement;
    }
    span = span.max(1.0);
    if (span - 1.0).abs() <= eps {
        let mut f_idx = 0_usize;
        loop {
            let c = fractional_dividers
                .get(f_idx % fractional_dividers.len())
                .copied()
                .unwrap_or(2.0);
            if span + eps >= max_tick_span * c && span > min_movement + eps {
                span /= c;
                f_idx = f_idx.saturating_add(1);
            } else {
                break;
            }
        }
    }
    span.max(min_movement)
}

/// Clean-room port of TradingView Lightweight Charts `optimalCandlestickWidth`:
/// smooth `atan`-damped body width curve with odd-parity lock so a `1px` wick sits
/// mathematically dead-center inside every candlestick body.
pub fn optimal_candlestick_width(bar_spacing: f32) -> f32 {
    let special_from = 2.5_f32;
    let special_to = 4.0_f32;
    let mut width = if (special_from..=special_to).contains(&bar_spacing) {
        3.0_f32
    } else {
        let coeff = 1.0
            - 0.2 * (bar_spacing.max(special_to) - special_to).atan() / std::f32::consts::FRAC_PI_2;
        let res = (bar_spacing * coeff).floor();
        res.min(bar_spacing.floor()).max(1.0)
    };
    width = width.clamp(1.0, 19.0);
    let w_int = width as i32;
    if w_int >= 2 && w_int % 2 == 0 {
        width = (w_int - 1) as f32;
    }
    width.max(1.0)
}

/// Snapshot data extracted for one GPUI chart cell canvas.
#[derive(Debug, Clone)]
pub struct CanvasPaintData {
    pub bars: Vec<Bar>,
    pub style: PriceStyle,
    pub timeframe: Timeframe,
    pub palette: ThemePalette,
    pub indicator_lines: Vec<(u32, Vec<Option<f64>>)>,
    pub drawing_prices: Vec<(u32, f64)>,
    pub drawings: Vec<CanvasDrawing>,
    pub pending_drawing: Option<PendingDrawing>,
    pub measure_overlay: Option<MeasureOverlay>,
    pub capture_rect: Option<CaptureRect>,
    pub compare_lines: Vec<CompareOverlay>,
    pub chart_settings: ChartSettings,
    pub y_scale_zoom: f64,
    pub depth: Option<ConsolidatedDepth>,
    pub show_depth: bool,
    /// Exact canvas-normalized cursor `(x_frac, y_frac)` in `[0.0, 1.0] × [0.0, 1.0]`.
    pub crosshair_norm: Option<(f32, f32)>,
    pub snap_mode: SnapMode,
}

/// One round human-readable price tick paired with its exact fractional Y `[0..1]`.
#[derive(Debug, Clone)]
pub struct PriceTick {
    pub label: String,
    pub y_frac: f32,
    pub major: bool,
}

/// One priority-weighted time mark paired with its exact bar X fraction `[0..1]`.
#[derive(Debug, Clone)]
pub struct TimeTick {
    pub bar_index: usize,
    pub label: String,
    pub x_frac: f32,
    pub is_major_date: bool,
}

/// Supported Y-axis price projection modes matching Vela / TradingView price scales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub enum PriceScaleMode {
    #[default]
    Linear,
    Logarithmic,
    Percent,
    IndexedTo100,
}

#[allow(dead_code)]
impl PriceScaleMode {
    pub const ALL: [Self; 4] = [
        Self::Linear,
        Self::Logarithmic,
        Self::Percent,
        Self::IndexedTo100,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Regular",
            Self::Logarithmic => "Logarithmic",
            Self::Percent => "Percent",
            Self::IndexedTo100 => "Indexed to 100",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Linear => "Auto",
            Self::Logarithmic => "Log",
            Self::Percent => "%",
            Self::IndexedTo100 => "100",
        }
    }
}

/// Kind of on-chart trade execution overlay line (open position, working order, or SL/TP bracket).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TradeOverlayKind {
    PositionEntry,
    StopLoss,
    TakeProfit,
    LimitOrder,
    StopOrder,
}

impl TradeOverlayKind {
    #[allow(dead_code)]
    pub const fn is_draggable(self) -> bool {
        !matches!(self, Self::PositionEntry)
    }
}

/// Interactive on-chart horizontal position / order / TP / SL overlay line.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct ChartTradeOverlayLine {
    pub id: String,
    pub kind: TradeOverlayKind,
    pub price: f64,
    pub qty: f64,
    pub side_buy: bool,
    pub label: String,
    pub pnl_text: Option<String>,
}

/// Horizontal reference line inside an independent stacked oscillator subpane (e.g. RSI 30/70, MACD 0).
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct SubpaneReferenceLine {
    pub value: f64,
    pub label: Option<String>,
    pub color_hex: u32,
    pub dashed: bool,
}

/// Descriptor for one independently scaled stacked oscillator subpane (RSI, MACD, ATR, Pine plots, etc.).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct SubpaneSpec {
    pub id: String,
    pub title: String,
    pub lines: Vec<OscillatorLine>,
    pub bounded_0_100: bool,
    pub reference_lines: Vec<SubpaneReferenceLine>,
    pub palette: ThemePalette,
}

#[allow(dead_code)]
impl SubpaneSpec {
    pub fn from_oscillator(
        id: impl Into<String>,
        title: impl Into<String>,
        lines: Vec<OscillatorLine>,
        bounded_0_100: bool,
        palette: ThemePalette,
    ) -> Self {
        let reference_lines = if bounded_0_100 {
            vec![
                SubpaneReferenceLine {
                    value: 70.0,
                    label: Some("70".to_owned()),
                    color_hex: 0x00F9_5F6B,
                    dashed: true,
                },
                SubpaneReferenceLine {
                    value: 30.0,
                    label: Some("30".to_owned()),
                    color_hex: 0x0022_AB94,
                    dashed: true,
                },
            ]
        } else {
            Vec::new()
        };
        Self {
            id: id.into(),
            title: title.into(),
            lines,
            bounded_0_100,
            reference_lines,
            palette,
        }
    }
}

/// TradingView OHLC crosshair & drawing anchor magnet snap mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub enum MagnetMode {
    #[default]
    Off,
    Weak,
    Strong,
}

#[allow(dead_code)]
impl MagnetMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Weak, Self::Strong];

    pub const fn cycle(self) -> Self {
        match self {
            Self::Off => Self::Weak,
            Self::Weak => Self::Strong,
            Self::Strong => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Weak => "Weak Magnet",
            Self::Strong => "Strong Magnet",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Weak => "Weak",
            Self::Strong => "Strong",
        }
    }

    pub const fn from_snap_mode(mode: SnapMode) -> Self {
        match mode {
            SnapMode::Off => Self::Off,
            SnapMode::Weak => Self::Weak,
            SnapMode::Strong => Self::Strong,
        }
    }

    pub const fn to_snap_mode(self) -> SnapMode {
        match self {
            Self::Off => SnapMode::Off,
            Self::Weak => SnapMode::Weak,
            Self::Strong => SnapMode::Strong,
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "weak" => Self::Weak,
            "strong" => Self::Strong,
            _ => Self::Off,
        }
    }
}

impl From<SnapMode> for MagnetMode {
    fn from(mode: SnapMode) -> Self {
        Self::from_snap_mode(mode)
    }
}

impl From<MagnetMode> for SnapMode {
    fn from(mode: MagnetMode) -> Self {
        mode.to_snap_mode()
    }
}

/// Snaps `raw_price` to the nearest O/H/L/C of `bar` according to TradingView [`MagnetMode`]:
/// - `Off`: returns `raw_price` unchanged.
/// - `Weak`: snaps when within 6% of the visible `y_span`.
/// - `Strong`: always snaps to the nearest OHLC price.
pub fn snap_price_to_ohlc(bar: &Bar, raw_price: f64, y_span: f64, mode: MagnetMode) -> f64 {
    if mode == MagnetMode::Off || !raw_price.is_finite() {
        return raw_price;
    }
    let candidates = [bar.open, bar.high, bar.low, bar.close];
    let nearest = candidates
        .into_iter()
        .filter(|c| c.is_finite())
        .min_by(|a, b| {
            (a - raw_price)
                .abs()
                .total_cmp(&(b - raw_price).abs())
        })
        .unwrap_or(raw_price);
    match mode {
        MagnetMode::Off => raw_price,
        MagnetMode::Strong => nearest,
        MagnetMode::Weak => {
            let span = y_span.abs();
            if span.is_finite() && span > 1e-12 && (nearest - raw_price).abs() <= span * 0.06 {
                nearest
            } else {
                raw_price
            }
        }
    }
}

/// TradingView Ruler Measure Box defined by visible bar indices and price anchors.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub struct MeasureBox {
    pub start_bar_idx: usize,
    pub end_bar_idx: usize,
    pub start_price: f64,
    pub end_price: f64,
}

/// Computed readout for a TradingView [`MeasureBox`] (`ΔPrice (Δ%)`, `N bars`, `Duration`, `Total Vol`).
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct MeasureBoxSummary {
    pub delta_price: f64,
    pub delta_pct: f64,
    pub bar_count: usize,
    pub duration_ms: i64,
    pub total_volume: f64,
    pub is_up: bool,
    pub line1: String,
    pub line2: String,
    pub text: String,
    pub x_frac: f32,
    pub y_frac: f32,
}

/// Shaded translucent cloud / envelope fill between two aligned indicator series
/// (Bollinger Bands, Ichimoku Senkou Span A/B Kumo, Keltner/Donchian/VWAP bands).
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct IndicatorCloud {
    pub upper: Vec<Option<f64>>,
    pub lower: Vec<Option<f64>>,
    pub bull_color_hex: u32,
    pub bear_color_hex: u32,
    pub alpha: u8,
}

/// Per-compare symbol `%` last-price tag positioned on the Y-axis.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct CompareAxisTag {
    pub label: String,
    pub pct_change: f64,
    pub formatted: String,
    pub y_frac: f32,
    pub color_hex: u32,
}

/// One horizontal price-level bucket in a Volume Profile Visible Range (VPVR) histogram.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct VpvrBin {
    pub price_low: f64,
    pub price_high: f64,
    pub up_volume: f64,
    pub down_volume: f64,
    pub is_poc: bool,
    pub in_value_area: bool,
}

#[allow(dead_code)]
impl VpvrBin {
    pub fn total_volume(&self) -> f64 {
        self.up_volume + self.down_volume
    }
}

/// Complete Volume Profile Visible Range (VPVR) distribution with POC and 70% Value Area (`VAL..=VAH`).
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct VpvrProfile {
    pub bins: Vec<VpvrBin>,
    pub poc_index: usize,
    pub vah_index: usize,
    pub val_index: usize,
    pub poc_price: f64,
    pub vah_price: f64,
    pub val_price: f64,
    pub max_bin_volume: f64,
    pub total_volume: f64,
}

/// Optional paint-time configuration for scale mode, manual Y-range, magnet snap, synced crosshair,
/// TradingView visual overlays (session breaks, H/L markers, Bid/Ask, VPVR, ruler measure box,
/// compare `%` overlays, indicator clouds), drawing selection handles, and trade overlay lines.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ChartPaintOptions {
    pub scale_mode: PriceScaleMode,
    pub selected_drawing_id: Option<String>,
    pub hovered_anchor: Option<(String, usize)>,
    pub pending_brush_points: Vec<ChartPoint>,
    pub pending_brush_color: u32,
    pub pending_multi_kind: Option<DrawingKind>,
    pub pending_multi_points: Vec<ChartPoint>,
    pub pending_multi_color: u32,
    pub drawing_styles: BTreeMap<String, DrawingStyle>,
    pub trade_overlays: Vec<ChartTradeOverlayLine>,
    /// Manual Y-axis `(min_price, max_price)` overriding Auto-Scale when `Some((lo, hi))` with `hi > lo`.
    pub manual_price_range: Option<(f64, f64)>,
    /// Multiplicative Y-scale zoom factor when `manual_price_range` is `None` (`1.0` = neutral).
    pub y_zoom_factor: f64,
    /// Additive vertical pan offset in price units when `manual_price_range` is `None` (`0.0` = neutral).
    pub y_pan_offset: f64,
    /// Optional OHLC crosshair magnet override (`None` falls back to `CanvasPaintData.snap_mode`).
    pub magnet_mode: Option<MagnetMode>,
    /// Synchronized vertical crosshair timestamp (epoch ms) from a sibling pane in multi-pane layouts.
    pub synced_crosshair_time_ms: Option<i64>,
    /// Draw subtle vertical dashed lines at session boundaries (UTC/timezone midnight, month, or year).
    pub show_session_breaks: bool,
    /// Draw `H <price>` / `L <price>` flags on the highest and lowest visible bars.
    pub show_high_low_markers: bool,
    /// Draw thin horizontal Bid and Ask reference lines (from `bid_ask` or L2 NBBO `depth`).
    pub show_bid_ask_lines: bool,
    /// Draw Volume Profile Visible Range (VPVR) histogram along the right edge with POC & 70% Value Area.
    pub show_vpvr: bool,
    /// Explicit `(bid, ask)` quote prices for Bid/Ask lines (falls back to `CanvasPaintData.depth` NBBO).
    pub bid_ask: Option<(f64, f64)>,
    /// Display timezone offset in minutes relative to UTC for X-axis ticks, crosshair, and session breaks.
    pub timezone_offset_mins: i32,
    /// Optional TradingView Ruler Measure Box (`ΔPrice`, `Δ%`, `N bars`, `Duration`, `Total Vol`).
    pub measure_box: Option<MeasureBox>,
    /// Additional compare overlays (combined with `CanvasPaintData.compare_lines`) triggering Same `%` Scale.
    pub compare_series: Vec<CompareOverlay>,
    /// Optional explicit baseline price for `PriceStyle::Baseline` (`None` = visible range midpoint).
    pub baseline_price: Option<f64>,
    /// Render price series as TradingView High-Low range bars when `true`.
    pub show_high_low_bars: bool,
    /// Shaded translucent clouds between aligned indicator lines (Bollinger Bands, Ichimoku Kumo, etc.).
    pub indicator_clouds: Vec<IndicatorCloud>,
}

impl Default for ChartPaintOptions {
    fn default() -> Self {
        Self {
            scale_mode: PriceScaleMode::Linear,
            selected_drawing_id: None,
            hovered_anchor: None,
            pending_brush_points: Vec::new(),
            pending_brush_color: 0,
            pending_multi_kind: None,
            pending_multi_points: Vec::new(),
            pending_multi_color: 0,
            drawing_styles: BTreeMap::new(),
            trade_overlays: Vec::new(),
            manual_price_range: None,
            y_zoom_factor: 1.0,
            y_pan_offset: 0.0,
            magnet_mode: None,
            synced_crosshair_time_ms: None,
            show_session_breaks: false,
            show_high_low_markers: false,
            show_bid_ask_lines: false,
            show_vpvr: false,
            bid_ask: None,
            timezone_offset_mins: 0,
            measure_box: None,
            compare_series: Vec::new(),
            baseline_price: None,
            show_high_low_bars: false,
            indicator_clouds: Vec::new(),
        }
    }
}

/// Anchor hit result returned by [`hit_test_anchor`] in normalized `[0, 1] × [0, 1]` canvas space.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct CanvasAnchorHit {
    pub drawing_id: String,
    pub anchor_index: usize,
    pub x_frac: f32,
    pub y_frac: f32,
}

/// Pure-data specification for an on-canvas drawing text/ratio/measurement label.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct DrawingLabelSpec {
    pub drawing_id: String,
    pub text: String,
    pub x_frac: f32,
    pub y_frac: f32,
    pub color_hex: u32,
}

/// Live crosshair tracking readout with exact canvas fractions `[0.0, 1.0]`.
#[derive(Debug, Clone)]
pub struct CrosshairReadout {
    pub x_frac: f32,
    pub y_frac: f32,
    pub price: f64,
    pub time_ms: i64,
    pub price_label: String,
    pub time_label: String,
    #[allow(dead_code)]
    pub bar_index: usize,
    pub bar: Bar,
}

/// Computed axis tick labels & crosshair readout shared identically by GPU painter and GPUI overlays.
#[derive(Debug, Clone)]
pub struct AxisSummary {
    pub min_p: f64,
    pub max_p: f64,
    pub price_ticks: Vec<PriceTick>,
    pub time_ticks: Vec<TimeTick>,
    #[allow(dead_code)]
    pub last_price: f64,
    pub last_bullish: bool,
    pub last_price_y_frac: f32,
    pub countdown: String,
    pub crosshair: Option<CrosshairReadout>,
    #[allow(dead_code)]
    pub effective_scale_mode: PriceScaleMode,
    #[allow(dead_code)]
    pub last_price_label: String,
    #[allow(dead_code)]
    pub compare_tags: Vec<CompareAxisTag>,
    #[allow(dead_code)]
    pub synced_crosshair_x_frac: Option<f32>,
}

/// Computed Measure Ruler badge text & normalized canvas position for GPUI text rendering.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MeasureBadge {
    pub text: String,
    pub x_frac: f32,
    pub y_frac: f32,
    pub is_up: bool,
}

/// Returns the reference anchor price (`0%` / `100.00`) for `Percent` and `IndexedTo100` scales.
pub fn price_scale_base(bars: &[Bar]) -> f64 {
    bars.first()
        .map(|b| if b.open.is_finite() && b.open > 1e-12 { b.open } else { b.close })
        .filter(|p| p.is_finite() && *p > 1e-12)
        .unwrap_or(1.0)
}

/// Converts a raw price into the active scale domain (`Linear`/`Log`: price, `Percent`: % change, `IndexedTo100`: index).
pub fn price_to_scale_value(price: f64, base_price: f64, mode: PriceScaleMode) -> f64 {
    let base = if base_price.is_finite() && base_price.abs() > 1e-12 {
        base_price
    } else {
        1.0
    };
    match mode {
        PriceScaleMode::Linear | PriceScaleMode::Logarithmic => price,
        PriceScaleMode::Percent => ((price - base) / base) * 100.0,
        PriceScaleMode::IndexedTo100 => (price / base) * 100.0,
    }
}

/// Inverse of [`price_to_scale_value`], converting a scale-domain value back to raw price.
pub fn scale_value_to_price(scale_val: f64, base_price: f64, mode: PriceScaleMode) -> f64 {
    let base = if base_price.is_finite() && base_price.abs() > 1e-12 {
        base_price
    } else {
        1.0
    };
    match mode {
        PriceScaleMode::Linear | PriceScaleMode::Logarithmic => scale_val,
        PriceScaleMode::Percent => base * (1.0 + scale_val / 100.0),
        PriceScaleMode::IndexedTo100 => base * (scale_val / 100.0),
    }
}

/// Formats a raw price according to the active [`PriceScaleMode`] for price-axis ticks & crosshair badges.
pub fn format_scale_price(price: f64, base_price: f64, mode: PriceScaleMode) -> String {
    match mode {
        PriceScaleMode::Linear | PriceScaleMode::Logarithmic => format_price(price),
        PriceScaleMode::Percent => {
            let pct = price_to_scale_value(price, base_price, mode);
            if pct.abs() < 0.005 {
                "0.00%".to_owned()
            } else {
                format!("{pct:+.2}%")
            }
        }
        PriceScaleMode::IndexedTo100 => {
            let idx = price_to_scale_value(price, base_price, mode);
            format!("{idx:.2}")
        }
    }
}

/// Projects a raw price into normalized canvas Y fraction `[0..1]` under any [`PriceScaleMode`].
pub fn project_price_to_y_frac(
    price: f64,
    min_p: f64,
    max_p: f64,
    invert_scale: bool,
    mode: PriceScaleMode,
) -> f32 {
    let norm = match mode {
        PriceScaleMode::Logarithmic => {
            let eps = 1e-9_f64;
            let lo = min_p.max(eps);
            let hi = max_p.max(lo * (1.0 + 1e-9));
            let p = price.max(eps);
            let span = (hi.ln() - lo.ln()).max(1e-12);
            (p.ln() - lo.ln()) / span
        }
        PriceScaleMode::Linear | PriceScaleMode::Percent | PriceScaleMode::IndexedTo100 => {
            let span = (max_p - min_p).max(1e-9);
            (price - min_p) / span
        }
    };
    let from_top = if invert_scale { norm } else { 1.0 - norm };
    PLOT_TOP_FRAC + (from_top as f32) * PLOT_PRICE_FRAC
}

/// Inverse of [`project_price_to_y_frac`], converting canvas Y fraction back to raw price.
pub fn unproject_y_frac_to_price(
    ry: f32,
    min_p: f64,
    max_p: f64,
    invert_scale: bool,
    mode: PriceScaleMode,
) -> f64 {
    let norm_from_top = (f64::from(ry) - f64::from(PLOT_TOP_FRAC)) / f64::from(PLOT_PRICE_FRAC);
    let norm_from_bottom = if invert_scale {
        norm_from_top
    } else {
        1.0 - norm_from_top
    };
    match mode {
        PriceScaleMode::Logarithmic => {
            let eps = 1e-9_f64;
            let lo = min_p.max(eps);
            let hi = max_p.max(lo * (1.0 + 1e-9));
            (lo.ln() + norm_from_bottom * (hi.ln() - lo.ln())).exp()
        }
        PriceScaleMode::Linear | PriceScaleMode::Percent | PriceScaleMode::IndexedTo100 => {
            min_p + norm_from_bottom * (max_p - min_p)
        }
    }
}

/// Single source of truth for the right-side future margin fraction given visible bar count and `right_margin_bars`.
pub fn effective_right_margin_frac(visible_bars: usize, right_margin_bars: u32) -> f32 {
    ((right_margin_bars as f32) / (visible_bars.max(20) as f32)).clamp(0.03, 0.28)
}

/// Maps a normalized canvas cursor X fraction `rx` into the exact visible bar index `0..visible_bars`,
/// accounting for the active right-margin fraction (`PLOT_RIGHT_MARGIN_FRAC` or `effective_right_margin_frac`).
pub fn bar_index_for_x_frac(
    rx: f32,
    visible_bars: usize,
    right_margin_frac: f32,
) -> Option<usize> {
    if visible_bars == 0 || !rx.is_finite() {
        return None;
    }
    let bar_span_frac = (1.0 - right_margin_frac.clamp(0.0, 0.45)).max(0.1);
    let clamped_x = rx.clamp(0.0, bar_span_frac);
    let idx = ((clamped_x / bar_span_frac) * (visible_bars as f32))
        .floor()
        .clamp(0.0, visible_bars.saturating_sub(1) as f32) as usize;
    Some(idx)
}

/// Computes deterministic UTC bar-close remaining seconds and formatted countdown label (`MM:SS` / `HH:MM:SS` / `Dd HH:MM:SS`).
pub fn bar_countdown_at(now_utc_secs: u64, timeframe_secs: u32) -> (u64, String) {
    let tf = u64::from(timeframe_secs.max(1));
    let elapsed = now_utc_secs % tf;
    let remaining = if elapsed == 0 { tf } else { tf - elapsed };
    let label = if remaining >= 86_400 {
        let days = remaining / 86_400;
        let rem = remaining % 86_400;
        format!(
            "{days}d {:02}:{:02}:{:02}",
            rem / 3_600,
            (rem % 3_600) / 60,
            rem % 60
        )
    } else if tf >= 3_600 {
        format!(
            "{:02}:{:02}:{:02}",
            remaining / 3_600,
            (remaining % 3_600) / 60,
            remaining % 60
        )
    } else {
        format!("{:02}:{:02}", remaining / 60, remaining % 60)
    };
    (remaining, label)
}

/// Computes the live UTC wall-clock bar-close countdown string for `timeframe`.
pub fn live_bar_countdown(timeframe: Timeframe) -> String {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    bar_countdown_at(now_secs, timeframe.seconds).1
}

/// Resolves the active [`PriceScaleMode`], automatically promoting `Linear` to `Percent`
/// (`Same % Scale`) whenever comparison overlays are present on the chart.
pub fn effective_scale_mode(data: &CanvasPaintData, options: &ChartPaintOptions) -> PriceScaleMode {
    let has_compares = !data.compare_lines.is_empty() || !options.compare_series.is_empty();
    if has_compares && options.scale_mode == PriceScaleMode::Linear {
        PriceScaleMode::Percent
    } else {
        options.scale_mode
    }
}

/// Resolves the final `(min_price, max_price)` Y-axis range honoring `options.manual_price_range`,
/// `options.y_zoom_factor`, `options.y_pan_offset`, `data.y_scale_zoom`, and compare `%` bounds.
pub fn resolve_price_range(
    data: &CanvasPaintData,
    options: &ChartPaintOptions,
) -> Option<(f64, f64)> {
    let mode = effective_scale_mode(data, options);
    if let Some((lo, hi)) = options.manual_price_range
        && lo.is_finite()
        && hi.is_finite()
        && hi > lo + 1e-12
    {
        return if mode == PriceScaleMode::Logarithmic {
            let clamped_lo = lo.max(1e-6);
            Some((clamped_lo, hi.max(clamped_lo * 1.0001)))
        } else {
            Some((lo, hi))
        };
    }

    let (mut raw_min, mut raw_max) = BarSeries::price_bounds(&data.bars)?;

    // Expand auto-scale bounds to fit all compare overlays mapped onto the main-series scale
    let has_compares = !data.compare_lines.is_empty() || !options.compare_series.is_empty();
    if has_compares {
        let ref_main = price_scale_base(&data.bars);
        let n = data.bars.len();
        for cmp in data.compare_lines.iter().chain(options.compare_series.iter()) {
            let tail_start = cmp.closes.len().saturating_sub(n);
            let Some(slice) = cmp.closes.get(tail_start..) else {
                continue;
            };
            let Some(ref_cmp) = slice
                .first()
                .copied()
                .filter(|v| v.is_finite() && v.abs() > 1e-12)
            else {
                continue;
            };
            for &c in slice {
                if c.is_finite() {
                    let equiv = ref_main * (c / ref_cmp);
                    if equiv.is_finite() {
                        raw_min = raw_min.min(equiv);
                        raw_max = raw_max.max(equiv);
                    }
                }
            }
        }
    }

    let span = (raw_max - raw_min).max(1e-6);
    let data_zoom = if data.y_scale_zoom.is_finite() {
        data.y_scale_zoom.clamp(0.2, 5.0)
    } else {
        1.0
    };
    let opt_zoom = if options.y_zoom_factor.is_finite() && options.y_zoom_factor > 0.0 {
        options.y_zoom_factor.clamp(0.1, 10.0)
    } else {
        1.0
    };
    let zoom = (data_zoom * opt_zoom).clamp(0.1, 10.0);
    let pan = if options.y_pan_offset.is_finite() {
        options.y_pan_offset
    } else {
        0.0
    };

    let top_pad = (span * 0.16) / zoom;
    let bot_pad = (span * 0.10) / zoom;
    let mid = (raw_min + raw_max) * 0.5 + pan;
    let half = (span * 0.5) / zoom;
    let min_p = (mid - half) - bot_pad;
    let max_p = (mid + half) + top_pad;

    if mode == PriceScaleMode::Logarithmic {
        let lo = min_p.max(1e-6);
        Some((lo, max_p.max(lo * 1.0001)))
    } else {
        Some((min_p, max_p))
    }
}

/// Stretches or compresses a manual `(min_price, max_price)` Y-axis range around its center
/// (`scale_factor > 1.0` expands price range / zooms out; `< 1.0` narrows range / zooms in).
#[allow(dead_code)]
pub fn zoom_price_range_around_center(
    range: (f64, f64),
    scale_factor: f64,
    log_scale: bool,
) -> (f64, f64) {
    let (lo, hi) = range;
    if !lo.is_finite() || !hi.is_finite() || hi <= lo + 1e-12 {
        return range;
    }
    let factor = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(0.05, 20.0)
    } else {
        1.0
    };
    if log_scale {
        let eps = 1e-6_f64;
        let ln_lo = lo.max(eps).ln();
        let ln_hi = hi.max(lo.max(eps) * 1.0001).ln();
        let mid = 0.5 * (ln_lo + ln_hi);
        let half = (0.5 * (ln_hi - ln_lo) * factor).clamp(1e-4, 25.0);
        ((mid - half).exp().max(eps), (mid + half).exp())
    } else {
        let mid = 0.5 * (lo + hi);
        let half = (0.5 * (hi - lo) * factor).max(1e-6);
        (mid - half, mid + half)
    }
}

/// Pans a manual `(min_price, max_price)` Y-axis range vertically by normalized `delta_y_frac`
/// (positive `delta_y_frac` moves the cursor downward in screen space).
#[allow(dead_code)]
pub fn pan_price_range(
    range: (f64, f64),
    delta_y_frac: f32,
    invert_scale: bool,
    log_scale: bool,
) -> (f64, f64) {
    let (lo, hi) = range;
    if !lo.is_finite() || !hi.is_finite() || hi <= lo + 1e-12 || !delta_y_frac.is_finite() {
        return range;
    }
    let plot_delta = f64::from(delta_y_frac) / f64::from(PLOT_PRICE_FRAC);
    let signed_delta = if invert_scale { -plot_delta } else { plot_delta };
    if log_scale {
        let eps = 1e-6_f64;
        let ln_lo = lo.max(eps).ln();
        let ln_hi = hi.max(lo.max(eps) * 1.0001).ln();
        let shift = signed_delta * (ln_hi - ln_lo);
        ((ln_lo + shift).exp().max(eps), (ln_hi + shift).exp())
    } else {
        let shift = signed_delta * (hi - lo);
        (lo + shift, hi + shift)
    }
}

/// Resolves the normalized canvas X fraction `[0..1]`, nearest bar index, and bar for a
/// synchronized crosshair timestamp from another chart pane.
pub fn synced_crosshair_x_frac(
    data: &CanvasPaintData,
    sync_time_ms: i64,
) -> Option<(f32, usize, Bar)> {
    let n = data.bars.len();
    if n == 0 {
        return None;
    }
    let first = *data.bars.first()?;
    let last = *data.bars.last()?;
    let tf_ms = (i64::from(data.timeframe.seconds) * 1_000).max(1);
    if sync_time_ms < first.time_ms.saturating_sub(tf_ms)
        || sync_time_ms > last.time_ms.saturating_add(tf_ms)
    {
        return None;
    }
    let bar_span_frac = 1.0 - data.right_margin_frac();
    let step_frac = bar_span_frac / (n as f32);

    let bar_idx = match data.bars.binary_search_by_key(&sync_time_ms, |b| b.time_ms) {
        Ok(idx) => idx,
        Err(ins) => {
            if ins == 0 {
                0
            } else if ins >= n {
                n.saturating_sub(1)
            } else {
                let prev = data.bars.get(ins - 1)?;
                let next = data.bars.get(ins)?;
                if sync_time_ms.abs_diff(prev.time_ms) <= sync_time_ms.abs_diff(next.time_ms) {
                    ins - 1
                } else {
                    ins
                }
            }
        }
    };
    let bar = *data.bars.get(bar_idx)?;
    let x_frac = (((bar_idx as f32) + 0.5) * step_frac).clamp(0.0, 1.0);
    Some((x_frac, bar_idx, bar))
}

/// Computes per-compare last-price `%` Y-axis tags for all active comparison overlays.
pub fn compute_compare_axis_tags(
    data: &CanvasPaintData,
    options: &ChartPaintOptions,
) -> Vec<CompareAxisTag> {
    let has_compares = !data.compare_lines.is_empty() || !options.compare_series.is_empty();
    if !has_compares || data.bars.is_empty() {
        return Vec::new();
    }
    let Some((min_p, max_p)) = resolve_price_range(data, options) else {
        return Vec::new();
    };
    let mode = effective_scale_mode(data, options);
    let invert = data.chart_settings.invert_scale;
    let ref_main = price_scale_base(&data.bars);
    let n = data.bars.len();
    let mut tags = Vec::new();

    for cmp in data.compare_lines.iter().chain(options.compare_series.iter()) {
        let tail_start = cmp.closes.len().saturating_sub(n);
        let Some(slice) = cmp.closes.get(tail_start..) else {
            continue;
        };
        let Some(ref_cmp) = slice
            .first()
            .copied()
            .filter(|v| v.is_finite() && v.abs() > 1e-12)
        else {
            continue;
        };
        let Some(last_cmp) = slice.last().copied().filter(|v| v.is_finite()) else {
            continue;
        };
        let pct_change = ((last_cmp - ref_cmp) / ref_cmp) * 100.0;
        let equiv_price = ref_main * (last_cmp / ref_cmp);
        let y_frac = project_price_to_y_frac(equiv_price, min_p, max_p, invert, mode)
            .clamp(PLOT_TOP_FRAC, PLOT_TOP_FRAC + PLOT_PRICE_FRAC);
        let formatted = if pct_change.abs() < 0.005 {
            format!("{} 0.00%", cmp.label)
        } else {
            format!("{} {pct_change:+.2}%", cmp.label)
        };
        tags.push(CompareAxisTag {
            label: cmp.label.clone(),
            pct_change,
            formatted,
            y_frac,
            color_hex: cmp.color_hex,
        });
    }
    tags
}

impl CanvasPaintData {
    /// Effective right-side future margin fraction derived from `chart_settings.right_margin_bars`.
    pub fn right_margin_frac(&self) -> f32 {
        effective_right_margin_frac(self.bars.len(), self.chart_settings.right_margin_bars)
    }

    /// Maps normalized cursor `raw_x` to the exact bar index inside `self.bars`, aligned with `right_margin_frac()`.
    #[allow(dead_code)]
    pub fn bar_index_at_x(&self, raw_x: f32) -> Option<usize> {
        bar_index_for_x_frac(raw_x, self.bars.len(), self.right_margin_frac())
    }

    fn compute_crosshair_at(
        &self,
        raw_x: f32,
        raw_y: f32,
        min_p: f64,
        max_p: f64,
        mode: PriceScaleMode,
        options: &ChartPaintOptions,
    ) -> Option<CrosshairReadout> {
        let magnet_mode = options
            .magnet_mode
            .unwrap_or_else(|| MagnetMode::from_snap_mode(self.snap_mode));
        let timezone_offset_mins = options.timezone_offset_mins;
        let n = self.bars.len();
        if n == 0 {
            return None;
        }
        let rx = raw_x.clamp(0.0, 1.0);
        let ry = raw_y.clamp(0.0, 1.0);
        let right_margin = self.right_margin_frac();
        let bar_span_frac = 1.0 - right_margin;
        let step_frac = bar_span_frac / (n as f32);
        let invert = self.chart_settings.invert_scale;
        let base_price = price_scale_base(&self.bars);

        let (bar_index, bar, snapped_x_frac, time_ms) = if rx <= bar_span_frac {
            let bar_idx = bar_index_for_x_frac(rx, n, right_margin).unwrap_or(n.saturating_sub(1));
            let b = *self.bars.get(bar_idx)?;
            let cx_frac = (((bar_idx as f32) + 0.5) * step_frac).clamp(0.0, 1.0);
            (bar_idx, b, cx_frac, b.time_ms)
        } else {
            let bar_idx = n.saturating_sub(1);
            let b = *self.bars.last()?;
            let extra = ((rx - bar_span_frac) / step_frac).ceil().max(1.0) as i64;
            let future_ms = b
                .time_ms
                .saturating_add(extra.saturating_mul(i64::from(self.timeframe.seconds) * 1_000));
            (bar_idx, b, rx, future_ms)
        };

        let raw_price = unproject_y_frac_to_price(ry, min_p, max_p, invert, mode);
        let span = (max_p - min_p).max(1e-9);

        let (final_x_frac, final_y_frac, final_price) = match magnet_mode {
            MagnetMode::Off => (rx, ry, raw_price),
            MagnetMode::Weak | MagnetMode::Strong => {
                let snapped_price = snap_price_to_ohlc(&bar, raw_price, span, magnet_mode);
                let snapped = (snapped_price - raw_price).abs() > 1e-12
                    || magnet_mode == MagnetMode::Strong;
                if snapped && rx <= bar_span_frac {
                    let sy = project_price_to_y_frac(snapped_price, min_p, max_p, invert, mode)
                        .clamp(0.0, 1.0);
                    (snapped_x_frac, sy, snapped_price)
                } else {
                    (snapped_x_frac, ry, raw_price)
                }
            }
        };

        Some(CrosshairReadout {
            x_frac: final_x_frac,
            y_frac: final_y_frac,
            price: final_price,
            time_ms,
            price_label: format_scale_price(final_price, base_price, mode),
            time_label: format_crosshair_timestamp_with_tz(time_ms, timezone_offset_mins),
            bar_index,
            bar,
        })
    }

    pub fn compute_axis_summary(&self) -> AxisSummary {
        self.compute_axis_summary_with_options(&ChartPaintOptions::default())
    }

    /// Computes axis ticks, real UTC countdown, and crosshair readout under the specified [`PriceScaleMode`].
    #[allow(dead_code)]
    pub fn compute_axis_summary_with_scale(&self, mode: PriceScaleMode) -> AxisSummary {
        let opts = ChartPaintOptions {
            scale_mode: mode,
            ..ChartPaintOptions::default()
        };
        self.compute_axis_summary_with_options(&opts)
    }

    /// Full options-aware axis summary honoring manual Y-axis range, magnet snap, compare `%`
    /// normalization, timezone offset, and synchronized multi-pane crosshair timestamps.
    pub fn compute_axis_summary_with_options(&self, options: &ChartPaintOptions) -> AxisSummary {
        let mode = effective_scale_mode(self, options);
        let Some((min_p, max_p)) = resolve_price_range(self, options) else {
            return AxisSummary {
                min_p: 0.0,
                max_p: 1.0,
                price_ticks: Vec::new(),
                time_ticks: Vec::new(),
                last_price: 0.0,
                last_bullish: true,
                last_price_y_frac: 0.5,
                countdown: live_bar_countdown(self.timeframe),
                crosshair: None,
                effective_scale_mode: mode,
                last_price_label: format_scale_price(0.0, 1.0, mode),
                compare_tags: Vec::new(),
                synced_crosshair_x_frac: None,
            };
        };
        let invert = self.chart_settings.invert_scale;
        let right_margin = self.right_margin_frac();
        let base_price = price_scale_base(&self.bars);

        // 1. Scale-aware round human price levels (top-to-bottom order)
        let price_ticks = build_price_ticks(min_p, max_p, base_price, invert, mode);

        // 2. TradingView Weighted TimeTickMarks using effective right_margin_frac & timezone
        let time_ticks = compute_weighted_time_ticks_with_margin_and_tz(
            &self.bars,
            right_margin,
            options.timezone_offset_mins,
        );

        // 3. Last price + real UTC wall-clock bar-close countdown
        let last = self.bars.last().copied();
        let last_price = last.map_or(0.0, |b| b.close);
        let last_bullish = last.is_none_or(Bar::is_bullish);
        let last_price_y_frac = project_price_to_y_frac(last_price, min_p, max_p, invert, mode)
            .clamp(PLOT_TOP_FRAC, PLOT_TOP_FRAC + PLOT_PRICE_FRAC);
        let last_price_label = format_scale_price(last_price, base_price, mode);

        let countdown = live_bar_countdown(self.timeframe);

        // 4. Exact zero-offset interactive crosshair readout (or multi-pane synced vertical crosshair)
        let crosshair = self.crosshair_norm.and_then(|(raw_x, raw_y)| {
            self.compute_crosshair_at(raw_x, raw_y, min_p, max_p, mode, options)
        });
        let synced_crosshair_x_frac = if crosshair.is_none() {
            options
                .synced_crosshair_time_ms
                .and_then(|ts| synced_crosshair_x_frac(self, ts).map(|(x, _, _)| x))
        } else {
            None
        };

        let compare_tags = compute_compare_axis_tags(self, options);

        AxisSummary {
            min_p,
            max_p,
            price_ticks,
            time_ticks,
            last_price,
            last_bullish,
            last_price_y_frac,
            countdown,
            crosshair,
            effective_scale_mode: mode,
            last_price_label,
            compare_tags,
            synced_crosshair_x_frac,
        }
    }

    /// Converts an exact canvas-normalized cursor `(raw_x, raw_y)` into `(price, time_ms)`.
    #[allow(dead_code)]
    pub fn price_and_time_at(&self, raw_x: f32, raw_y: f32) -> Option<(f64, i64)> {
        self.price_and_time_at_with_scale(raw_x, raw_y, PriceScaleMode::Linear)
    }

    /// Converts canvas-normalized cursor `(raw_x, raw_y)` into `(price, time_ms)` under `mode`.
    pub fn price_and_time_at_with_scale(
        &self,
        raw_x: f32,
        raw_y: f32,
        mode: PriceScaleMode,
    ) -> Option<(f64, i64)> {
        let opts = ChartPaintOptions {
            scale_mode: mode,
            ..ChartPaintOptions::default()
        };
        self.price_and_time_at_with_options(raw_x, raw_y, &opts)
    }

    /// Converts canvas-normalized cursor `(raw_x, raw_y)` into `(price, time_ms)` honoring
    /// manual Y-axis range, magnet snap, compare `%` scale, and timezone options.
    pub fn price_and_time_at_with_options(
        &self,
        raw_x: f32,
        raw_y: f32,
        options: &ChartPaintOptions,
    ) -> Option<(f64, i64)> {
        let mode = effective_scale_mode(self, options);
        let (min_p, max_p) = resolve_price_range(self, options)?;
        self.compute_crosshair_at(raw_x, raw_y, min_p, max_p, mode, options)
            .map(|ch| (ch.price, ch.time_ms))
    }
}

fn build_price_ticks(
    min_p: f64,
    max_p: f64,
    base_price: f64,
    invert: bool,
    mode: PriceScaleMode,
) -> Vec<PriceTick> {
    let mut price_ticks = Vec::new();
    match mode {
        PriceScaleMode::Percent | PriceScaleMode::IndexedTo100 => {
            let min_s = price_to_scale_value(min_p, base_price, mode);
            let max_s = price_to_scale_value(max_p, base_price, mode);
            let tick_span = nice_price_tick_span(max_s, min_s, 7);
            let first_k = (min_s / tick_span).ceil() as i64;
            let last_k = (max_s / tick_span).floor() as i64;
            let tick_keys: Vec<i64> = if invert {
                (first_k..=last_k).collect()
            } else {
                (first_k..=last_k).rev().collect()
            };
            for (idx, k) in tick_keys.into_iter().enumerate() {
                let s_val = (k as f64) * tick_span;
                let price = scale_value_to_price(s_val, base_price, mode);
                if price < min_p - 1e-9 || price > max_p + 1e-9 {
                    continue;
                }
                let y_frac = project_price_to_y_frac(price, min_p, max_p, invert, mode)
                    .clamp(PLOT_TOP_FRAC, PLOT_TOP_FRAC + PLOT_PRICE_FRAC);
                price_ticks.push(PriceTick {
                    label: format_scale_price(price, base_price, mode),
                    y_frac,
                    major: idx.is_multiple_of(2),
                });
                if price_ticks.len() >= 12 {
                    break;
                }
            }
        }
        PriceScaleMode::Logarithmic if max_p / min_p.max(1e-9) >= 2.2 => {
            // Multi-decade / wide log range: 1, 2, 5 × 10^k milestones
            let min_exp = min_p.max(1e-9).log10().floor() as i32;
            let max_exp = max_p.max(1e-9).log10().ceil() as i32;
            let mut vals = Vec::new();
            for exp in min_exp..=max_exp {
                let decade = 10.0_f64.powi(exp);
                for mult in [1.0, 2.0, 5.0] {
                    let v = mult * decade;
                    if v >= min_p && v <= max_p {
                        vals.push(v);
                    }
                }
            }
            if !invert {
                vals.reverse();
            }
            for (idx, val) in vals.into_iter().enumerate() {
                let y_frac = project_price_to_y_frac(val, min_p, max_p, invert, mode)
                    .clamp(PLOT_TOP_FRAC, PLOT_TOP_FRAC + PLOT_PRICE_FRAC);
                price_ticks.push(PriceTick {
                    label: format_price(val),
                    y_frac,
                    major: idx.is_multiple_of(2),
                });
                if price_ticks.len() >= 12 {
                    break;
                }
            }
        }
        PriceScaleMode::Linear | PriceScaleMode::Logarithmic => {
            let tick_span = nice_price_tick_span(max_p, min_p, 7);
            let first_k = (min_p / tick_span).ceil() as i64;
            let last_k = (max_p / tick_span).floor() as i64;
            let tick_keys: Vec<i64> = if invert {
                (first_k..=last_k).collect()
            } else {
                (first_k..=last_k).rev().collect()
            };
            for (idx, k) in tick_keys.into_iter().enumerate() {
                let val = (k as f64) * tick_span;
                if val < min_p || val > max_p {
                    continue;
                }
                let y_frac = project_price_to_y_frac(val, min_p, max_p, invert, mode)
                    .clamp(PLOT_TOP_FRAC, PLOT_TOP_FRAC + PLOT_PRICE_FRAC);
                price_ticks.push(PriceTick {
                    label: format_price(val),
                    y_frac,
                    major: idx.is_multiple_of(2),
                });
                if price_ticks.len() >= 12 {
                    break;
                }
            }
        }
    }
    price_ticks
}

/// Priority-weighted time-scale tick builder modeled after `tradingview/lightweight-charts` `TickMarks`.
#[allow(dead_code)]
pub fn compute_weighted_time_ticks(bars: &[Bar]) -> Vec<TimeTick> {
    compute_weighted_time_ticks_with_margin(bars, PLOT_RIGHT_MARGIN_FRAC)
}

/// Priority-weighted time-scale tick builder parameterized by the active right margin fraction.
pub fn compute_weighted_time_ticks_with_margin(
    bars: &[Bar],
    right_margin_frac: f32,
) -> Vec<TimeTick> {
    compute_weighted_time_ticks_with_margin_and_tz(bars, right_margin_frac, 0)
}

/// Priority-weighted time-scale tick builder honoring both right margin fraction and display timezone offset.
pub fn compute_weighted_time_ticks_with_margin_and_tz(
    bars: &[Bar],
    right_margin_frac: f32,
    timezone_offset_mins: i32,
) -> Vec<TimeTick> {
    let n = bars.len();
    if n == 0 {
        return Vec::new();
    }
    let tz_ms = i64::from(timezone_offset_mins).saturating_mul(60_000);
    let bar_span_frac = (1.0 - right_margin_frac.clamp(0.0, 0.45)).max(0.2);
    let min_gap_frac = 0.135_f32;

    let mut candidates: Vec<(u8, usize, String, f32, bool)> = Vec::with_capacity(n);
    let mut prev_day: Option<i64> = None;
    let mut prev_month: Option<(i64, u32)> = None;

    for (i, bar) in bars.iter().enumerate() {
        let local_ms = bar.time_ms.saturating_add(tz_ms);
        let day = local_ms.div_euclid(86_400_000);
        let (year, month, dom) = civil_from_days(day);
        let secs = local_ms.div_euclid(1_000).rem_euclid(86_400);
        let hh = secs / 3_600;
        let mm = (secs % 3_600) / 60;

        let (weight, label, is_major_date) =
            if prev_month.is_some_and(|(py, pm)| py != year || pm != month) {
                (60_u8, format_month_label(month, year), true)
            } else if prev_day.is_some_and(|pd| pd != day) {
                (50_u8, format!("{} {dom}", month_abbrev(month)), true)
            } else if mm == 0 && hh % 4 == 0 {
                (35_u8, format!("{hh:02}:00"), false)
            } else if mm == 0 && hh % 2 == 0 {
                (30_u8, format!("{hh:02}:00"), false)
            } else if mm == 0 {
                (25_u8, format!("{hh:02}:00"), false)
            } else if mm == 30 {
                (15_u8, format!("{hh:02}:30"), false)
            } else {
                (5_u8, format!("{hh:02}:{mm:02}"), false)
            };

        prev_day = Some(day);
        prev_month = Some((year, month));
        let x_frac = (((i as f32) + 0.5) / (n as f32)) * bar_span_frac;
        if x_frac >= 0.04 && x_frac <= bar_span_frac - 0.02 {
            candidates.push((weight, i, label, x_frac, is_major_date));
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut chosen: Vec<TimeTick> = Vec::with_capacity(8);
    for (_, idx, label, x_frac, is_major_date) in candidates {
        let too_close = chosen
            .iter()
            .any(|existing| (existing.x_frac - x_frac).abs() < min_gap_frac);
        if !too_close {
            chosen.push(TimeTick {
                bar_index: idx,
                label,
                x_frac,
                is_major_date,
            });
            if chosen.len() >= 7 {
                break;
            }
        }
    }

    chosen.sort_by_key(|t| t.bar_index);
    chosen
}

/// Shared chart coordinate projection used by GPU rendering, Measure Ruler, and Drawing Hit-Testing.
#[derive(Debug, Clone, Copy)]
struct ChartProj {
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
    pad_t: f32,
    price_h: f32,
    step_x: f32,
    min_p: f64,
    max_p: f64,
    invert_scale: bool,
    scale_mode: PriceScaleMode,
    tf_ms: i64,
}

impl ChartProj {
    fn for_bounds_with_scale(
        bounds: Bounds<Pixels>,
        data: &CanvasPaintData,
        axis: &AxisSummary,
        scale_mode: PriceScaleMode,
    ) -> Self {
        let bx = f32::from(bounds.origin.x);
        let by = f32::from(bounds.origin.y);
        let bw = f32::from(bounds.size.width).max(32.0);
        let bh = f32::from(bounds.size.height).max(32.0);
        let bar_plot_w = bw * (1.0 - data.right_margin_frac());
        let step_x = bar_plot_w / (data.bars.len().max(1) as f32);
        Self {
            bx,
            by,
            bw,
            bh,
            pad_t: bh * PLOT_TOP_FRAC,
            price_h: (bh * PLOT_PRICE_FRAC).max(16.0),
            step_x,
            min_p: axis.min_p,
            max_p: axis.max_p,
            invert_scale: data.chart_settings.invert_scale,
            scale_mode,
            tf_ms: (i64::from(data.timeframe.seconds) * 1_000).max(1),
        }
    }

    fn normalized(data: &CanvasPaintData, axis: &AxisSummary) -> Self {
        Self::normalized_with_scale(data, axis, PriceScaleMode::Linear)
    }

    fn normalized_with_scale(
        data: &CanvasPaintData,
        axis: &AxisSummary,
        scale_mode: PriceScaleMode,
    ) -> Self {
        let bar_span_frac = 1.0 - data.right_margin_frac();
        let step_x = bar_span_frac / (data.bars.len().max(1) as f32);
        Self {
            bx: 0.0,
            by: 0.0,
            bw: 1.0,
            bh: 1.0,
            pad_t: PLOT_TOP_FRAC,
            price_h: PLOT_PRICE_FRAC,
            step_x,
            min_p: axis.min_p,
            max_p: axis.max_p,
            invert_scale: data.chart_settings.invert_scale,
            scale_mode,
            tf_ms: (i64::from(data.timeframe.seconds) * 1_000).max(1),
        }
    }

    fn bar_center_x(&self, idx: usize) -> f32 {
        self.bx + ((idx as f32) + 0.5) * self.step_x
    }

    fn price_to_y(&self, price: f64) -> f32 {
        let norm = match self.scale_mode {
            PriceScaleMode::Logarithmic => {
                let eps = 1e-9_f64;
                let lo = self.min_p.max(eps);
                let hi = self.max_p.max(lo * (1.0 + 1e-9));
                let p = price.max(eps);
                let span = (hi.ln() - lo.ln()).max(1e-12);
                (p.ln() - lo.ln()) / span
            }
            PriceScaleMode::Linear | PriceScaleMode::Percent | PriceScaleMode::IndexedTo100 => {
                let span = (self.max_p - self.min_p).max(1e-9);
                (price - self.min_p) / span
            }
        };
        let from_top = if self.invert_scale { norm } else { 1.0 - norm };
        self.by + self.pad_t + (from_top as f32) * self.price_h
    }

    fn price_to_y_plot(&self, price: f64) -> f32 {
        self.price_to_y(price)
            .clamp(self.by, self.by + self.pad_t + self.price_h)
    }

    fn time_to_x(&self, bars: &[Bar], time_ms: i64) -> f32 {
        let (Some(first), Some(last)) = (bars.first(), bars.last()) else {
            return self.bx + self.bw * 0.5;
        };
        if bars.len() == 1 || time_ms <= first.time_ms {
            let delta_bars = ((time_ms - first.time_ms) as f64) / (self.tf_ms as f64);
            return self.bx + (0.5 + delta_bars as f32) * self.step_x;
        }
        if time_ms >= last.time_ms {
            let delta_bars = ((time_ms - last.time_ms) as f64) / (self.tf_ms as f64);
            return self.bx
                + (((bars.len().saturating_sub(1)) as f32) + 0.5 + delta_bars as f32) * self.step_x;
        }
        match bars.binary_search_by_key(&time_ms, |b| b.time_ms) {
            Ok(idx) => self.bar_center_x(idx),
            Err(idx) => {
                let prev_idx = idx.saturating_sub(1);
                let (Some(b0), Some(b1)) = (bars.get(prev_idx), bars.get(idx)) else {
                    return self.bar_center_x(prev_idx);
                };
                let span_ms = (b1.time_ms - b0.time_ms).max(1) as f64;
                let frac = ((time_ms - b0.time_ms) as f64 / span_ms).clamp(0.0, 1.0);
                let bar_pos = (prev_idx as f64) + 0.5 + frac;
                self.bx + (bar_pos as f32) * self.step_x
            }
        }
    }

    fn project_point(&self, bars: &[Bar], pt: ChartPoint) -> (f32, f32) {
        (self.time_to_x(bars, pt.time_ms), self.price_to_y(pt.price))
    }

    fn right(&self) -> f32 {
        self.bx + self.bw
    }

    fn bottom(&self) -> f32 {
        self.by + self.bh
    }
}

/// Liang-Barsky parametric line clipping against the chart viewport rect.
fn clip_parametric_line(
    proj: &ChartProj,
    a: (f32, f32),
    b: (f32, f32),
    t_range: (f32, f32),
) -> Option<((f32, f32), (f32, f32))> {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let (mut t0, mut t1) = t_range;
    let checks = [
        (-dx, a.0 - proj.bx),
        (dx, proj.right() - a.0),
        (-dy, a.1 - proj.by),
        (dy, proj.bottom() - a.1),
    ];
    for (p, q) in checks {
        if p.abs() < 1e-6 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return None;
                }
                if t > t0 {
                    t0 = t;
                }
            } else {
                if t < t0 {
                    return None;
                }
                if t < t1 {
                    t1 = t;
                }
            }
        }
    }
    Some(((a.0 + t0 * dx, a.1 + t0 * dy), (a.0 + t1 * dx, a.1 + t1 * dy)))
}

fn channel_offset_y(proj: &ChartProj, a: (f32, f32), b: (f32, f32), c_opt: Option<(f32, f32)>) -> f32 {
    if let Some(c) = c_opt {
        if (b.0 - a.0).abs() > 1e-3 {
            let t = (c.0 - a.0) / (b.0 - a.0);
            let line_y = a.1 + t * (b.1 - a.1);
            c.1 - line_y
        } else {
            c.1 - a.1
        }
    } else {
        proj.price_h * 0.07
    }
}

fn xabcd_vertices(proj: &ChartProj, bars: &[Bar], points: &[ChartPoint]) -> Vec<(f32, f32)> {
    if points.len() >= 3 {
        return points
            .iter()
            .take(5)
            .map(|&pt| proj.project_point(bars, pt))
            .collect();
    }
    let Some(&p0) = points.first() else {
        return Vec::new();
    };
    let a = proj.project_point(bars, p0);
    let Some(&p1) = points.get(1) else {
        return vec![a];
    };
    let b = proj.project_point(bars, p1);
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    vec![
        a,
        (a.0 + dx * 0.25, b.1),
        (a.0 + dx * 0.50, a.1 + dy * 0.382),
        (a.0 + dx * 0.75, a.1 + dy * 0.886),
        (b.0, a.1 + dy * 0.236),
    ]
}

fn triangle_vertices(proj: &ChartProj, bars: &[Bar], points: &[ChartPoint]) -> Option<[(f32, f32); 3]> {
    let p0 = *points.first()?;
    let a = proj.project_point(bars, p0);
    let b = points.get(1).map_or((a.0 + proj.bw * 0.1, a.1 + proj.bh * 0.1), |&p| {
        proj.project_point(bars, p)
    });
    if let Some(&p2) = points.get(2) {
        Some([a, b, proj.project_point(bars, p2)])
    } else {
        let apex = ((a.0 + b.0) * 0.5, a.1);
        Some([apex, (a.0, b.1), (b.0, b.1)])
    }
}

fn position_zone_bounds(
    proj: &ChartProj,
    bars: &[Bar],
    points: &[ChartPoint],
    is_long: bool,
) -> Option<(f32, f32, f32, f32, f32, f64)> {
    let p0 = *points.first()?;
    let a = proj.project_point(bars, p0);
    let b_opt = points.get(1).map(|&p| (p, proj.project_point(bars, p)));
    let kind = if is_long {
        DrawingKind::LongPosition
    } else {
        DrawingKind::ShortPosition
    };
    let lvls = position_levels(kind, points, (proj.max_p - proj.min_p).abs())?;
    let y_entry = proj.price_to_y(lvls.entry_price);
    let y_tp = proj.price_to_y(lvls.tp_price);
    let y_sl = proj.price_to_y(lvls.sl_price);
    let min_w = (proj.step_x * 6.0).max(proj.bw * 0.06);
    let (mut x0, mut x1) = match b_opt {
        Some((_, b)) => (a.0.min(b.0), a.0.max(b.0)),
        None => (a.0, a.0 + min_w),
    };
    if let Some(&p2) = points.get(2) {
        let c = proj.project_point(bars, p2);
        x0 = x0.min(c.0);
        x1 = x1.max(c.0);
    }
    if x1 - x0 < min_w {
        x1 = x0 + min_w;
    }
    Some((x0, x1, y_entry, y_tp, y_sl, lvls.risk_reward))
}

fn anchored_vwap_points(proj: &ChartProj, bars: &[Bar], anchor_time_ms: i64) -> Vec<(f32, f32)> {
    if bars.is_empty() {
        return Vec::new();
    }
    let mut start_idx = 0_usize;
    let mut best_dt = i64::MAX;
    for (i, b) in bars.iter().enumerate() {
        let dt = b.time_ms.abs_diff(anchor_time_ms).min(i64::MAX as u64) as i64;
        if dt < best_dt {
            best_dt = dt;
            start_idx = i;
        }
    }
    let mut cum_pv = 0.0_f64;
    let mut cum_v = 0.0_f64;
    let mut pts = Vec::with_capacity(bars.len().saturating_sub(start_idx));
    for (i, b) in bars.iter().enumerate().skip(start_idx) {
        let tp = (b.high + b.low + b.close) / 3.0;
        let vol = b.volume.max(1e-9);
        cum_pv += tp * vol;
        cum_v += vol;
        let vwap = cum_pv / cum_v;
        pts.push((proj.bar_center_x(i), proj.price_to_y(vwap)));
    }
    pts
}

fn point_to_segment_dist(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-10 {
        return (px - a.0).hypot(py - a.1);
    }
    let t = (((px - a.0) * dx + (py - a.1) * dy) / len_sq).clamp(0.0, 1.0);
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn point_to_ray_dist(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-10 {
        return (px - a.0).hypot(py - a.1);
    }
    let t = (((px - a.0) * dx + (py - a.1) * dy) / len_sq).max(0.0);
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn point_to_line_dist(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-10 {
        return (px - a.0).hypot(py - a.1);
    }
    let t = ((px - a.0) * dx + (py - a.1) * dy) / len_sq;
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn point_in_triangle(px: f32, py: f32, tri: [(f32, f32); 3]) -> bool {
    let [a, b, c] = tri;
    let cross = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| -> f32 {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    let d1 = cross((px, py), a, b);
    let d2 = cross((px, py), b, c);
    let d3 = cross((px, py), c, a);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn hit_test_single_drawing(
    proj: &ChartProj,
    bars: &[Bar],
    d: &CanvasDrawing,
    rx: f32,
    ry: f32,
) -> bool {
    let tol = 0.026_f32;
    let Some(&p0) = d.points.first() else {
        return false;
    };
    let a = proj.project_point(bars, p0);
    let b_opt = d.points.get(1).map(|&p| proj.project_point(bars, p));

    match d.kind {
        DrawingKind::HorizontalLine => (ry - a.1).abs() <= tol,
        DrawingKind::HorizontalRay => rx >= a.0 - tol && (ry - a.1).abs() <= tol,
        DrawingKind::VerticalLine => (rx - a.0).abs() <= tol,
        DrawingKind::CrossLine => (rx - a.0).abs() <= tol || (ry - a.1).abs() <= tol,
        DrawingKind::Trendline | DrawingKind::Arrow => match b_opt {
            Some(b) => point_to_segment_dist(rx, ry, a, b) <= tol,
            None => (rx - a.0).hypot(ry - a.1) <= tol,
        },
        DrawingKind::Ray => match b_opt {
            Some(b) => point_to_ray_dist(rx, ry, a, b) <= tol,
            None => (rx - a.0).hypot(ry - a.1) <= tol,
        },
        DrawingKind::ExtendedLine => match b_opt {
            Some(b) => point_to_line_dist(rx, ry, a, b) <= tol,
            None => (rx - a.0).hypot(ry - a.1) <= tol,
        },
        DrawingKind::ParallelChannel => match b_opt {
            Some(b) => {
                let c_opt = d.points.get(2).map(|&p| proj.project_point(bars, p));
                let dy = channel_offset_y(proj, a, b, c_opt);
                let a2 = (a.0, a.1 + dy);
                let b2 = (b.0, b.1 + dy);
                if point_to_segment_dist(rx, ry, a, b) <= tol
                    || point_to_segment_dist(rx, ry, a2, b2) <= tol
                {
                    return true;
                }
                let x_min = a.0.min(b.0);
                let x_max = a.0.max(b.0);
                if rx >= x_min - tol && rx <= x_max + tol && (b.0 - a.0).abs() > 1e-4 {
                    let t = ((rx - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
                    let y_top = a.1 + t * (b.1 - a.1);
                    let y_bot = y_top + dy;
                    let lo = y_top.min(y_bot);
                    let hi = y_top.max(y_bot);
                    ry >= lo - tol && ry <= hi + tol
                } else {
                    false
                }
            }
            None => (rx - a.0).hypot(ry - a.1) <= tol,
        },
        DrawingKind::Rectangle
        | DrawingKind::FairValueGap
        | DrawingKind::OrderBlock
        | DrawingKind::DatePriceRange
        | DrawingKind::FibRetracement
        | DrawingKind::FibExtension => {
            let b = b_opt.unwrap_or((a.0 + 0.12, a.1 + 0.08));
            let x0 = a.0.min(b.0);
            let mut x1 = a.0.max(b.0);
            if matches!(d.kind, DrawingKind::FibRetracement | DrawingKind::FibExtension)
                && (x1 - x0) < 0.01
            {
                x1 = (x0 + 0.25).min(1.0);
            }
            let (mut y0, mut y1) = (a.1.min(b.1), a.1.max(b.1));
            if d.kind == DrawingKind::FibExtension
                && let Some(&p1) = d.points.get(1)
            {
                let ext_price = p0.price + (p1.price - p0.price) * 1.618;
                let y_ext = proj.price_to_y(ext_price);
                y0 = y0.min(y_ext);
                y1 = y1.max(y_ext);
            }
            rx >= x0 - tol && rx <= x1 + tol && ry >= y0 - tol && ry <= y1 + tol
        }
        DrawingKind::Ellipse => {
            let b = b_opt.unwrap_or((a.0 + 0.1, a.1 + 0.1));
            let cx = (a.0 + b.0) * 0.5;
            let cy = (a.1 + b.1) * 0.5;
            let rad_x = ((b.0 - a.0).abs() * 0.5).max(tol);
            let rad_y = ((b.1 - a.1).abs() * 0.5).max(tol);
            let nx = (rx - cx) / rad_x;
            let ny = (ry - cy) / rad_y;
            nx * nx + ny * ny <= 1.25
        }
        DrawingKind::Triangle => {
            let Some(tri) = triangle_vertices(proj, bars, &d.points) else {
                return false;
            };
            let [v0, v1, v2] = tri;
            point_in_triangle(rx, ry, tri)
                || point_to_segment_dist(rx, ry, v0, v1) <= tol
                || point_to_segment_dist(rx, ry, v1, v2) <= tol
                || point_to_segment_dist(rx, ry, v2, v0) <= tol
        }
        DrawingKind::Brush => {
            let pts: Vec<(f32, f32)> = d
                .points
                .iter()
                .map(|&pt| proj.project_point(bars, pt))
                .collect();
            if pts.len() < 2 {
                return (rx - a.0).hypot(ry - a.1) <= tol;
            }
            pts.windows(2).any(|w| {
                w.first()
                    .zip(w.get(1))
                    .is_some_and(|(&u, &v)| point_to_segment_dist(rx, ry, u, v) <= tol)
            })
        }
        DrawingKind::XabcdPattern => {
            let pts = xabcd_vertices(proj, bars, &d.points);
            if pts.len() < 2 {
                return (rx - a.0).hypot(ry - a.1) <= tol;
            }
            pts.windows(2).any(|w| {
                w.first()
                    .zip(w.get(1))
                    .is_some_and(|(&u, &v)| point_to_segment_dist(rx, ry, u, v) <= tol)
            })
        }
        DrawingKind::LongPosition | DrawingKind::ShortPosition => {
            let is_long = d.kind == DrawingKind::LongPosition;
            let Some((x0, x1, y_entry, y_tp, y_sl, _rr)) =
                position_zone_bounds(proj, bars, &d.points, is_long)
            else {
                return false;
            };
            let y_min = y_entry.min(y_tp).min(y_sl);
            let y_max = y_entry.max(y_tp).max(y_sl);
            rx >= x0 - tol && rx <= x1 + tol && ry >= y_min - tol && ry <= y_max + tol
        }
        DrawingKind::AnchoredVwap => {
            let pts = anchored_vwap_points(proj, bars, p0.time_ms);
            if pts.len() < 2 {
                return (rx - a.0).hypot(ry - a.1) <= tol;
            }
            pts.windows(2).any(|w| {
                w.first()
                    .zip(w.get(1))
                    .is_some_and(|(&u, &v)| point_to_segment_dist(rx, ry, u, v) <= tol)
            })
        }
        DrawingKind::TextNote | DrawingKind::PriceLabel | DrawingKind::Flag => {
            (rx - a.0).hypot(ry - a.1) <= 0.042
        }
        DrawingKind::Callout => {
            if (rx - a.0).hypot(ry - a.1) <= 0.042 {
                return true;
            }
            let b = b_opt.unwrap_or((a.0 + 0.05, a.1 - 0.05));
            point_to_segment_dist(rx, ry, a, b) <= tol || (rx - b.0).hypot(ry - b.1) <= 0.042
        }
    }
}

fn drawing_control_anchor_indices(d: &CanvasDrawing) -> Vec<usize> {
    let len = d.points.len();
    if len == 0 {
        return Vec::new();
    }
    if d.kind == DrawingKind::Brush && len > 3 {
        vec![0, len / 2, len.saturating_sub(1)]
    } else {
        (0..len).collect()
    }
}

/// Hit-tests drawings at normalized canvas coordinates `(rx, ry)` for selection or Eraser deletion.
#[allow(dead_code)]
pub fn hit_test_drawing(data: &CanvasPaintData, rx: f32, ry: f32) -> Option<String> {
    hit_test_drawing_with_scale(data, rx, ry, PriceScaleMode::Linear)
}

/// Scale-aware variant of [`hit_test_drawing`].
#[allow(dead_code)]
pub fn hit_test_drawing_with_scale(
    data: &CanvasPaintData,
    rx: f32,
    ry: f32,
    mode: PriceScaleMode,
) -> Option<String> {
    let opts = ChartPaintOptions {
        scale_mode: mode,
        ..ChartPaintOptions::default()
    };
    hit_test_drawing_with_options(data, rx, ry, &opts)
}

/// Full options-aware drawing hit-tester honoring manual Y-range, compare `%` scale, and scale mode.
#[allow(dead_code)]
pub fn hit_test_drawing_with_options(
    data: &CanvasPaintData,
    rx: f32,
    ry: f32,
    options: &ChartPaintOptions,
) -> Option<String> {
    if data.bars.is_empty() || data.drawings.is_empty() {
        return None;
    }
    let mode = effective_scale_mode(data, options);
    let axis = data.compute_axis_summary_with_options(options);
    let proj = ChartProj::normalized_with_scale(data, &axis, mode);
    for d in data.drawings.iter().rev() {
        if d.locked {
            continue;
        }
        if hit_test_single_drawing(&proj, &data.bars, d, rx, ry) {
            return Some(d.id.clone());
        }
    }
    None
}

/// Hit-tests editable anchor handles across unlocked drawings in normalized canvas space `(rx, ry)`.
#[allow(dead_code)]
pub fn hit_test_anchor(data: &CanvasPaintData, rx: f32, ry: f32) -> Option<CanvasAnchorHit> {
    hit_test_anchor_for_selection(data, None, rx, ry, PriceScaleMode::Linear)
}

/// Scale-aware anchor hit-tester that prioritizes `selected_drawing_id`'s handles first when set.
#[allow(dead_code)]
pub fn hit_test_anchor_for_selection(
    data: &CanvasPaintData,
    selected_drawing_id: Option<&str>,
    rx: f32,
    ry: f32,
    mode: PriceScaleMode,
) -> Option<CanvasAnchorHit> {
    let opts = ChartPaintOptions {
        scale_mode: mode,
        selected_drawing_id: selected_drawing_id.map(str::to_owned),
        ..ChartPaintOptions::default()
    };
    hit_test_anchor_with_options(data, rx, ry, &opts)
}

/// Full options-aware anchor hit-tester honoring manual Y-range, compare `%` scale, and selection priority.
#[allow(dead_code)]
pub fn hit_test_anchor_with_options(
    data: &CanvasPaintData,
    rx: f32,
    ry: f32,
    options: &ChartPaintOptions,
) -> Option<CanvasAnchorHit> {
    if data.bars.is_empty() || data.drawings.is_empty() {
        return None;
    }
    let mode = effective_scale_mode(data, options);
    let axis = data.compute_axis_summary_with_options(options);
    let proj = ChartProj::normalized_with_scale(data, &axis, mode);
    let tol = 0.024_f32;

    let check_drawing = |d: &CanvasDrawing| -> Option<(f32, CanvasAnchorHit)> {
        if d.locked {
            return None;
        }
        let mut best: Option<(f32, CanvasAnchorHit)> = None;
        for anchor_idx in drawing_control_anchor_indices(d) {
            let Some(&pt) = d.points.get(anchor_idx) else {
                continue;
            };
            let (ax, ay) = proj.project_point(&data.bars, pt);
            let dist = (rx - ax).hypot(ry - ay);
            if dist <= tol && best.as_ref().is_none_or(|(bd, _)| dist < *bd) {
                best = Some((
                    dist,
                    CanvasAnchorHit {
                        drawing_id: d.id.clone(),
                        anchor_index: anchor_idx,
                        x_frac: ax,
                        y_frac: ay,
                    },
                ));
            }
        }
        best
    };

    if let Some(sel_id) = options.selected_drawing_id.as_deref()
        && let Some(sel) = data.drawings.iter().find(|d| d.id == sel_id)
        && let Some((_, hit)) = check_drawing(sel)
    {
        return Some(hit);
    }

    let mut best: Option<(f32, CanvasAnchorHit)> = None;
    for d in data.drawings.iter().rev() {
        if let Some((dist, hit)) = check_drawing(d)
            && best.as_ref().is_none_or(|(bd, _)| dist < *bd)
        {
            best = Some((dist, hit));
        }
    }
    best.map(|(_, h)| h)
}

/// Translates every anchor point of a `CanvasDrawing` by `(delta_time_ms, delta_price)` unless locked.
#[allow(dead_code)]
pub fn move_canvas_drawing_by_delta(
    drawing: &mut CanvasDrawing,
    delta_time_ms: i64,
    delta_price: f64,
) -> bool {
    if drawing.locked || !delta_price.is_finite() {
        return false;
    }
    for pt in &mut drawing.points {
        pt.time_ms = pt.time_ms.saturating_add(delta_time_ms);
        let next_p = pt.price + delta_price;
        if next_p.is_finite() {
            pt.price = if pt.price > 0.0 {
                next_p.max(1e-9)
            } else {
                next_p
            };
        }
    }
    true
}

/// Moves a single anchor handle of a `CanvasDrawing` unless locked or out of range.
#[allow(dead_code)]
pub fn resize_canvas_drawing_anchor(
    drawing: &mut CanvasDrawing,
    anchor_idx: usize,
    new_point: ChartPoint,
) -> bool {
    if drawing.locked || !new_point.price.is_finite() {
        return false;
    }
    let Some(slot) = drawing.points.get_mut(anchor_idx) else {
        return false;
    };
    *slot = new_point;
    true
}

fn fib_level_label(ratio_lbl: &str, price: f64) -> String {
    format!("{ratio_lbl} ({})", format_price(price))
}

fn format_date_price_range_label(p0: ChartPoint, p1: ChartPoint, tf_ms: i64) -> (String, bool) {
    let delta = p1.price - p0.price;
    let is_up = delta >= 0.0;
    let pct = if p0.price.abs() > 1e-12 {
        (delta / p0.price) * 100.0
    } else {
        0.0
    };
    let sign = if is_up { "+" } else { "-" };
    let delta_str = format!("{sign}{}", format_price(delta.abs()));
    let pct_str = format!("{pct:+.2}%");
    let dt_ms = p1.time_ms.abs_diff(p0.time_ms).min(i64::MAX as u64) as i64;
    let bars_delta = ((dt_ms as f64) / (tf_ms.max(1) as f64)).round() as i64;
    let bars_str = if bars_delta == 1 {
        "1 bar".to_owned()
    } else {
        format!("{bars_delta} bars")
    };
    let dur_str = format_duration_ms(dt_ms);
    (
        format!("{delta_str} ({pct_str}) · {bars_str} · {dur_str}"),
        is_up,
    )
}

fn annotation_label_text(drawing: &CanvasDrawing, anchor: ChartPoint) -> String {
    let custom = drawing
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match drawing.kind {
        DrawingKind::TextNote => custom.unwrap_or("Text").to_owned(),
        DrawingKind::Callout => custom.unwrap_or("Callout").to_owned(),
        DrawingKind::PriceLabel => {
            let px_str = format_price(anchor.price);
            match custom {
                Some(lbl) if lbl.contains(&px_str) => lbl.to_owned(),
                Some(lbl) => format!("{lbl} {px_str}"),
                None => px_str,
            }
        }
        DrawingKind::Flag => custom.unwrap_or("Flag").to_owned(),
        _ => custom.unwrap_or("").to_owned(),
    }
}

/// Computes pure-data on-canvas text/ratio/measurement labels for all drawings in `data`.
#[allow(dead_code)]
pub fn compute_drawing_labels(data: &CanvasPaintData) -> Vec<DrawingLabelSpec> {
    compute_drawing_labels_with_scale(data, PriceScaleMode::Linear)
}

/// Scale-aware variant of [`compute_drawing_labels`].
#[allow(dead_code)]
pub fn compute_drawing_labels_with_scale(
    data: &CanvasPaintData,
    mode: PriceScaleMode,
) -> Vec<DrawingLabelSpec> {
    let opts = ChartPaintOptions {
        scale_mode: mode,
        ..ChartPaintOptions::default()
    };
    compute_drawing_labels_with_options(data, &opts)
}

/// Full options-aware drawing label computation honoring manual Y-range and compare `%` scale.
#[allow(dead_code)]
pub fn compute_drawing_labels_with_options(
    data: &CanvasPaintData,
    options: &ChartPaintOptions,
) -> Vec<DrawingLabelSpec> {
    if data.bars.is_empty() || data.drawings.is_empty() {
        return Vec::new();
    }
    let mode = effective_scale_mode(data, options);
    let axis = data.compute_axis_summary_with_options(options);
    let proj = ChartProj::normalized_with_scale(data, &axis, mode);
    let mut out = Vec::new();
    for d in &data.drawings {
        let Some(&p0) = d.points.first() else {
            continue;
        };
        let a = proj.project_point(&data.bars, p0);
        let b_opt = d.points.get(1).map(|&p| (p, proj.project_point(&data.bars, p)));
        match d.kind {
            DrawingKind::TextNote | DrawingKind::PriceLabel | DrawingKind::Flag => {
                out.push(DrawingLabelSpec {
                    drawing_id: d.id.clone(),
                    text: annotation_label_text(d, p0),
                    x_frac: a.0.clamp(0.0, 1.0),
                    y_frac: a.1.clamp(0.0, 1.0),
                    color_hex: d.color_hex,
                });
            }
            DrawingKind::Callout => {
                let b_pos = b_opt.map_or((a.0 + 0.05, a.1 - 0.05), |(_, b)| b);
                out.push(DrawingLabelSpec {
                    drawing_id: d.id.clone(),
                    text: annotation_label_text(d, p0),
                    x_frac: b_pos.0.clamp(0.0, 1.0),
                    y_frac: b_pos.1.clamp(0.0, 1.0),
                    color_hex: d.color_hex,
                });
            }
            DrawingKind::FibRetracement | DrawingKind::FibExtension => {
                let Some((p1, b)) = b_opt else {
                    continue;
                };
                let x0 = a.0.min(b.0).clamp(0.0, 1.0);
                let levels = if d.kind == DrawingKind::FibExtension {
                    FIB_EXTENSION_LEVELS
                } else {
                    FIB_RETRACEMENT_LEVELS
                };
                for &(lvl, ratio_lbl, hex) in levels {
                    let price = p0.price + (p1.price - p0.price) * lvl;
                    let y = proj.price_to_y(price);
                    out.push(DrawingLabelSpec {
                        drawing_id: d.id.clone(),
                        text: fib_level_label(ratio_lbl, price),
                        x_frac: x0,
                        y_frac: y.clamp(0.0, 1.0),
                        color_hex: hex,
                    });
                }
            }
            DrawingKind::DatePriceRange => {
                let Some((p1, b)) = b_opt else {
                    continue;
                };
                let (text, _) = format_date_price_range_label(p0, p1, proj.tf_ms);
                out.push(DrawingLabelSpec {
                    drawing_id: d.id.clone(),
                    text,
                    x_frac: ((a.0 + b.0) * 0.5).clamp(0.0, 1.0),
                    y_frac: a.1.min(b.1).clamp(0.0, 1.0),
                    color_hex: d.color_hex,
                });
            }
            _ => {}
        }
    }
    out
}

/// Computes Vela Measure Ruler readout badge text & normalized canvas position.
#[allow(dead_code)]
pub fn compute_measure_badge(data: &CanvasPaintData, m: &MeasureOverlay) -> Option<MeasureBadge> {
    if data.bars.is_empty() {
        return None;
    }
    let axis = data.compute_axis_summary();
    let proj = ChartProj::normalized(data, &axis);
    let a = proj.project_point(&data.bars, m.anchor);
    let c = proj.project_point(&data.bars, m.cursor);

    let delta = m.cursor.price - m.anchor.price;
    let is_up = delta >= 0.0;
    let pct = if m.anchor.price.abs() > 1e-12 {
        (delta / m.anchor.price) * 100.0
    } else {
        0.0
    };
    let sign = if is_up { "+" } else { "-" };
    let delta_str = format!("{sign}{}", format_price(delta.abs()));
    let pct_str = format!("{pct:+.2}%");

    let dt_ms = m.cursor.time_ms.abs_diff(m.anchor.time_ms).min(i64::MAX as u64) as i64;
    let tf_ms = if m.timeframe_ms > 0 {
        m.timeframe_ms
    } else {
        i64::from(data.timeframe.seconds) * 1_000
    }
    .max(1);
    let bars_delta = ((dt_ms as f64) / (tf_ms as f64)).round() as i64;
    let bars_str = if bars_delta == 1 {
        "1 bar".to_owned()
    } else {
        format!("{bars_delta} bars")
    };
    let dur_str = format_duration_ms(dt_ms);

    let x_frac = ((a.0 + c.0) * 0.5).clamp(0.12, 0.88);
    let y_top = a.1.min(c.1);
    let y_bot = a.1.max(c.1);
    let raw_y = if is_up {
        if y_top > 0.10 {
            y_top - 0.045
        } else {
            y_bot + 0.045
        }
    } else if y_bot < 0.88 {
        y_bot + 0.045
    } else {
        y_top - 0.045
    };
    let y_frac = raw_y.clamp(0.06, 0.92);

    Some(MeasureBadge {
        text: format!("{delta_str} ({pct_str}) · {bars_str} · {dur_str}"),
        x_frac,
        y_frac,
        is_up,
    })
}

/// Alias for [`compute_measure_badge`] matching the Measure Ruler summary helper name.
#[allow(dead_code)]
pub fn measure_summary(data: &CanvasPaintData, m: &MeasureOverlay) -> Option<MeasureBadge> {
    compute_measure_badge(data, m)
}

/// Computes TradingView Ruler [`MeasureBoxSummary`] (`ΔPrice (Δ%)`, `N bars`, `Duration`, `Total Vol`).
#[allow(dead_code)]
pub fn compute_measure_box_summary(
    data: &CanvasPaintData,
    m: MeasureBox,
    options: &ChartPaintOptions,
) -> Option<MeasureBoxSummary> {
    let n = data.bars.len();
    if n == 0 || !m.start_price.is_finite() || !m.end_price.is_finite() {
        return None;
    }
    let s_idx = m.start_bar_idx.min(n.saturating_sub(1));
    let e_idx = m.end_bar_idx.min(n.saturating_sub(1));
    let lo_idx = s_idx.min(e_idx);
    let hi_idx = s_idx.max(e_idx);
    let b_lo = *data.bars.get(lo_idx)?;
    let b_hi = *data.bars.get(hi_idx)?;

    let bar_count = hi_idx.saturating_sub(lo_idx);
    let duration_ms = b_hi
        .time_ms
        .abs_diff(b_lo.time_ms)
        .min(i64::MAX as u64) as i64;
    let total_volume: f64 = data
        .bars
        .get(lo_idx..=hi_idx)
        .map_or(0.0, |slice| {
            slice
                .iter()
                .map(|b| if b.volume.is_finite() && b.volume > 0.0 { b.volume } else { 0.0 })
                .sum()
        });

    let delta_price = m.end_price - m.start_price;
    let is_up = delta_price >= 0.0;
    let delta_pct = if m.start_price.abs() > 1e-12 {
        (delta_price / m.start_price) * 100.0
    } else {
        0.0
    };
    let sign = if is_up { "+" } else { "-" };
    let line1 = format!("{sign}{} ({delta_pct:+.2}%)", format_price(delta_price.abs()));
    let bars_str = if bar_count == 1 {
        "1 bar".to_owned()
    } else {
        format!("{bar_count} bars")
    };
    let line2 = format!(
        "{bars_str}, {} · Vol {}",
        format_duration_ms(duration_ms),
        format_compact_vol(total_volume)
    );
    let text = format!("{line1} · {line2}");

    let mode = effective_scale_mode(data, options);
    let axis = data.compute_axis_summary_with_options(options);
    let proj = ChartProj::normalized_with_scale(data, &axis, mode);
    let x_a = proj.bar_center_x(s_idx);
    let x_b = proj.bar_center_x(e_idx);
    let y_a = proj.price_to_y(m.start_price);
    let y_b = proj.price_to_y(m.end_price);
    let x_frac = ((x_a + x_b) * 0.5).clamp(0.12, 0.88);
    let y_top = y_a.min(y_b);
    let y_bot = y_a.max(y_b);
    let raw_y = if is_up {
        if y_top > 0.12 {
            y_top - 0.055
        } else {
            y_bot + 0.055
        }
    } else if y_bot < 0.86 {
        y_bot + 0.055
    } else {
        y_top - 0.055
    };
    let y_frac = raw_y.clamp(0.06, 0.92);

    Some(MeasureBoxSummary {
        delta_price,
        delta_pct,
        bar_count,
        duration_ms,
        total_volume,
        is_up,
        line1,
        line2,
        text,
        x_frac,
        y_frac,
    })
}

fn format_duration_ms(dt_ms: i64) -> String {
    let total_secs = (dt_ms.max(0)) / 1_000;
    if total_secs < 60 {
        return format!("{total_secs}s");
    }
    let total_mins = total_secs / 60;
    if total_mins < 60 {
        return format!("{total_mins}m");
    }
    let total_hours = total_mins / 60;
    if total_hours < 24 {
        let rem_m = total_mins % 60;
        if rem_m == 0 {
            format!("{total_hours}h")
        } else {
            format!("{total_hours}h {rem_m}m")
        }
    } else {
        let days = total_hours / 24;
        let rem_h = total_hours % 24;
        if rem_h == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {rem_h}h")
        }
    }
}

pub fn format_price(val: f64) -> String {
    let abs = val.abs();
    if abs >= 1_000.0 {
        let sign = if val < 0.0 { "-" } else { "" };
        let rounded_cents = (abs * 100.0).round() as u64;
        let whole = rounded_cents / 100;
        let frac = rounded_cents % 100;
        let whole_str = format_with_commas(whole);
        format!("{sign}{whole_str}.{frac:02}")
    } else if abs >= 10.0 {
        format!("{val:.2}")
    } else {
        format!("{val:.4}")
    }
}

fn format_with_commas(n: u64) -> String {
    let digits = n.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = y + i64::from(m <= 2);
    (year, m, d)
}

const fn month_abbrev(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

fn format_month_label(month: u32, year: i64) -> String {
    if month == 1 {
        format!("{year}")
    } else {
        month_abbrev(month).to_owned()
    }
}

/// Formats a timestamp (epoch ms) for crosshair & time badges shifted by `timezone_offset_mins`.
pub fn format_crosshair_timestamp_with_tz(time_ms: i64, timezone_offset_mins: i32) -> String {
    let tz_ms = i64::from(timezone_offset_mins).saturating_mul(60_000);
    let local_ms = time_ms.saturating_add(tz_ms);
    let day = local_ms.div_euclid(86_400_000);
    let (_, m, d) = civil_from_days(day);
    let secs = local_ms.div_euclid(1_000).rem_euclid(86_400);
    let hh = secs / 3_600;
    let mm = (secs % 3_600) / 60;
    format!("{} {d} {hh:02}:{mm:02}", month_abbrev(m))
}

/// Formats a compact UTC timezone label (`UTC`, `UTC+8`, `UTC-5`, `UTC+5:30`).
#[allow(dead_code)]
pub fn format_timezone_label(offset_mins: i32) -> String {
    if offset_mins == 0 {
        return "UTC".to_owned();
    }
    let sign = if offset_mins >= 0 { "+" } else { "-" };
    let abs_m = offset_mins.unsigned_abs();
    let hours = abs_m / 60;
    let mins = abs_m % 60;
    if mins == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{mins:02}")
    }
}

/// Returns bar indices where a new TradingView session starts (midnight for intraday, month for daily, year for weekly+).
pub fn find_session_break_indices(
    bars: &[Bar],
    timeframe: Timeframe,
    timezone_offset_mins: i32,
) -> Vec<usize> {
    if bars.len() < 2 {
        return Vec::new();
    }
    let tz_ms = i64::from(timezone_offset_mins).saturating_mul(60_000);
    let mut out = Vec::new();
    let mut prev_key: Option<(i64, u32, i64)> = None;
    for (idx, bar) in bars.iter().enumerate() {
        let local_ms = bar.time_ms.saturating_add(tz_ms);
        let day = local_ms.div_euclid(86_400_000);
        let (year, month, _) = civil_from_days(day);
        let key = if timeframe.seconds < 86_400 {
            (year, month, day)
        } else if timeframe.seconds < 604_800 {
            (year, month, 0)
        } else {
            (year, 0, 0)
        };
        if prev_key.is_some_and(|pk| pk != key) {
            out.push(idx);
        }
        prev_key = Some(key);
    }
    out
}

/// Returns `((high_bar_idx, max_high), (low_bar_idx, min_low))` over visible `bars`.
pub fn visible_high_low_bars(bars: &[Bar]) -> Option<((usize, f64), (usize, f64))> {
    let first = bars.first()?;
    let mut hi_idx = 0_usize;
    let mut hi_val = first.high;
    let mut lo_idx = 0_usize;
    let mut lo_val = first.low;
    for (idx, bar) in bars.iter().enumerate().skip(1) {
        if bar.high > hi_val {
            hi_val = bar.high;
            hi_idx = idx;
        }
        if bar.low < lo_val {
            lo_val = bar.low;
            lo_idx = idx;
        }
    }
    Some(((hi_idx, hi_val), (lo_idx, lo_val)))
}

/// Pure Heikin Ashi transform over a bar slice (for standalone testing or un-transformed bar inputs).
#[allow(dead_code)]
pub fn compute_heikin_ashi_bars(bars: &[Bar]) -> Vec<Bar> {
    let mut out = Vec::with_capacity(bars.len());
    let mut prev_ha_open = 0.0_f64;
    let mut prev_ha_close = 0.0_f64;
    for (idx, b) in bars.iter().enumerate() {
        let ha_close = (b.open + b.high + b.low + b.close) * 0.25;
        let ha_open = if idx == 0 {
            (b.open + b.close) * 0.5
        } else {
            (prev_ha_open + prev_ha_close) * 0.5
        };
        let ha_high = b.high.max(ha_open).max(ha_close);
        let ha_low = b.low.min(ha_open).min(ha_close);
        prev_ha_open = ha_open;
        prev_ha_close = ha_close;
        out.push(Bar {
            time_ms: b.time_ms,
            open: ha_open,
            high: ha_high,
            low: ha_low,
            close: ha_close,
            volume: b.volume,
        });
    }
    out
}

/// Computes Volume Profile Visible Range (VPVR) across `num_bins` horizontal price buckets,
/// with exact volume conservation, Point of Control (POC), and CME two-row 70% Value Area.
pub fn compute_vpvr(bars: &[Bar], num_bins: usize) -> Option<VpvrProfile> {
    if bars.is_empty() {
        return None;
    }
    let (min_low, max_high) = BarSeries::price_bounds(bars)?;
    let bins_n = num_bins.clamp(8, 96);
    let span = (max_high - min_low).max(1e-9);
    let step = span / (bins_n as f64);

    let mut bins: Vec<VpvrBin> = (0..bins_n)
        .map(|i| VpvrBin {
            price_low: min_low + (i as f64) * step,
            price_high: if i + 1 == bins_n {
                max_high
            } else {
                min_low + ((i + 1) as f64) * step
            },
            up_volume: 0.0,
            down_volume: 0.0,
            is_poc: false,
            in_value_area: false,
        })
        .collect();

    let mut total_volume = 0.0_f64;
    for bar in bars {
        let vol = if bar.volume.is_finite() && bar.volume > 0.0 {
            bar.volume
        } else {
            0.0
        };
        if vol <= 0.0 {
            continue;
        }
        total_volume += vol;
        let bar_span = bar.high - bar.low;
        let is_up = bar.is_bullish();
        if bar_span <= 1e-12 {
            let idx = (((bar.close - min_low) / step).floor() as isize)
                .clamp(0, (bins_n.saturating_sub(1)) as isize) as usize;
            if let Some(bin) = bins.get_mut(idx) {
                if is_up {
                    bin.up_volume += vol;
                } else {
                    bin.down_volume += vol;
                }
            }
        } else {
            let mut weight_sum = 0.0_f64;
            let mut overlaps = Vec::new();
            for (idx, bin) in bins.iter().enumerate() {
                let ov = (bar.high.min(bin.price_high) - bar.low.max(bin.price_low)).max(0.0);
                if ov > 0.0 {
                    weight_sum += ov;
                    overlaps.push((idx, ov));
                }
            }
            if weight_sum > 0.0 {
                for (idx, ov) in overlaps {
                    if let Some(bin) = bins.get_mut(idx) {
                        let contrib = vol * (ov / weight_sum);
                        if is_up {
                            bin.up_volume += contrib;
                        } else {
                            bin.down_volume += contrib;
                        }
                    }
                }
            }
        }
    }

    let totals: Vec<f64> = bins.iter().map(VpvrBin::total_volume).collect();
    let mid_price = (min_low + max_high) * 0.5;
    let mut poc_index = 0_usize;
    let mut max_bin_volume = -1.0_f64;
    let mut best_mid_dist = f64::INFINITY;
    for (idx, bin) in bins.iter().enumerate() {
        let tv = bin.total_volume();
        let center = (bin.price_low + bin.price_high) * 0.5;
        let dist = (center - mid_price).abs();
        if tv > max_bin_volume + 1e-12
            || ((tv - max_bin_volume).abs() <= 1e-12 && dist < best_mid_dist)
        {
            max_bin_volume = tv;
            best_mid_dist = dist;
            poc_index = idx;
        }
    }

    let (val_index, vah_index) = compute_70_pct_value_area(&totals, poc_index);
    for (idx, bin) in bins.iter_mut().enumerate() {
        bin.is_poc = idx == poc_index;
        bin.in_value_area = idx >= val_index && idx <= vah_index;
    }

    let poc_price = bins
        .get(poc_index)
        .map_or(mid_price, |b| (b.price_low + b.price_high) * 0.5);
    let vah_price = bins.get(vah_index).map_or(max_high, |b| b.price_high);
    let val_price = bins.get(val_index).map_or(min_low, |b| b.price_low);

    Some(VpvrProfile {
        bins,
        poc_index,
        vah_index,
        val_index,
        poc_price,
        vah_price,
        val_price,
        max_bin_volume: max_bin_volume.max(0.0),
        total_volume,
    })
}

/// Extracts shaded [`IndicatorCloud`] fills (Ichimoku Kumo, Bollinger Bands, Keltner, Donchian, VWAP bands)
/// from evaluated `galer_indicators::IndicatorPlot` slices over `[start_idx..end_idx)`.
#[allow(dead_code)]
pub fn extract_indicator_clouds(
    plots: &[galer_indicators::IndicatorPlot],
    start_idx: usize,
    end_idx: usize,
) -> Vec<IndicatorCloud> {
    let slice_vals = |vals: &[Option<f64>]| -> Vec<Option<f64>> {
        vals.get(start_idx..end_idx).unwrap_or(vals).to_vec()
    };
    let find_plot = |name: &str| plots.iter().find(|p| p.overlay && p.name == name);
    let mut clouds = Vec::new();

    // Ichimoku Cloud (Senkou Span A vs Senkou Span B — green bullish / red bearish Kumo!)
    if let (Some(span_a), Some(span_b)) = (find_plot("Senkou Span A"), find_plot("Senkou Span B")) {
        clouds.push(IndicatorCloud {
            upper: slice_vals(&span_a.values),
            lower: slice_vals(&span_b.values),
            bull_color_hex: 0x0022_AB94,
            bear_color_hex: 0x00F2_3645,
            alpha: 42,
        });
    }

    // Bollinger Bands cloud
    if let (Some(upper), Some(lower)) = (find_plot("BB Upper"), find_plot("BB Lower")) {
        clouds.push(IndicatorCloud {
            upper: slice_vals(&upper.values),
            lower: slice_vals(&lower.values),
            bull_color_hex: upper.color_hex,
            bear_color_hex: upper.color_hex,
            alpha: 26,
        });
    }

    // Keltner Channels cloud
    if let (Some(upper), Some(lower)) = (find_plot("KC Upper"), find_plot("KC Lower")) {
        clouds.push(IndicatorCloud {
            upper: slice_vals(&upper.values),
            lower: slice_vals(&lower.values),
            bull_color_hex: upper.color_hex,
            bear_color_hex: upper.color_hex,
            alpha: 22,
        });
    }

    // Donchian Channels cloud
    if let (Some(upper), Some(lower)) = (find_plot("DC Upper"), find_plot("DC Lower")) {
        clouds.push(IndicatorCloud {
            upper: slice_vals(&upper.values),
            lower: slice_vals(&lower.values),
            bull_color_hex: upper.color_hex,
            bear_color_hex: upper.color_hex,
            alpha: 20,
        });
    }

    // VWAP ±σ bands cloud (pairs matching "VWAP +Xσ" with "VWAP -Xσ")
    for p in plots {
        if p.overlay
            && let Some(suffix) = p.name.strip_prefix("VWAP +")
        {
            let neg_name = format!("VWAP -{suffix}");
            if let Some(neg) = find_plot(&neg_name) {
                clouds.push(IndicatorCloud {
                    upper: slice_vals(&p.values),
                    lower: slice_vals(&neg.values),
                    bull_color_hex: p.color_hex,
                    bear_color_hex: p.color_hex,
                    alpha: 18,
                });
            }
        }
    }

    clouds
}

/// Snapshot data for the RSI-14 oscillator subpane.
/// One plotted oscillator line or histogram series inside a chart subpane.
#[derive(Debug, Clone)]
pub struct OscillatorLine {
    pub name: String,
    pub color_hex: u32,
    pub values: Vec<Option<f64>>,
    pub histogram: bool,
}

/// Snapshot data for the generalized multi-oscillator subpane (RSI, MACD, Stoch RSI, ATR, ADX, CVD, OBV, MFI, Pine plots).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct RsiPaintData {
    pub title: String,
    pub lines: Vec<OscillatorLine>,
    pub bounded_0_100: bool,
    pub palette: ThemePalette,
}

/// Snapshot data for the Strategy Backtester equity curve canvas.
#[derive(Debug, Clone)]
pub struct EquityPaintData {
    pub equity: Vec<f64>,
    pub initial_capital: f64,
    pub palette: ThemePalette,
}

fn paint_quad(x: f32, y: f32, w: f32, h: f32, col: gpui::Rgba, window: &mut Window) {
    if w > 0.0 && h > 0.0 {
        window.paint_quad(fill(
            Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h))),
            col,
        ));
    }
}

fn paint_dashed_h(
    x0: f32,
    x1: f32,
    y: f32,
    dash: f32,
    gap: f32,
    col: gpui::Rgba,
    window: &mut Window,
) {
    let start = x0.min(x1);
    let end = x0.max(x1);
    let stride = (dash + gap).max(2.0);
    let mut x = start;
    while x < end {
        let seg = dash.min(end - x);
        paint_quad(x, y, seg, 1.0, col, window);
        x += stride;
    }
}

fn paint_dashed_v(
    x: f32,
    y0: f32,
    y1: f32,
    dash: f32,
    gap: f32,
    col: gpui::Rgba,
    window: &mut Window,
) {
    let start = y0.min(y1);
    let end = y0.max(y1);
    let stride = (dash + gap).max(2.0);
    let mut y = start;
    while y < end {
        let seg = dash.min(end - y);
        paint_quad(x, y, 1.0, seg, col, window);
        y += stride;
    }
}

fn paint_rect_border(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    thick: f32,
    col: gpui::Rgba,
    window: &mut Window,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    paint_quad(x, y, w, thick, col, window);
    paint_quad(x, y + (h - thick).max(0.0), w, thick, col, window);
    paint_quad(x, y, thick, h, col, window);
    paint_quad(x + (w - thick).max(0.0), y, thick, h, col, window);
}

fn paint_stroke_segment(
    a: (f32, f32),
    b: (f32, f32),
    width: f32,
    col: gpui::Rgba,
    window: &mut Window,
) {
    if (b.0 - a.0).hypot(b.1 - a.1) < 0.25 {
        return;
    }
    let mut pb = PathBuilder::stroke(px(width));
    pb.move_to(point(px(a.0), px(a.1)));
    pb.line_to(point(px(b.0), px(b.1)));
    if let Ok(path) = pb.build() {
        window.paint_path(path, col);
    }
}

fn paint_styled_segment(
    a: (f32, f32),
    b: (f32, f32),
    width: f32,
    line_style: LineStyle,
    col: gpui::Rgba,
    window: &mut Window,
) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len = dx.hypot(dy);
    if len < 0.25 {
        return;
    }
    match line_style {
        LineStyle::Solid => paint_stroke_segment(a, b, width, col, window),
        LineStyle::Dashed | LineStyle::Dotted => {
            let (dash, gap) = match line_style {
                LineStyle::Dashed => (7.0_f32, 4.0_f32),
                LineStyle::Dotted => (width.max(1.8), 3.5_f32),
                LineStyle::Solid => (len, 0.0),
            };
            let stride = (dash + gap).max(2.0);
            let ux = dx / len;
            let uy = dy / len;
            let mut pb = PathBuilder::stroke(px(width));
            let mut d = 0.0_f32;
            let mut has_seg = false;
            while d < len {
                let d_end = (d + dash).min(len);
                pb.move_to(point(px(a.0 + ux * d), px(a.1 + uy * d)));
                pb.line_to(point(px(a.0 + ux * d_end), px(a.1 + uy * d_end)));
                has_seg = true;
                d += stride;
            }
            if has_seg && let Ok(path) = pb.build() {
                window.paint_path(path, col);
            }
        }
    }
}

fn paint_styled_polyline(
    pts: &[(f32, f32)],
    width: f32,
    line_style: LineStyle,
    col: gpui::Rgba,
    window: &mut Window,
) {
    if pts.len() < 2 {
        return;
    }
    if line_style == LineStyle::Solid {
        let mut pb = PathBuilder::stroke(px(width));
        for (i, &(x, y)) in pts.iter().enumerate() {
            if i == 0 {
                pb.move_to(point(px(x), px(y)));
            } else {
                pb.line_to(point(px(x), px(y)));
            }
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, col);
        }
    } else {
        for w in pts.windows(2) {
            if let (Some(&u), Some(&v)) = (w.first(), w.get(1)) {
                paint_styled_segment(u, v, width, line_style, col, window);
            }
        }
    }
}

fn paint_styled_h_line(
    x0: f32,
    x1: f32,
    y: f32,
    width: f32,
    line_style: LineStyle,
    col: gpui::Rgba,
    window: &mut Window,
) {
    let start = x0.min(x1);
    let end = x0.max(x1);
    let thick = width.max(1.0);
    match line_style {
        LineStyle::Solid => paint_quad(start, y, (end - start).max(0.0), thick, col, window),
        LineStyle::Dashed => {
            let mut x = start;
            while x < end {
                let seg = 7.0_f32.min(end - x);
                paint_quad(x, y, seg, thick, col, window);
                x += 11.0;
            }
        }
        LineStyle::Dotted => {
            let dot = thick.max(1.8);
            let stride = dot + 3.5;
            let mut x = start;
            while x < end {
                let seg = dot.min(end - x);
                paint_quad(x, y, seg, thick, col, window);
                x += stride;
            }
        }
    }
}

fn paint_styled_v_line(
    x: f32,
    y0: f32,
    y1: f32,
    width: f32,
    line_style: LineStyle,
    col: gpui::Rgba,
    window: &mut Window,
) {
    let start = y0.min(y1);
    let end = y0.max(y1);
    let thick = width.max(1.0);
    match line_style {
        LineStyle::Solid => paint_quad(x, start, thick, (end - start).max(0.0), col, window),
        LineStyle::Dashed => {
            let mut y = start;
            while y < end {
                let seg = 7.0_f32.min(end - y);
                paint_quad(x, y, thick, seg, col, window);
                y += 11.0;
            }
        }
        LineStyle::Dotted => {
            let dot = thick.max(1.8);
            let stride = dot + 3.5;
            let mut y = start;
            while y < end {
                let seg = dot.min(end - y);
                paint_quad(x, y, thick, seg, col, window);
                y += stride;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_styled_rect_border(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    thick: f32,
    line_style: LineStyle,
    col: gpui::Rgba,
    window: &mut Window,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if line_style == LineStyle::Solid {
        paint_rect_border(x, y, w, h, thick, col, window);
    } else {
        paint_styled_h_line(x, x + w, y, thick, line_style, col, window);
        paint_styled_h_line(x, x + w, y + (h - thick).max(0.0), thick, line_style, col, window);
        paint_styled_v_line(x, y, y + h, thick, line_style, col, window);
        paint_styled_v_line(x + (w - thick).max(0.0), y, y + h, thick, line_style, col, window);
    }
}

fn paint_anchor(proj: &ChartProj, pt: (f32, f32), col: gpui::Rgba, window: &mut Window) {
    if pt.0 >= proj.bx - 4.0
        && pt.0 <= proj.right() + 4.0
        && pt.1 >= proj.by - 4.0
        && pt.1 <= proj.bottom() + 4.0
    {
        paint_quad((pt.0 - 2.0).round(), (pt.1 - 2.0).round(), 4.0, 4.0, col, window);
    }
}

fn paint_selected_handle(
    proj: &ChartProj,
    pt: (f32, f32),
    ring_col: gpui::Rgba,
    fill_col: gpui::Rgba,
    hovered: bool,
    window: &mut Window,
) {
    if pt.0 < proj.bx - 8.0
        || pt.0 > proj.right() + 8.0
        || pt.1 < proj.by - 8.0
        || pt.1 > proj.bottom() + 8.0
    {
        return;
    }
    let size = if hovered { 10.0_f32 } else { 8.0_f32 };
    let half = size * 0.5;
    let x = (pt.0 - half).round();
    let y = (pt.1 - half).round();
    paint_quad(x, y, size, size, fill_col, window);
    paint_rect_border(x, y, size, size, if hovered { 2.0 } else { 1.5 }, ring_col, window);
}

fn sanitize_canvas_text(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn layout_canvas_text(
    text: &str,
    font_size: f32,
    color: gpui::Rgba,
    window: &mut Window,
) -> Option<(std::sync::Arc<gpui::LineLayout>, Hsla)> {
    let clean = sanitize_canvas_text(text);
    if clean.is_empty() {
        return None;
    }
    let hsla: Hsla = color.into();
    let run = TextRun {
        len: clean.len(),
        font: font(crate::MONO_FONT),
        color: hsla,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let layout = window
        .text_system()
        .layout_line(SharedString::from(clean), px(font_size), &[run], None);
    Some((layout, hsla))
}

fn paint_canvas_text(
    text: &str,
    x: f32,
    y: f32,
    font_size: f32,
    color: gpui::Rgba,
    window: &mut Window,
) -> f32 {
    let Some((layout, hsla)) = layout_canvas_text(text, font_size, color, window) else {
        return 0.0;
    };
    let baseline_y = y + f32::from(layout.ascent);
    for shaped_run in &layout.runs {
        for glyph in shaped_run.glyphs.iter() {
            let pos = point(px(x) + glyph.position.x, px(baseline_y) + glyph.position.y);
            if glyph.is_emoji {
                let _ = window.paint_emoji(pos, shaped_run.font_id, glyph.id, layout.font_size);
            } else {
                let _ = window.paint_glyph(
                    pos,
                    shaped_run.font_id,
                    glyph.id,
                    layout.font_size,
                    hsla,
                );
            }
        }
    }
    f32::from(layout.width)
}

#[allow(clippy::too_many_arguments)]
fn paint_canvas_label_pill(
    proj: &ChartProj,
    text: &str,
    x: f32,
    y: f32,
    font_size: f32,
    bg_col: gpui::Rgba,
    border_col: gpui::Rgba,
    text_col: gpui::Rgba,
    window: &mut Window,
) -> (f32, f32) {
    let Some((layout, hsla)) = layout_canvas_text(text, font_size, text_col, window) else {
        return (0.0, 0.0);
    };
    let pad_x = 5.0_f32;
    let pad_y = 2.0_f32;
    let text_w = f32::from(layout.width);
    let text_h = (f32::from(layout.ascent) + f32::from(layout.descent)).max(font_size);
    let box_w = (text_w + pad_x * 2.0).ceil();
    let box_h = (text_h + pad_y * 2.0).ceil();
    let clamped_x = x
        .clamp(proj.bx + 2.0, (proj.right() - box_w - 2.0).max(proj.bx + 2.0))
        .round();
    let clamped_y = y
        .clamp(proj.by + 2.0, (proj.bottom() - box_h - 2.0).max(proj.by + 2.0))
        .round();

    paint_quad(clamped_x, clamped_y, box_w, box_h, bg_col, window);
    paint_rect_border(clamped_x, clamped_y, box_w, box_h, 1.0, border_col, window);

    let baseline_y = clamped_y + pad_y + f32::from(layout.ascent);
    let tx = clamped_x + pad_x;
    for shaped_run in &layout.runs {
        for glyph in shaped_run.glyphs.iter() {
            let pos = point(px(tx) + glyph.position.x, px(baseline_y) + glyph.position.y);
            if glyph.is_emoji {
                let _ = window.paint_emoji(pos, shaped_run.font_id, glyph.id, layout.font_size);
            } else {
                let _ = window.paint_glyph(
                    pos,
                    shaped_run.font_id,
                    glyph.id,
                    layout.font_size,
                    hsla,
                );
            }
        }
    }
    (box_w, box_h)
}

fn paint_arrow_head(a: (f32, f32), b: (f32, f32), size: f32, col: gpui::Rgba, window: &mut Window) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len = dx.hypot(dy);
    if len < 1.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let px_n = -uy;
    let py_n = ux;
    let base_x = b.0 - ux * size;
    let base_y = b.1 - uy * size;
    let half_w = size * 0.45;
    let left = (base_x + px_n * half_w, base_y + py_n * half_w);
    let right = (base_x - px_n * half_w, base_y - py_n * half_w);
    let mut pb = PathBuilder::fill();
    pb.move_to(point(px(b.0), px(b.1)));
    pb.line_to(point(px(left.0), px(left.1)));
    pb.line_to(point(px(right.0), px(right.1)));
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, col);
    }
}

fn paint_double_arrows_in_box(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    col: gpui::Rgba,
    window: &mut Window,
) {
    let w = x1 - x0;
    let h = y1 - y0;
    let mid_x = (x0 + x1) * 0.5;
    let mid_y = (y0 + y1) * 0.5;
    if w >= 8.0 {
        paint_stroke_segment((x0 + 2.0, mid_y), (x1 - 2.0, mid_y), 1.25, col, window);
        if w >= 18.0 {
            paint_arrow_head((mid_x, mid_y), (x1 - 1.0, mid_y), 6.0, col, window);
            paint_arrow_head((mid_x, mid_y), (x0 + 1.0, mid_y), 6.0, col, window);
        }
    }
    if h >= 8.0 {
        paint_stroke_segment((mid_x, y0 + 2.0), (mid_x, y1 - 2.0), 1.25, col, window);
        if h >= 18.0 {
            paint_arrow_head((mid_x, mid_y), (mid_x, y0 + 1.0), 6.0, col, window);
            paint_arrow_head((mid_x, mid_y), (mid_x, y1 - 1.0), 6.0, col, window);
        }
    }
}

fn paint_candles(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    hollow: bool,
    body_w: f32,
    window: &mut Window,
) {
    let half_body = ((body_w - 1.0) * 0.5).floor();
    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i).round();
        // TradingView Hollow Candles color by close >= prev.close while filling iff close <= open
        let color_bullish = if hollow {
            if let Some(prev) = i.checked_sub(1).and_then(|p| bars.get(p)) {
                bar.close >= prev.close
            } else {
                bar.is_bullish()
            }
        } else {
            bar.is_bullish()
        };
        let col = to_gpui_rgba(if color_bullish { pal.up } else { pal.down });
        let y_hi = proj.price_to_y_plot(bar.high).round();
        let y_lo = proj.price_to_y_plot(bar.low).round();
        let y_op = proj.price_to_y_plot(bar.open).round();
        let y_cl = proj.price_to_y_plot(bar.close).round();
        let top = y_op.min(y_cl);
        let bottom = y_op.max(y_cl);
        let body_h = (bottom - top).max(1.0);
        let body_bot = top + body_h;
        let wick_top = y_hi.min(y_lo);
        let wick_bot = y_hi.max(y_lo);

        if top > wick_top {
            paint_quad(cx, wick_top, 1.0, top - wick_top, col, window);
        }
        if wick_bot > body_bot {
            paint_quad(cx, body_bot, 1.0, wick_bot - body_bot, col, window);
        }

        let left = cx - half_body;
        let is_hollow_up = hollow && bar.close > bar.open && body_w >= 3.0 && body_h >= 2.0;
        if is_hollow_up {
            paint_rect_border(left, top, body_w, body_h, 1.0, col, window);
        } else {
            paint_quad(left, top, body_w, body_h, col, window);
        }
    }
}

fn paint_ohlc_bars(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    body_w: f32,
    window: &mut Window,
) {
    let thick = if proj.step_x >= 14.0 { 2.0 } else { 1.0 };
    let tick = (body_w * 0.5).max(2.0).round();
    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i).round();
        let col = to_gpui_rgba(if bar.is_bullish() { pal.up } else { pal.down });
        let y_hi = proj.price_to_y_plot(bar.high).round();
        let y_lo = proj.price_to_y_plot(bar.low).round();
        let y_op = proj.price_to_y_plot(bar.open).round();
        let y_cl = proj.price_to_y_plot(bar.close).round();
        let top = y_hi.min(y_lo);
        let bot = y_hi.max(y_lo);
        paint_quad(cx, top, thick, (bot - top).max(1.0), col, window);
        paint_quad(cx - tick, y_op, tick, thick, col, window);
        paint_quad(cx, y_cl, tick + thick, thick, col, window);
    }
}

/// Renders TradingView High-Low range bars spanning `[bar.low, bar.high]` with crisp top/bottom caps.
fn paint_high_low_bars(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    body_w: f32,
    window: &mut Window,
) {
    let half_body = ((body_w - 1.0) * 0.5).floor();
    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i).round();
        let base_c = if bar.is_bullish() { pal.up } else { pal.down };
        let fill_c = to_gpui_rgba(Rgba8::rgba(base_c.r, base_c.g, base_c.b, 85));
        let border_c = to_gpui_rgba(Rgba8::rgba(base_c.r, base_c.g, base_c.b, 225));
        let y_hi = proj.price_to_y_plot(bar.high).round();
        let y_lo = proj.price_to_y_plot(bar.low).round();
        let top = y_hi.min(y_lo);
        let bot = y_hi.max(y_lo);
        let h = (bot - top).max(2.0);
        let left = cx - half_body;
        paint_quad(left, top, body_w, h, fill_c, window);
        paint_rect_border(left, top, body_w, h, 1.0, border_c, window);
        // Crisp TradingView High/Low horizontal caps
        paint_quad(left, top, body_w, 2.0_f32.min(h), border_c, window);
        paint_quad(left, (top + h - 2.0).max(top), body_w, 2.0_f32.min(h), border_c, window);
    }
}

fn paint_line_or_area(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    style: PriceStyle,
    window: &mut Window,
) {
    if style == PriceStyle::Area && bars.len() >= 2 {
        let mut area_b = PathBuilder::fill();
        let base_y = proj.by + proj.pad_t + proj.price_h;
        area_b.move_to(point(px(proj.bar_center_x(0)), px(base_y)));
        for (i, bar) in bars.iter().enumerate() {
            area_b.line_to(point(
                px(proj.bar_center_x(i)),
                px(proj.price_to_y_plot(bar.close)),
            ));
        }
        let last_x = proj.bar_center_x(bars.len().saturating_sub(1));
        area_b.line_to(point(px(last_x), px(base_y)));
        area_b.close();
        if let Ok(path) = area_b.build() {
            window.paint_path(
                path,
                to_gpui_rgba(Rgba8::rgba(
                    pal.accent_bright.r,
                    pal.accent_bright.g,
                    pal.accent_bright.b,
                    36,
                )),
            );
        }
    }

    let mut line_b = PathBuilder::stroke(px(1.75));
    let mut prev_y: Option<f32> = None;
    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i);
        let cy = proj.price_to_y_plot(bar.close);
        if i == 0 {
            line_b.move_to(point(px(cx), px(cy)));
        } else if style == PriceStyle::StepLine {
            if let Some(py) = prev_y {
                line_b.line_to(point(px(cx), px(py)));
            }
            line_b.line_to(point(px(cx), px(cy)));
        } else {
            line_b.line_to(point(px(cx), px(cy)));
        }
        prev_y = Some(cy);
    }
    if let Ok(path) = line_b.build() {
        window.paint_path(path, to_gpui_rgba(pal.accent_bright));
    }

    if style == PriceStyle::LineMarkers {
        let outer = to_gpui_rgba(pal.accent_bright);
        let inner = to_gpui_rgba(pal.fg_bright);
        for (i, bar) in bars.iter().enumerate() {
            let cx = proj.bar_center_x(i).round();
            let cy = proj.price_to_y_plot(bar.close).round();
            paint_quad(cx - 2.0, cy - 2.0, 4.0, 4.0, outer, window);
            paint_quad(cx - 1.0, cy - 1.0, 2.0, 2.0, inner, window);
        }
    }
}

fn paint_baseline_subsegment(
    a: (f32, f32),
    b: (f32, f32),
    base_y: f32,
    fill_col: gpui::Rgba,
    stroke: &mut PathBuilder,
    window: &mut Window,
) {
    let mut poly = PathBuilder::fill();
    poly.move_to(point(px(a.0), px(base_y)));
    poly.line_to(point(px(a.0), px(a.1)));
    poly.line_to(point(px(b.0), px(b.1)));
    poly.line_to(point(px(b.0), px(base_y)));
    poly.close();
    if let Ok(path) = poly.build() {
        window.paint_path(path, fill_col);
    }
    stroke.move_to(point(px(a.0), px(a.1)));
    stroke.line_to(point(px(b.0), px(b.1)));
}

fn paint_baseline(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    baseline_override: Option<f64>,
    window: &mut Window,
) {
    let Some(first) = bars.first() else {
        return;
    };
    let base_price = baseline_override
        .filter(|p| p.is_finite())
        .unwrap_or_else(|| {
            let mut min_c = first.close;
            let mut max_c = first.close;
            for b in bars.iter().skip(1) {
                min_c = min_c.min(b.close);
                max_c = max_c.max(b.close);
            }
            if (max_c - min_c).abs() > 1e-9 {
                0.5 * (min_c + max_c)
            } else {
                first.close
            }
        });
    let base_y = proj.price_to_y_plot(base_price);

    let mid_col = to_gpui_rgba(Rgba8::rgba(pal.fg_muted.r, pal.fg_muted.g, pal.fg_muted.b, 145));
    paint_dashed_h(proj.bx, proj.right(), base_y.round(), 4.0, 4.0, mid_col, window);

    let up_fill = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 54));
    let dn_fill = to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 54));
    let mut up_stroke = PathBuilder::stroke(px(1.85));
    let mut dn_stroke = PathBuilder::stroke(px(1.85));
    let mut has_up = false;
    let mut has_dn = false;

    for i in 1..bars.len() {
        let (Some(prev), Some(curr)) = (bars.get(i.saturating_sub(1)), bars.get(i)) else {
            continue;
        };
        let x0 = proj.bar_center_x(i.saturating_sub(1));
        let y0 = proj.price_to_y_plot(prev.close);
        let x1 = proj.bar_center_x(i);
        let y1 = proj.price_to_y_plot(curr.close);
        let d0 = prev.close - base_price;
        let d1 = curr.close - base_price;

        if (d0 >= 0.0 && d1 >= 0.0) || (d0 < 0.0 && d1 < 0.0) {
            if d0 >= 0.0 {
                paint_baseline_subsegment((x0, y0), (x1, y1), base_y, up_fill, &mut up_stroke, window);
                has_up = true;
            } else {
                paint_baseline_subsegment((x0, y0), (x1, y1), base_y, dn_fill, &mut dn_stroke, window);
                has_dn = true;
            }
        } else {
            let denom = curr.close - prev.close;
            let t = if denom.abs() > 1e-12 {
                ((base_price - prev.close) / denom).clamp(0.0, 1.0) as f32
            } else {
                0.5
            };
            let xm = x0 + (x1 - x0) * t;
            if d0 >= 0.0 {
                paint_baseline_subsegment((x0, y0), (xm, base_y), base_y, up_fill, &mut up_stroke, window);
                paint_baseline_subsegment((xm, base_y), (x1, y1), base_y, dn_fill, &mut dn_stroke, window);
            } else {
                paint_baseline_subsegment((x0, y0), (xm, base_y), base_y, dn_fill, &mut dn_stroke, window);
                paint_baseline_subsegment((xm, base_y), (x1, y1), base_y, up_fill, &mut up_stroke, window);
            }
            has_up = true;
            has_dn = true;
        }
    }

    if has_up && let Ok(path) = up_stroke.build() {
        window.paint_path(path, to_gpui_rgba(pal.up));
    }
    if has_dn && let Ok(path) = dn_stroke.build() {
        window.paint_path(path, to_gpui_rgba(pal.down));
    }
}

fn paint_columns(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    body_w: f32,
    window: &mut Window,
) {
    let half_body = ((body_w - 1.0) * 0.5).floor();
    let base_y = (proj.by + proj.pad_t + proj.price_h).round();
    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i).round();
        let y_cl = proj.price_to_y_plot(bar.close).round();
        let top = y_cl.min(base_y);
        let h = (base_y - y_cl).abs().max(1.0);
        let col = if bar.is_bullish() {
            to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 215))
        } else {
            to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 215))
        };
        paint_quad(cx - half_body, top, body_w, h, col, window);
    }
}

/// One price-level bucket inside an OHLCV Footprint candle profile.
#[derive(Debug, Clone, PartialEq)]
pub struct FootprintRow {
    pub price_low: f64,
    pub price_high: f64,
    pub buy_vol: f64,
    pub sell_vol: f64,
    pub is_poc: bool,
    pub in_value_area: bool,
}

impl FootprintRow {
    pub fn total_vol(&self) -> f64 {
        self.buy_vol + self.sell_vol
    }
}

/// Complete OHLCV price-bucket Footprint profile with true POC and 70% Value Area.
#[derive(Debug, Clone, PartialEq)]
pub struct FootprintProfile {
    pub rows: Vec<FootprintRow>,
    pub poc_index: usize,
    pub vah_index: usize,
    pub val_index: usize,
    pub total_volume: f64,
    pub delta: f64,
}

fn compute_70_pct_value_area(weights: &[f64], poc_idx: usize) -> (usize, usize) {
    let n = weights.len();
    if n == 0 {
        return (0, 0);
    }
    let poc = poc_idx.min(n.saturating_sub(1));
    let total: f64 = weights.iter().copied().sum();
    if total <= 1e-12 {
        return (poc, poc);
    }
    let target = total * 0.70;
    let mut val_idx = poc;
    let mut vah_idx = poc;
    let mut acc = weights.get(poc).copied().unwrap_or(0.0);

    while acc + 1e-9 < target && (val_idx > 0 || vah_idx + 1 < n) {
        let up1 = weights.get(vah_idx + 1).copied().unwrap_or(0.0);
        let up2 = weights.get(vah_idx + 2).copied().unwrap_or(0.0);
        let up_sum = up1 + up2;

        let dn1 = val_idx
            .checked_sub(1)
            .and_then(|i| weights.get(i))
            .copied()
            .unwrap_or(0.0);
        let dn2 = val_idx
            .checked_sub(2)
            .and_then(|i| weights.get(i))
            .copied()
            .unwrap_or(0.0);
        let dn_sum = dn1 + dn2;

        let can_up = vah_idx + 1 < n;
        let can_dn = val_idx > 0;
        if can_up && (!can_dn || up_sum >= dn_sum) {
            vah_idx = vah_idx.saturating_add(1);
            acc += weights.get(vah_idx).copied().unwrap_or(0.0);
            if acc + 1e-9 < target && vah_idx + 1 < n {
                vah_idx = vah_idx.saturating_add(1);
                acc += weights.get(vah_idx).copied().unwrap_or(0.0);
            }
        } else if can_dn {
            val_idx = val_idx.saturating_sub(1);
            acc += weights.get(val_idx).copied().unwrap_or(0.0);
            if acc + 1e-9 < target && val_idx > 0 {
                val_idx = val_idx.saturating_sub(1);
                acc += weights.get(val_idx).copied().unwrap_or(0.0);
            }
        } else {
            break;
        }
    }
    (val_idx, vah_idx)
}

/// Computes an honest pure-OHLCV Footprint volume distribution across `num_rows` price buckets
/// using the 3-leg intrabar price path (`open -> ext1 -> ext2 -> close`), conserving `bar.volume`,
/// plus exact Point of Control (POC) and 70% Value Area (`VAL..=VAH`).
pub fn compute_bar_footprint(bar: &Bar, num_rows: usize) -> FootprintProfile {
    let n = num_rows.max(1);
    let vol = if bar.volume.is_finite() && bar.volume > 0.0 {
        bar.volume
    } else {
        0.0
    };
    let span = (bar.high - bar.low).max(0.0);
    let step = if span > 1e-12 {
        span / (n as f64)
    } else {
        0.0
    };

    let mut rows: Vec<FootprintRow> = (0..n)
        .map(|r| {
            let p_lo = bar.low + (r as f64) * step;
            let p_hi = if r + 1 == n {
                bar.high
            } else {
                bar.low + ((r + 1) as f64) * step
            };
            FootprintRow {
                price_low: p_lo,
                price_high: p_hi,
                buy_vol: 0.0,
                sell_vol: 0.0,
                is_poc: false,
                in_value_area: false,
            }
        })
        .collect();

    // 3-leg OHLC path decomposition (bullish: O->L->H->C; bearish: O->H->L->C)
    let legs: [(f64, f64); 3] = if bar.close >= bar.open {
        [(bar.open, bar.low), (bar.low, bar.high), (bar.high, bar.close)]
    } else {
        [(bar.open, bar.high), (bar.high, bar.low), (bar.low, bar.close)]
    };
    let total_path: f64 = legs.iter().map(|(a, b)| (b - a).abs()).sum();

    if span <= 1e-12 || total_path <= 1e-12 {
        if let Some(first) = rows.first_mut() {
            first.buy_vol = vol * 0.5;
            first.sell_vol = vol * 0.5;
        }
    } else {
        for (start, end) in legs {
            let leg_len = (end - start).abs();
            if leg_len <= 1e-12 {
                continue;
            }
            let leg_vol = vol * (leg_len / total_path);
            let is_buy = end > start;
            let seg_lo = start.min(end);
            let seg_hi = start.max(end);
            for row in &mut rows {
                let ov_lo = seg_lo.max(row.price_low);
                let ov_hi = seg_hi.min(row.price_high);
                let overlap = (ov_hi - ov_lo).max(0.0);
                if overlap > 0.0 {
                    let contrib = leg_vol * (overlap / leg_len);
                    if is_buy {
                        row.buy_vol += contrib;
                    } else {
                        row.sell_vol += contrib;
                    }
                }
            }
        }
    }

    let totals: Vec<f64> = rows.iter().map(FootprintRow::total_vol).collect();
    let mid_price = (bar.open + bar.close) * 0.5;
    let mut poc_index = 0_usize;
    let mut best_vol = -1.0_f64;
    let mut best_mid_dist = f64::INFINITY;
    for (idx, row) in rows.iter().enumerate() {
        let tv = row.total_vol();
        let center = (row.price_low + row.price_high) * 0.5;
        let dist = (center - mid_price).abs();
        if tv > best_vol + 1e-12 || ((tv - best_vol).abs() <= 1e-12 && dist < best_mid_dist) {
            best_vol = tv;
            best_mid_dist = dist;
            poc_index = idx;
        }
    }

    let (val_index, vah_index) = compute_70_pct_value_area(&totals, poc_index);
    let mut delta = 0.0_f64;
    for (idx, row) in rows.iter_mut().enumerate() {
        row.is_poc = idx == poc_index;
        row.in_value_area = idx >= val_index && idx <= vah_index;
        delta += row.buy_vol - row.sell_vol;
    }

    FootprintProfile {
        rows,
        poc_index,
        vah_index,
        val_index,
        total_volume: vol,
        delta,
    }
}

fn format_compact_vol(v: f64) -> String {
    let abs = v.abs();
    if abs >= 1_000_000.0 {
        format!("{:.1}M", v / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1}K", v / 1_000.0)
    } else if abs >= 10.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

fn paint_footprint(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    max_vol: f64,
    body_w: f32,
    window: &mut Window,
) {
    let max_micro_w = (proj.step_x * 0.44).max(2.0);
    let poc_ring = to_gpui_rgba(Rgba8::rgba(
        pal.flare_warm.r,
        pal.flare_warm.g,
        pal.flare_warm.b,
        235,
    ));

    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i).round();
        let y_hi = proj.price_to_y_plot(bar.high).round();
        let y_lo = proj.price_to_y_plot(bar.low).round();
        let y_op = proj.price_to_y_plot(bar.open).round();
        let y_cl = proj.price_to_y_plot(bar.close).round();
        let top = y_op.min(y_cl);
        let bot = y_op.max(y_cl);
        let body_h = (bot - top).max(1.0);
        let range_top = y_hi.min(y_lo);
        let range_bot = y_hi.max(y_lo);
        let range_h = (range_bot - range_top).max(2.0);

        let col = if bar.is_bullish() { pal.up } else { pal.down };
        let spine_col = to_gpui_rgba(Rgba8::rgba(col.r, col.g, col.b, 165));
        paint_quad(cx, range_top, 1.0, range_h, spine_col, window);

        let num_rows = ((range_h / 5.0).floor().clamp(4.0, 12.0)) as usize;
        let profile = compute_bar_footprint(bar, num_rows);
        let max_side_vol = profile
            .rows
            .iter()
            .map(|r| r.buy_vol.max(r.sell_vol))
            .fold(1e-9_f64, f64::max);
        let bar_vol_scale = ((bar.volume / max_vol.max(1e-9)).clamp(0.20, 1.0)).sqrt();

        for row in &profile.rows {
            let y0 = proj.price_to_y_plot(row.price_high).round();
            let y1 = proj.price_to_y_plot(row.price_low).round();
            let row_top = y0.min(y1);
            let row_h = ((y1 - y0).abs() - 1.0).max(1.5);

            let buy_frac = (row.buy_vol / max_side_vol).clamp(0.0, 1.0) * bar_vol_scale;
            let sell_frac = (row.sell_vol / max_side_vol).clamp(0.0, 1.0) * bar_vol_scale;
            let buy_w = if row.buy_vol > 1e-9 {
                ((buy_frac as f32) * max_micro_w).round().max(1.0)
            } else {
                0.0
            };
            let sell_w = if row.sell_vol > 1e-9 {
                ((sell_frac as f32) * max_micro_w).round().max(1.0)
            } else {
                0.0
            };

            let base_alpha = if row.in_value_area { 185_u8 } else { 105_u8 };
            let buy_alpha = if row.buy_vol > row.sell_vol * 2.0 {
                235
            } else {
                base_alpha
            };
            let sell_alpha = if row.sell_vol > row.buy_vol * 2.0 {
                235
            } else {
                base_alpha
            };

            if buy_w > 0.0 {
                paint_quad(
                    cx + 1.0,
                    row_top,
                    buy_w,
                    row_h,
                    to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, buy_alpha)),
                    window,
                );
            }
            if sell_w > 0.0 {
                paint_quad(
                    cx - sell_w,
                    row_top,
                    sell_w,
                    row_h,
                    to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, sell_alpha)),
                    window,
                );
            }
            if row.is_poc {
                let poc_left = cx - sell_w.max(3.0);
                let poc_w = sell_w.max(3.0) + 1.0 + buy_w.max(3.0);
                paint_rect_border(poc_left, row_top, poc_w, row_h.max(2.5), 1.0, poc_ring, window);
            }
            if proj.step_x >= 44.0 && row_h >= 10.0 {
                let cell_txt = format!(
                    "{}x{}",
                    format_compact_vol(row.sell_vol),
                    format_compact_vol(row.buy_vol)
                );
                paint_canvas_text(
                    &cell_txt,
                    cx - max_micro_w * 0.85,
                    row_top,
                    8.5,
                    to_gpui_rgba(pal.fg_bright),
                    window,
                );
            }
        }

        // Hollow candlestick frame around body
        let frame_w = body_w.max(3.0);
        let frame_half = ((frame_w - 1.0) * 0.5).floor();
        let frame_col = to_gpui_rgba(Rgba8::rgba(col.r, col.g, col.b, 220));
        paint_rect_border(cx - frame_half, top, frame_w, body_h, 1.0, frame_col, window);
    }
}

/// One price-level bin inside a session TPO (Market Profile) distribution.
#[derive(Debug, Clone, PartialEq)]
pub struct TpoBin {
    pub price_low: f64,
    pub price_high: f64,
    pub letters: String,
    pub volume: f64,
    pub is_poc: bool,
    pub in_value_area: bool,
}

/// Complete session TPO / Market Profile with TPO letters, POC, 70% Value Area (`VAL..VAH`), and Initial Balance.
#[derive(Debug, Clone, PartialEq)]
pub struct TpoProfile {
    pub start_bar: usize,
    pub end_bar: usize,
    pub session_label: String,
    pub bins: Vec<TpoBin>,
    pub poc_index: usize,
    pub vah_index: usize,
    pub val_index: usize,
    pub poc_price: f64,
    pub vah_price: f64,
    pub val_price: f64,
    pub ib_high: f64,
    pub ib_low: f64,
}

const TPO_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn session_bucket_key_and_label(time_ms: i64, bucket_secs: i64) -> (i64, String) {
    let bucket_ms = (bucket_secs.max(60)) * 1_000;
    let key = time_ms.div_euclid(bucket_ms);
    let day = time_ms.div_euclid(86_400_000);
    let (_, month, dom) = civil_from_days(day);
    let label = if bucket_secs < 86_400 {
        let secs = time_ms.div_euclid(1_000).rem_euclid(86_400);
        let hh = (secs / bucket_secs) * (bucket_secs / 3_600).max(1);
        format!("{} {dom} {hh:02}h", month_abbrev(month))
    } else {
        format!("{} {dom}", month_abbrev(month))
    };
    (key, label)
}

/// Groups bars into real UTC sessions and computes Market Profile TPO letters, POC,
/// true 70% Value Area (CME two-row expansion), and Initial Balance (first 2 periods).
pub fn compute_tpo_profiles(bars: &[Bar], num_bins: usize) -> Vec<TpoProfile> {
    if bars.is_empty() {
        return Vec::new();
    }
    let bins_n = num_bins.clamp(4, 48);

    // Choose session granularity based on the real UTC span of visible bars
    let distinct_days: std::collections::BTreeSet<i64> = bars
        .iter()
        .map(|b| b.time_ms.div_euclid(86_400_000))
        .collect();
    let bucket_secs: i64 = if distinct_days.len() <= 1 {
        let span_secs = bars
            .first()
            .zip(bars.last())
            .map_or(0, |(a, b)| (b.time_ms - a.time_ms).max(0) / 1_000);
        if span_secs >= 14_400 { 14_400 } else { 3_600 }
    } else if distinct_days.len() <= 12 {
        86_400
    } else {
        86_400 * 7
    };

    // Partition contiguous bars by real UTC session key
    let mut ranges: Vec<(usize, usize, String)> = Vec::new();
    let mut cur_start = 0_usize;
    let (mut cur_key, mut cur_label) = bars
        .first()
        .map_or((0, String::new()), |b| {
            session_bucket_key_and_label(b.time_ms, bucket_secs)
        });
    for (idx, bar) in bars.iter().enumerate().skip(1) {
        let (k, lbl) = session_bucket_key_and_label(bar.time_ms, bucket_secs);
        if k != cur_key {
            ranges.push((cur_start, idx, cur_label));
            cur_start = idx;
            cur_key = k;
            cur_label = lbl;
        }
    }
    ranges.push((cur_start, bars.len(), cur_label));

    let mut profiles = Vec::with_capacity(ranges.len());
    for (start_bar, end_bar, session_label) in ranges {
        let Some(slice) = bars.get(start_bar..end_bar) else {
            continue;
        };
        let Some((s_low, s_high)) = BarSeries::price_bounds(slice) else {
            continue;
        };
        let span = (s_high - s_low).max(1e-6);
        let step = span / (bins_n as f64);

        let mut bins: Vec<TpoBin> = (0..bins_n)
            .map(|b_idx| TpoBin {
                price_low: s_low + (b_idx as f64) * step,
                price_high: if b_idx + 1 == bins_n {
                    s_high
                } else {
                    s_low + ((b_idx + 1) as f64) * step
                },
                letters: String::new(),
                volume: 0.0,
                is_poc: false,
                in_value_area: false,
            })
            .collect();

        for (period_idx, bar) in slice.iter().enumerate() {
            let letter = TPO_ALPHABET
                .get(period_idx % TPO_ALPHABET.len())
                .copied()
                .map_or('A', char::from);
            let bar_span = (bar.high - bar.low).max(1e-9);
            let bar_vol = if bar.volume.is_finite() && bar.volume > 0.0 {
                bar.volume
            } else {
                0.0
            };
            for bin in &mut bins {
                if bar.high >= bin.price_low && bar.low <= bin.price_high {
                    bin.letters.push(letter);
                    let overlap = (bar.high.min(bin.price_high) - bar.low.max(bin.price_low)).max(0.0);
                    bin.volume += bar_vol * (overlap / bar_span).clamp(0.0, 1.0);
                }
            }
        }

        // POC = bin with highest TPO count (tie-breaking by volume, then closest to session midpoint)
        let session_mid = (s_low + s_high) * 0.5;
        let mut poc_index = 0_usize;
        let mut best_count = 0_usize;
        let mut best_vol = -1.0_f64;
        let mut best_mid_dist = f64::INFINITY;
        for (idx, bin) in bins.iter().enumerate() {
            let cnt = bin.letters.len();
            let center = (bin.price_low + bin.price_high) * 0.5;
            let dist = (center - session_mid).abs();
            let better = cnt > best_count
                || (cnt == best_count && bin.volume > best_vol + 1e-9)
                || (cnt == best_count && (bin.volume - best_vol).abs() <= 1e-9 && dist < best_mid_dist);
            if better {
                best_count = cnt;
                best_vol = bin.volume;
                best_mid_dist = dist;
                poc_index = idx;
            }
        }

        let weights: Vec<f64> = bins.iter().map(|b| b.letters.len() as f64).collect();
        let (val_index, vah_index) = compute_70_pct_value_area(&weights, poc_index);
        for (idx, bin) in bins.iter_mut().enumerate() {
            bin.is_poc = idx == poc_index;
            bin.in_value_area = idx >= val_index && idx <= vah_index;
        }

        let poc_price = bins
            .get(poc_index)
            .map_or(session_mid, |b| (b.price_low + b.price_high) * 0.5);
        let vah_price = bins.get(vah_index).map_or(s_high, |b| b.price_high);
        let val_price = bins.get(val_index).map_or(s_low, |b| b.price_low);
        let ib_slice = slice.get(..slice.len().min(2)).unwrap_or(slice);
        let (ib_low, ib_high) = BarSeries::price_bounds(ib_slice).unwrap_or((s_low, s_high));

        profiles.push(TpoProfile {
            start_bar,
            end_bar,
            session_label,
            bins,
            poc_index,
            vah_index,
            val_index,
            poc_price,
            vah_price,
            val_price,
            ib_high,
            ib_low,
        });
    }
    profiles
}

fn paint_tpo(proj: &ChartProj, bars: &[Bar], pal: ThemePalette, window: &mut Window) {
    if bars.is_empty() {
        return;
    }
    const TPO_BINS: usize = 18;
    let profiles = compute_tpo_profiles(bars, TPO_BINS);
    let divider_col = to_gpui_rgba(Rgba8::rgba(
        pal.border_strong.r,
        pal.border_strong.g,
        pal.border_strong.b,
        105,
    ));
    let va_band_col = to_gpui_rgba(Rgba8::rgba(
        pal.accent_bright.r,
        pal.accent_bright.g,
        pal.accent_bright.b,
        20,
    ));
    let va_edge_col = to_gpui_rgba(Rgba8::rgba(
        pal.accent_bright.r,
        pal.accent_bright.g,
        pal.accent_bright.b,
        155,
    ));
    let poc_line_col = to_gpui_rgba(Rgba8::rgba(
        pal.flare_warm.r,
        pal.flare_warm.g,
        pal.flare_warm.b,
        230,
    ));
    let ib_col = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 200));
    let pill_bg = to_gpui_rgba(Rgba8::rgba(pal.bg.r, pal.bg.g, pal.bg.b, 210));

    for profile in &profiles {
        let cluster_x = (proj.bx + (profile.start_bar as f32) * proj.step_x).round();
        let cluster_w = (((profile.end_bar.saturating_sub(profile.start_bar)) as f32) * proj.step_x)
            .max(6.0);
        paint_quad(
            cluster_x,
            proj.by + proj.pad_t,
            1.0,
            proj.price_h,
            divider_col,
            window,
        );

        // 70% Value Area shaded band + VAH / VAL dashed edges
        let y_vah = proj.price_to_y_plot(profile.vah_price).round();
        let y_val = proj.price_to_y_plot(profile.val_price).round();
        let va_top = y_vah.min(y_val);
        let va_h = (y_vah - y_val).abs().max(1.0);
        paint_quad(cluster_x + 1.0, va_top, (cluster_w - 2.0).max(1.0), va_h, va_band_col, window);
        paint_dashed_h(cluster_x + 1.0, cluster_x + cluster_w - 1.0, y_vah, 3.0, 3.0, va_edge_col, window);
        paint_dashed_h(cluster_x + 1.0, cluster_x + cluster_w - 1.0, y_val, 3.0, 3.0, va_edge_col, window);

        // Initial Balance (first 2 periods) vertical bracket on session left edge
        let y_ib_h = proj.price_to_y_plot(profile.ib_high).round();
        let y_ib_l = proj.price_to_y_plot(profile.ib_low).round();
        paint_quad(
            cluster_x + 1.0,
            y_ib_h.min(y_ib_l),
            2.0,
            (y_ib_h - y_ib_l).abs().max(2.0),
            ib_col,
            window,
        );

        let max_cnt = profile
            .bins
            .iter()
            .map(|b| b.letters.len())
            .max()
            .unwrap_or(1)
            .max(1);
        let cell_stride = ((cluster_w - 5.0) / (max_cnt as f32)).clamp(2.5, 11.0);
        let cell_w = (cell_stride - 1.0).max(1.5);

        for bin in &profile.bins {
            if bin.letters.is_empty() {
                continue;
            }
            let y0 = proj.price_to_y_plot(bin.price_high).round();
            let y1 = proj.price_to_y_plot(bin.price_low).round();
            let top = y0.min(y1);
            let h = ((y0 - y1).abs() - 1.0).max(2.0);

            let col = if bin.is_poc {
                to_gpui_rgba(Rgba8::rgba(
                    pal.flare_warm.r,
                    pal.flare_warm.g,
                    pal.flare_warm.b,
                    225,
                ))
            } else if bin.in_value_area {
                to_gpui_rgba(Rgba8::rgba(
                    pal.accent_bright.r,
                    pal.accent_bright.g,
                    pal.accent_bright.b,
                    185,
                ))
            } else {
                to_gpui_rgba(Rgba8::rgba(pal.accent.r, pal.accent.g, pal.accent.b, 110))
            };

            let draw_letters = cell_stride >= 7.5 && h >= 9.0;
            for (k, ch) in bin.letters.chars().enumerate() {
                let tx = cluster_x + 4.0 + (k as f32) * cell_stride;
                if tx + cell_w > cluster_x + cluster_w {
                    break;
                }
                paint_quad(tx, top, cell_w, h, col, window);
                if draw_letters {
                    let mut buf = [0_u8; 4];
                    let s = ch.encode_utf8(&mut buf);
                    paint_canvas_text(
                        s,
                        tx + 1.0,
                        top,
                        8.5,
                        to_gpui_rgba(pal.bg),
                        window,
                    );
                }
            }
        }

        // POC horizontal line across session
        let y_poc = proj.price_to_y_plot(profile.poc_price).round();
        paint_quad(cluster_x + 1.0, y_poc, (cluster_w - 2.0).max(1.0), 1.5, poc_line_col, window);

        // Session header & POC/VAH/VAL micro-labels when session width allows
        if cluster_w >= 46.0 {
            paint_canvas_text(
                &profile.session_label,
                cluster_x + 4.0,
                proj.by + proj.pad_t + 2.0,
                9.5,
                to_gpui_rgba(pal.fg_soft),
                window,
            );
        }
        if cluster_w >= 72.0 {
            let poc_lbl = format!("POC {}", format_price(profile.poc_price));
            paint_canvas_label_pill(
                proj,
                &poc_lbl,
                cluster_x + 4.0,
                y_poc - 14.0,
                9.0,
                pill_bg,
                poc_line_col,
                poc_line_col,
                window,
            );
        }
    }
}

fn paint_compare_overlays(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    data_compares: &[CompareOverlay],
    extra_compares: &[CompareOverlay],
    window: &mut Window,
) {
    if data_compares.is_empty() && extra_compares.is_empty() {
        return;
    }
    let ref_main = price_scale_base(bars);
    if !ref_main.is_finite() || ref_main.abs() <= 1e-12 {
        return;
    }

    // Subtle TradingView 0.00% baseline when normalized to Same % Scale
    if proj.scale_mode == PriceScaleMode::Percent {
        let y0 = proj.price_to_y_plot(ref_main).round();
        let zero_col = to_gpui_rgba(Rgba8::rgba(pal.fg_muted.r, pal.fg_muted.g, pal.fg_muted.b, 125));
        paint_dashed_h(proj.bx, proj.right(), y0, 3.0, 4.0, zero_col, window);
    }

    let n = bars.len();
    let mut tag_rows: Vec<(f32, String, u32)> = Vec::new();
    for cmp in data_compares.iter().chain(extra_compares.iter()) {
        let tail_start = cmp.closes.len().saturating_sub(n);
        let Some(slice) = cmp.closes.get(tail_start..) else {
            continue;
        };
        let Some(ref_cmp) = slice
            .first()
            .copied()
            .filter(|v| v.is_finite() && v.abs() > 1e-12)
        else {
            continue;
        };
        let offset = n.saturating_sub(slice.len());
        let mut pb = PathBuilder::stroke(px(1.5));
        let mut has_seg = false;
        let mut last_y: Option<f32> = None;
        let mut last_c: Option<f64> = None;
        for (j, &c) in slice.iter().enumerate() {
            if !c.is_finite() {
                continue;
            }
            let norm_p = ref_main * (c / ref_cmp);
            let cx = proj.bar_center_x(offset + j);
            let cy = proj.price_to_y_plot(norm_p);
            if j == 0 {
                pb.move_to(point(px(cx), px(cy)));
            } else {
                pb.line_to(point(px(cx), px(cy)));
                has_seg = true;
            }
            last_y = Some(cy);
            last_c = Some(c);
        }
        if has_seg && let Ok(path) = pb.build() {
            window.paint_path(path, hex_color_alpha(cmp.color_hex, 230));
        }
        if let (Some(ly), Some(lc)) = (last_y, last_c) {
            let pct = ((lc - ref_cmp) / ref_cmp) * 100.0;
            let tag = if pct.abs() < 0.005 {
                format!("{} 0.00%", cmp.label)
            } else {
                format!("{} {pct:+.2}%", cmp.label)
            };
            tag_rows.push((ly, tag, cmp.color_hex));
        }
    }

    // Paint non-overlapping per-compare last-price `%` tags aligned along the right Y-axis edge
    tag_rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut prev_tag_y = proj.by - 20.0;
    let txt_col = to_gpui_rgba(Rgba8::rgba(255, 255, 255, 250));
    for (raw_y, tag, color_hex) in tag_rows {
        let y = (raw_y - 8.0).max(prev_tag_y + 16.0);
        let approx_w = (tag.len() as f32) * 5.8 + 12.0;
        let bg = hex_color_alpha(color_hex, 225);
        let border = hex_color_alpha(color_hex, 255);
        paint_canvas_label_pill(
            proj,
            &tag,
            proj.right() - approx_w - 3.0,
            y,
            9.0,
            bg,
            border,
            txt_col,
            window,
        );
        prev_tag_y = y;
    }
}

fn paint_session_breaks(
    proj: &ChartProj,
    bars: &[Bar],
    timeframe: Timeframe,
    timezone_offset_mins: i32,
    pal: ThemePalette,
    window: &mut Window,
) {
    let indices = find_session_break_indices(bars, timeframe, timezone_offset_mins);
    if indices.is_empty() {
        return;
    }
    let col = to_gpui_rgba(Rgba8::rgba(
        pal.accent.r,
        pal.accent.g,
        pal.accent.b,
        88,
    ));
    for idx in indices {
        let gx = (proj.bx + (idx as f32) * proj.step_x).round();
        if gx > proj.bx + 2.0 && gx < proj.right() - 2.0 {
            paint_dashed_v(gx, proj.by, proj.bottom(), 3.0, 5.0, col, window);
        }
    }
}

fn paint_vpvr(proj: &ChartProj, bars: &[Bar], pal: ThemePalette, window: &mut Window) {
    let Some(profile) = compute_vpvr(bars, 32) else {
        return;
    };
    if profile.max_bin_volume <= 1e-12 {
        return;
    }
    let max_bar_w = (proj.bw * 0.22).clamp(24.0, 180.0);
    let right_edge = (proj.right() - 2.0).round();

    // Subtle 70% Value Area translucent region + VAH / VAL dashed markers on right edge
    let y_vah = proj.price_to_y_plot(profile.vah_price).round();
    let y_val = proj.price_to_y_plot(profile.val_price).round();
    let va_top = y_vah.min(y_val);
    let va_h = (y_vah - y_val).abs().max(1.0);
    let va_tint = to_gpui_rgba(Rgba8::rgba(
        pal.accent_bright.r,
        pal.accent_bright.g,
        pal.accent_bright.b,
        14,
    ));
    let va_edge = to_gpui_rgba(Rgba8::rgba(
        pal.accent_bright.r,
        pal.accent_bright.g,
        pal.accent_bright.b,
        115,
    ));
    paint_quad(right_edge - max_bar_w, va_top, max_bar_w, va_h, va_tint, window);
    paint_dashed_h(right_edge - max_bar_w, right_edge, y_vah, 3.0, 3.0, va_edge, window);
    paint_dashed_h(right_edge - max_bar_w, right_edge, y_val, 3.0, 3.0, va_edge, window);

    for bin in &profile.bins {
        let tv = bin.total_volume();
        if tv <= 1e-12 {
            continue;
        }
        let y0 = proj.price_to_y_plot(bin.price_high).round();
        let y1 = proj.price_to_y_plot(bin.price_low).round();
        let row_top = y0.min(y1);
        let row_h = ((y1 - y0).abs() - 1.0).max(1.5);
        let total_w = (((tv / profile.max_bin_volume) as f32) * max_bar_w)
            .round()
            .max(1.0);
        let up_frac = (bin.up_volume / tv).clamp(0.0, 1.0) as f32;
        let up_w = (total_w * up_frac).round();
        let dn_w = (total_w - up_w).max(0.0);

        let alpha = if bin.is_poc {
            165_u8
        } else if bin.in_value_area {
            120_u8
        } else {
            58_u8
        };
        let up_col = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, alpha));
        let dn_col = to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, alpha));
        if dn_w > 0.0 {
            paint_quad(right_edge - dn_w, row_top, dn_w, row_h, dn_col, window);
        }
        if up_w > 0.0 {
            paint_quad(right_edge - dn_w - up_w, row_top, up_w, row_h, up_col, window);
        }
    }

    // Crisp horizontal Point of Control (POC) line + label
    let y_poc = proj.price_to_y_plot(profile.poc_price).round();
    let poc_col = to_gpui_rgba(Rgba8::rgba(
        pal.flare_warm.r,
        pal.flare_warm.g,
        pal.flare_warm.b,
        215,
    ));
    paint_quad(proj.bx, y_poc, proj.bw, 1.5, poc_col, window);
    let poc_lbl = format!("POC {}", format_price(profile.poc_price));
    let pill_bg = to_gpui_rgba(Rgba8::rgba(pal.bg.r, pal.bg.g, pal.bg.b, 215));
    let approx_w = (poc_lbl.len() as f32) * 5.8 + 12.0;
    paint_canvas_label_pill(
        proj,
        &poc_lbl,
        right_edge - approx_w - 4.0,
        y_poc - 15.0,
        9.0,
        pill_bg,
        poc_col,
        poc_col,
        window,
    );
}

fn paint_indicator_clouds(
    proj: &ChartProj,
    clouds: &[IndicatorCloud],
    window: &mut Window,
) {
    for cloud in clouds {
        let len = cloud.upper.len().min(cloud.lower.len());
        if len < 2 {
            continue;
        }
        let bull_col = hex_color_alpha(cloud.bull_color_hex, cloud.alpha);
        let bear_col = hex_color_alpha(cloud.bear_color_hex, cloud.alpha);
        let fill_poly = |pts: &[(f32, f32)], col: gpui::Rgba, w: &mut Window| {
            let mut pb = PathBuilder::fill();
            for (idx, &(x, y)) in pts.iter().enumerate() {
                if idx == 0 {
                    pb.move_to(point(px(x), px(y)));
                } else {
                    pb.line_to(point(px(x), px(y)));
                }
            }
            pb.close();
            if let Ok(path) = pb.build() {
                w.paint_path(path, col);
            }
        };

        for i in 1..len {
            let (Some(u0), Some(l0), Some(u1), Some(l1)) = (
                cloud.upper.get(i - 1).and_then(|v| *v).filter(|v| v.is_finite()),
                cloud.lower.get(i - 1).and_then(|v| *v).filter(|v| v.is_finite()),
                cloud.upper.get(i).and_then(|v| *v).filter(|v| v.is_finite()),
                cloud.lower.get(i).and_then(|v| *v).filter(|v| v.is_finite()),
            ) else {
                continue;
            };
            let x0 = proj.bar_center_x(i - 1);
            let x1 = proj.bar_center_x(i);
            let yu0 = proj.price_to_y_plot(u0);
            let yl0 = proj.price_to_y_plot(l0);
            let yu1 = proj.price_to_y_plot(u1);
            let yl1 = proj.price_to_y_plot(l1);
            let d0 = u0 - l0;
            let d1 = u1 - l1;

            if (d0 >= 0.0 && d1 >= 0.0) || (d0 <= 0.0 && d1 <= 0.0) {
                let col = if d0 >= 0.0 && d1 >= 0.0 { bull_col } else { bear_col };
                fill_poly(&[(x0, yu0), (x1, yu1), (x1, yl1), (x0, yl0)], col, window);
            } else {
                // Exact Ichimoku Kumo crossover twist split into two clean triangles
                let denom = d0 - d1;
                let t = if denom.abs() > 1e-12 {
                    (d0 / denom).clamp(0.0, 1.0) as f32
                } else {
                    0.5
                };
                let xm = x0 + (x1 - x0) * t;
                let ym = yu0 + (yu1 - yu0) * t;
                let left_col = if d0 >= 0.0 { bull_col } else { bear_col };
                let right_col = if d1 >= 0.0 { bull_col } else { bear_col };
                fill_poly(&[(x0, yu0), (xm, ym), (x0, yl0)], left_col, window);
                fill_poly(&[(xm, ym), (x1, yu1), (x1, yl1)], right_col, window);
            }
        }
    }
}

fn paint_high_low_markers(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    window: &mut Window,
) {
    let Some(((hi_idx, hi_val), (lo_idx, lo_val))) = visible_high_low_bars(bars) else {
        return;
    };
    let base_price = price_scale_base(bars);
    let pill_bg = to_gpui_rgba(Rgba8::rgba(pal.bg.r, pal.bg.g, pal.bg.b, 225));
    let up_col = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 235));
    let dn_col = to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 235));
    let mid_x = proj.bx + proj.bw * 0.5;

    let hi_x = proj.bar_center_x(hi_idx).round();
    let hi_y = proj.price_to_y_plot(hi_val).round();
    let hi_lbl = format!("H {}", format_scale_price(hi_val, base_price, proj.scale_mode));
    let hi_approx_w = (hi_lbl.len() as f32) * 5.8 + 12.0;
    let (hi_tick_x0, hi_tick_x1, hi_pill_x) = if hi_x > mid_x {
        (hi_x - 16.0, hi_x, hi_x - 18.0 - hi_approx_w)
    } else {
        (hi_x, hi_x + 16.0, hi_x + 18.0)
    };
    paint_dashed_h(hi_tick_x0, hi_tick_x1, hi_y, 2.0, 2.0, up_col, window);
    paint_canvas_label_pill(
        proj,
        &hi_lbl,
        hi_pill_x,
        hi_y - 8.0,
        9.0,
        pill_bg,
        up_col,
        up_col,
        window,
    );

    let lo_x = proj.bar_center_x(lo_idx).round();
    let lo_y = proj.price_to_y_plot(lo_val).round();
    let lo_lbl = format!("L {}", format_scale_price(lo_val, base_price, proj.scale_mode));
    let lo_approx_w = (lo_lbl.len() as f32) * 5.8 + 12.0;
    let (lo_tick_x0, lo_tick_x1, lo_pill_x) = if lo_x > mid_x {
        (lo_x - 16.0, lo_x, lo_x - 18.0 - lo_approx_w)
    } else {
        (lo_x, lo_x + 16.0, lo_x + 18.0)
    };
    paint_dashed_h(lo_tick_x0, lo_tick_x1, lo_y, 2.0, 2.0, dn_col, window);
    paint_canvas_label_pill(
        proj,
        &lo_lbl,
        lo_pill_x,
        lo_y - 8.0,
        9.0,
        pill_bg,
        dn_col,
        dn_col,
        window,
    );
}

fn paint_bid_ask_lines(
    proj: &ChartProj,
    data: &CanvasPaintData,
    options: &ChartPaintOptions,
    pal: ThemePalette,
    window: &mut Window,
) {
    if !options.show_bid_ask_lines && !data.chart_settings.show_bid_ask {
        return;
    }
    let (bid_opt, ask_opt) = if let Some((bid, ask)) = options.bid_ask {
        (
            (bid.is_finite() && bid > 0.0).then_some(bid),
            (ask.is_finite() && ask > 0.0).then_some(ask),
        )
    } else if let Some(depth) = &data.depth {
        (
            depth.bids.iter().map(|l| l.price).max_by(f64::total_cmp),
            depth.asks.iter().map(|l| l.price).min_by(f64::total_cmp),
        )
    } else {
        (None, None)
    };

    let base_price = price_scale_base(&data.bars);
    let pill_bg = to_gpui_rgba(Rgba8::rgba(pal.bg.r, pal.bg.g, pal.bg.b, 220));
    let mut ask_tag_y: Option<f32> = None;

    if let Some(best_ask) = ask_opt
        && best_ask >= proj.min_p
        && best_ask <= proj.max_p
    {
        let y_ask = proj.price_to_y_plot(best_ask).round();
        let col = to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 175));
        paint_dashed_h(proj.bx, proj.right(), y_ask, 4.0, 4.0, col, window);
        let lbl = format!("ASK {}", format_scale_price(best_ask, base_price, proj.scale_mode));
        let approx_w = (lbl.len() as f32) * 5.8 + 12.0;
        let ty = y_ask - 14.0;
        paint_canvas_label_pill(
            proj,
            &lbl,
            proj.right() - approx_w - 4.0,
            ty,
            8.5,
            pill_bg,
            col,
            col,
            window,
        );
        ask_tag_y = Some(ty);
    }

    if let Some(best_bid) = bid_opt
        && best_bid >= proj.min_p
        && best_bid <= proj.max_p
    {
        let y_bid = proj.price_to_y_plot(best_bid).round();
        let col = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 175));
        paint_dashed_h(proj.bx, proj.right(), y_bid, 4.0, 4.0, col, window);
        let lbl = format!("BID {}", format_scale_price(best_bid, base_price, proj.scale_mode));
        let approx_w = (lbl.len() as f32) * 5.8 + 12.0;
        let mut ty = y_bid + 2.0;
        if let Some(ay) = ask_tag_y
            && (ty - ay).abs() < 15.0
        {
            ty = ay + 15.0;
        }
        paint_canvas_label_pill(
            proj,
            &lbl,
            proj.right() - approx_w - 4.0,
            ty,
            8.5,
            pill_bg,
            col,
            col,
            window,
        );
    }
}

fn paint_measure_box(
    proj: &ChartProj,
    data: &CanvasPaintData,
    m: MeasureBox,
    options: &ChartPaintOptions,
    window: &mut Window,
) {
    let Some(summary) = compute_measure_box_summary(data, m, options) else {
        return;
    };
    let n = data.bars.len();
    let s_idx = m.start_bar_idx.min(n.saturating_sub(1));
    let e_idx = m.end_bar_idx.min(n.saturating_sub(1));
    let a = (proj.bar_center_x(s_idx), proj.price_to_y(m.start_price));
    let c = (proj.bar_center_x(e_idx), proj.price_to_y(m.end_price));
    let hex: u32 = if summary.is_up { 0x2962FF } else { 0xF23645 };

    let x0 = a.0.min(c.0).clamp(proj.bx, proj.right());
    let x1 = a.0.max(c.0).clamp(proj.bx, proj.right());
    let y0 = a.1.min(c.1).clamp(proj.by, proj.bottom());
    let y1 = a.1.max(c.1).clamp(proj.by, proj.bottom());
    let w = (x1 - x0).max(2.0);
    let h = (y1 - y0).max(2.0);

    paint_quad(x0, y0, w, h, hex_color_alpha(hex, 46), window);
    let edge = hex_color_alpha(hex, 225);
    paint_rect_border(x0, y0, w, h, 1.25, edge, window);
    paint_double_arrows_in_box(x0, y0, x0 + w, y0 + h, edge, window);
    paint_anchor(proj, a, edge, window);
    paint_anchor(proj, c, edge, window);

    // Floating 2-line TradingView measure badge (ΔPrice (Δ%) + N bars, Duration · Vol)
    let font_size = 9.5_f32;
    let txt_col = to_gpui_rgba(Rgba8::rgba(255, 255, 255, 252));
    let w1 = layout_canvas_text(&summary.line1, font_size, txt_col, window)
        .map_or(80.0, |(l, _)| f32::from(l.width));
    let w2 = layout_canvas_text(&summary.line2, font_size, txt_col, window)
        .map_or(96.0, |(l, _)| f32::from(l.width));
    let pad_x = 7.0_f32;
    let pad_y = 4.0_f32;
    let line_h = 13.0_f32;
    let box_w = (w1.max(w2) + pad_x * 2.0).ceil();
    let box_h = (line_h * 2.0 + pad_y * 2.0).ceil();
    let badge_x = (((x0 + x1) * 0.5) - box_w * 0.5)
        .clamp(proj.bx + 4.0, (proj.right() - box_w - 4.0).max(proj.bx + 4.0))
        .round();
    let badge_y_raw = if summary.is_up {
        if y0 > proj.by + box_h + 6.0 {
            y0 - box_h - 4.0
        } else {
            y1 + 4.0
        }
    } else if y1 + box_h + 6.0 < proj.bottom() {
        y1 + 4.0
    } else {
        y0 - box_h - 4.0
    };
    let badge_y = badge_y_raw
        .clamp(proj.by + 4.0, (proj.bottom() - box_h - 4.0).max(proj.by + 4.0))
        .round();

    paint_quad(badge_x, badge_y, box_w, box_h, hex_color_alpha(hex, 232), window);
    paint_rect_border(badge_x, badge_y, box_w, box_h, 1.0, hex_color_alpha(hex, 255), window);
    paint_canvas_text(&summary.line1, badge_x + pad_x, badge_y + pad_y, font_size, txt_col, window);
    paint_canvas_text(
        &summary.line2,
        badge_x + pad_x,
        badge_y + pad_y + line_h,
        font_size,
        txt_col,
        window,
    );
}

fn paint_fib_drawing(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    drawing: &CanvasDrawing,
    alpha_scale: f32,
    window: &mut Window,
) {
    let Some(&p0) = drawing.points.first() else {
        return;
    };
    let a = proj.project_point(bars, p0);
    let Some(&p1) = drawing.points.get(1) else {
        if a.1 >= proj.by && a.1 <= proj.bottom() {
            paint_quad(
                proj.bx,
                a.1.round(),
                proj.bw,
                1.25,
                hex_color_alpha(drawing.color_hex, scale_alpha(220, alpha_scale)),
                window,
            );
        }
        return;
    };
    let b = proj.project_point(bars, p1);
    let raw_x0 = a.0.min(b.0);
    let mut raw_x1 = a.0.max(b.0);
    if (raw_x1 - raw_x0) < 4.0 {
        raw_x1 = (raw_x0 + proj.bw * 0.25).min(proj.right());
    }
    let x0 = raw_x0.clamp(proj.bx, proj.right());
    let x1 = raw_x1.clamp(proj.bx, proj.right());
    let span_w = (x1 - x0).max(1.0);

    let levels = if drawing.kind == DrawingKind::FibExtension {
        FIB_EXTENSION_LEVELS
    } else {
        FIB_RETRACEMENT_LEVELS
    };

    let pill_bg = to_gpui_rgba(Rgba8::rgba(
        pal.bg.r,
        pal.bg.g,
        pal.bg.b,
        scale_alpha(200, alpha_scale),
    ));
    let mut prev_y: Option<f32> = None;
    let mut last_label_y: Option<f32> = None;
    for &(lvl, ratio_lbl, hex) in levels {
        let price = p0.price + (p1.price - p0.price) * lvl;
        let y = proj.price_to_y(price);
        if let Some(py) = prev_y {
            let band_top = py.min(y).clamp(proj.by, proj.bottom());
            let band_bot = py.max(y).clamp(proj.by, proj.bottom());
            if band_bot > band_top {
                paint_quad(
                    x0,
                    band_top,
                    span_w,
                    band_bot - band_top,
                    hex_color_alpha(hex, scale_alpha(24, alpha_scale)),
                    window,
                );
            }
        }
        if y >= proj.by && y <= proj.bottom() {
            let line_col = hex_color_alpha(hex, scale_alpha(220, alpha_scale));
            paint_quad(x0, y.round(), span_w, 1.25, line_col, window);
            let skip_overlap = last_label_y.is_some_and(|ly| (y - ly).abs() < 12.0);
            if !skip_overlap {
                let lbl = fib_level_label(ratio_lbl, price);
                paint_canvas_label_pill(
                    proj,
                    &lbl,
                    x0 + 4.0,
                    y - 14.0,
                    9.5,
                    pill_bg,
                    hex_color_alpha(hex, scale_alpha(150, alpha_scale)),
                    hex_color_alpha(hex, scale_alpha(245, alpha_scale)),
                    window,
                );
                last_label_y = Some(y);
            }
        }
        prev_y = Some(y);
    }

    if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
        paint_stroke_segment(
            ca,
            cb,
            1.0,
            hex_color_alpha(0x787B86, scale_alpha(130, alpha_scale)),
            window,
        );
    }
    let anchor_c = hex_color_alpha(drawing.color_hex, scale_alpha(240, alpha_scale));
    paint_anchor(proj, a, anchor_c, window);
    paint_anchor(proj, b, anchor_c, window);
}

#[allow(clippy::too_many_arguments)]
fn paint_position_drawing(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    drawing: &CanvasDrawing,
    style: DrawingStyle,
    alpha_scale: f32,
    window: &mut Window,
) {
    let is_long = drawing.kind == DrawingKind::LongPosition;
    let Some((x0_raw, x1_raw, y_entry, y_tp, y_sl, rr)) =
        position_zone_bounds(proj, bars, &drawing.points, is_long)
    else {
        return;
    };
    let x0 = x0_raw.clamp(proj.bx, proj.right());
    let x1 = x1_raw.clamp(proj.bx, proj.right());
    let w = x1 - x0;
    if w < 1.0 {
        return;
    }

    let fill_a = ((style.fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8).max(16);
    let up_fill = to_gpui_rgba(Rgba8::rgba(
        pal.up.r,
        pal.up.g,
        pal.up.b,
        scale_alpha(fill_a, alpha_scale),
    ));
    let up_edge = to_gpui_rgba(Rgba8::rgba(
        pal.up.r,
        pal.up.g,
        pal.up.b,
        scale_alpha(220, alpha_scale),
    ));
    let dn_fill = to_gpui_rgba(Rgba8::rgba(
        pal.down.r,
        pal.down.g,
        pal.down.b,
        scale_alpha(fill_a, alpha_scale),
    ));
    let dn_edge = to_gpui_rgba(Rgba8::rgba(
        pal.down.r,
        pal.down.g,
        pal.down.b,
        scale_alpha(220, alpha_scale),
    ));

    let edge_w = style.line_width.clamp(1.0, 5.0);
    let tp_top = y_entry.min(y_tp).clamp(proj.by, proj.bottom());
    let tp_bot = y_entry.max(y_tp).clamp(proj.by, proj.bottom());
    if tp_bot > tp_top {
        paint_quad(x0, tp_top, w, tp_bot - tp_top, up_fill, window);
    }
    if y_tp >= proj.by && y_tp <= proj.bottom() {
        paint_styled_h_line(x0, x0 + w, y_tp.round(), edge_w, style.line_style, up_edge, window);
    }

    let sl_top = y_entry.min(y_sl).clamp(proj.by, proj.bottom());
    let sl_bot = y_entry.max(y_sl).clamp(proj.by, proj.bottom());
    if sl_bot > sl_top {
        paint_quad(x0, sl_top, w, sl_bot - sl_top, dn_fill, window);
    }
    if y_sl >= proj.by && y_sl <= proj.bottom() {
        paint_styled_h_line(x0, x0 + w, y_sl.round(), edge_w, style.line_style, dn_edge, window);
    }

    if y_entry >= proj.by && y_entry <= proj.bottom() {
        let entry_c = to_gpui_rgba(Rgba8::rgba(
            pal.fg_bright.r,
            pal.fg_bright.g,
            pal.fg_bright.b,
            scale_alpha(225, alpha_scale),
        ));
        paint_styled_h_line(
            x0,
            x0 + w,
            y_entry.round(),
            (edge_w * 0.9).max(1.25),
            LineStyle::Solid,
            entry_c,
            window,
        );
        if w >= 54.0 {
            let tag = if is_long {
                format!("LONG · R:R {rr:.2}")
            } else {
                format!("SHORT · R:R {rr:.2}")
            };
            let pill_bg = to_gpui_rgba(Rgba8::rgba(
                pal.bg.r,
                pal.bg.g,
                pal.bg.b,
                scale_alpha(210, alpha_scale),
            ));
            paint_canvas_label_pill(
                proj,
                &tag,
                x0 + 4.0,
                y_entry - 16.0,
                9.5,
                pill_bg,
                entry_c,
                entry_c,
                window,
            );
        }
    }
    for &pt in drawing.points.iter().take(3) {
        paint_anchor(proj, proj.project_point(bars, pt), up_edge, window);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_box_drawing(
    proj: &ChartProj,
    pal: ThemePalette,
    a: (f32, f32),
    b: (f32, f32),
    drawing: &CanvasDrawing,
    style: DrawingStyle,
    alpha_scale: f32,
    window: &mut Window,
) {
    let x0 = a.0.min(b.0).clamp(proj.bx, proj.right());
    let x1 = a.0.max(b.0).clamp(proj.bx, proj.right());
    let y0 = a.1.min(b.1).clamp(proj.by, proj.bottom());
    let y1 = a.1.max(b.1).clamp(proj.by, proj.bottom());
    let w = (x1 - x0).max(2.0);
    let h = (y1 - y0).max(2.0);

    let default_alpha = match drawing.kind {
        DrawingKind::OrderBlock => 44,
        DrawingKind::FairValueGap => 40,
        _ => 36,
    };
    let fill_alpha = if (style.fill_opacity - DrawingStyle::default().fill_opacity).abs() > 1e-3 {
        (style.fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        default_alpha
    };
    let fill_col = hex_color_alpha(drawing.color_hex, scale_alpha(fill_alpha, alpha_scale));
    let stroke_col = hex_color_alpha(drawing.color_hex, scale_alpha(230, alpha_scale));
    paint_quad(x0, y0, w, h, fill_col, window);
    paint_styled_rect_border(
        x0,
        y0,
        w,
        h,
        style.line_width.clamp(0.75, 6.0),
        style.line_style,
        stroke_col,
        window,
    );

    match drawing.kind {
        DrawingKind::FairValueGap => {
            let mid_y = ((y0 + y1) * 0.5).round();
            paint_dashed_h(
                x0,
                x0 + w,
                mid_y,
                4.0,
                4.0,
                hex_color_alpha(drawing.color_hex, scale_alpha(190, alpha_scale)),
                window,
            );
            let lbl = drawing
                .label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("FVG");
            if w >= 28.0 && h >= 14.0 {
                paint_canvas_text(lbl, x0 + 4.0, y0 + 2.0, 9.5, stroke_col, window);
            }
        }
        DrawingKind::OrderBlock => {
            paint_quad(x0, y0, 3.5_f32.min(w), h, stroke_col, window);
            let lbl = drawing
                .label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("OB");
            if w >= 24.0 && h >= 14.0 {
                paint_canvas_text(lbl, x0 + 6.0, y0 + 2.0, 9.5, stroke_col, window);
            }
        }
        DrawingKind::DatePriceRange => {
            paint_double_arrows_in_box(x0, y0, x0 + w, y0 + h, stroke_col, window);
            if let (Some(&p0), Some(&p1)) = (drawing.points.first(), drawing.points.get(1)) {
                let (label_text, is_up) = format_date_price_range_label(p0, p1, proj.tf_ms);
                let accent_rgba = if is_up { pal.up } else { pal.down };
                let pill_bg = to_gpui_rgba(Rgba8::rgba(
                    accent_rgba.r,
                    accent_rgba.g,
                    accent_rgba.b,
                    scale_alpha(225, alpha_scale),
                ));
                let border_c = to_gpui_rgba(Rgba8::rgba(
                    accent_rgba.r,
                    accent_rgba.g,
                    accent_rgba.b,
                    scale_alpha(255, alpha_scale),
                ));
                let txt_c = to_gpui_rgba(Rgba8::rgba(255, 255, 255, scale_alpha(250, alpha_scale)));
                let approx_w = (label_text.len() as f32) * 6.0 + 10.0;
                let pill_x = ((x0 + x1) * 0.5) - approx_w * 0.5;
                let pill_y = if is_up {
                    if y0 > proj.by + 22.0 { y0 - 20.0 } else { y1 + 4.0 }
                } else if y1 + 22.0 < proj.bottom() {
                    y1 + 4.0
                } else {
                    y0 - 20.0
                };
                paint_canvas_label_pill(
                    proj,
                    &label_text,
                    pill_x,
                    pill_y,
                    10.0,
                    pill_bg,
                    border_c,
                    txt_c,
                    window,
                );
            }
        }
        _ => {
            if let Some(lbl) = drawing.label.as_deref().filter(|s| !s.trim().is_empty())
                && w >= 24.0
                && h >= 14.0
            {
                paint_canvas_text(lbl, x0 + 5.0, y0 + 2.0, 9.5, stroke_col, window);
            }
        }
    }

    paint_anchor(proj, a, stroke_col, window);
    paint_anchor(proj, b, stroke_col, window);
}

#[allow(clippy::too_many_arguments)]
fn paint_ellipse_drawing(
    proj: &ChartProj,
    a: (f32, f32),
    b: (f32, f32),
    color_hex: u32,
    style: DrawingStyle,
    alpha_scale: f32,
    window: &mut Window,
) {
    let cx = (a.0 + b.0) * 0.5;
    let cy = (a.1 + b.1) * 0.5;
    let rx = ((b.0 - a.0).abs() * 0.5).max(2.0);
    let ry = ((b.1 - a.1).abs() * 0.5).max(2.0);
    let segs = 28_usize;

    let mut fill_pb = PathBuilder::fill();
    let mut ring_pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let theta = ((i as f32) / (segs as f32)) * std::f32::consts::TAU;
        let x = (cx + rx * theta.cos()).clamp(proj.bx - 2.0, proj.right() + 2.0);
        let y = (cy + ry * theta.sin()).clamp(proj.by - 2.0, proj.bottom() + 2.0);
        ring_pts.push((x, y));
        let pt = point(px(x), px(y));
        if i == 0 {
            fill_pb.move_to(pt);
        } else {
            fill_pb.line_to(pt);
        }
    }
    fill_pb.close();
    let fill_a = (style.fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if let Ok(path) = fill_pb.build() {
        window.paint_path(path, hex_color_alpha(color_hex, scale_alpha(fill_a, alpha_scale)));
    }
    paint_styled_polyline(
        &ring_pts,
        style.line_width.clamp(0.75, 6.0),
        style.line_style,
        hex_color_alpha(color_hex, scale_alpha(230, alpha_scale)),
        window,
    );
    let anchor_c = hex_color_alpha(color_hex, scale_alpha(235, alpha_scale));
    paint_anchor(proj, a, anchor_c, window);
    paint_anchor(proj, b, anchor_c, window);
}

fn paint_polygon_filled(
    pts: &[(f32, f32)],
    fill_col: gpui::Rgba,
    stroke_col: gpui::Rgba,
    stroke_w: f32,
    window: &mut Window,
) {
    if pts.len() < 3 {
        return;
    }
    let mut fill_pb = PathBuilder::fill();
    for (i, &(x, y)) in pts.iter().enumerate() {
        let p = point(px(x), px(y));
        if i == 0 {
            fill_pb.move_to(p);
        } else {
            fill_pb.line_to(p);
        }
    }
    fill_pb.close();
    if let Ok(path) = fill_pb.build() {
        window.paint_path(path, fill_col);
    }
    if stroke_w > 0.0 {
        let mut stroke_pb = PathBuilder::stroke(px(stroke_w));
        for (i, &(x, y)) in pts.iter().enumerate() {
            let p = point(px(x), px(y));
            if i == 0 {
                stroke_pb.move_to(p);
            } else {
                stroke_pb.line_to(p);
            }
        }
        if let Some(&(x0, y0)) = pts.first() {
            stroke_pb.line_to(point(px(x0), px(y0)));
        }
        if let Ok(path) = stroke_pb.build() {
            window.paint_path(path, stroke_col);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_annotation_drawing(
    proj: &ChartProj,
    pal: ThemePalette,
    p0: ChartPoint,
    a: (f32, f32),
    b_opt: Option<(f32, f32)>,
    drawing: &CanvasDrawing,
    alpha_scale: f32,
    window: &mut Window,
) {
    let stroke_col = hex_color_alpha(drawing.color_hex, scale_alpha(235, alpha_scale));
    let bg_col = to_gpui_rgba(Rgba8::rgba(
        pal.surface_elev.r,
        pal.surface_elev.g,
        pal.surface_elev.b,
        scale_alpha(228, alpha_scale),
    ));
    let text_col = to_gpui_rgba(Rgba8::rgba(
        pal.fg_bright.r,
        pal.fg_bright.g,
        pal.fg_bright.b,
        scale_alpha(248, alpha_scale),
    ));
    let label = annotation_label_text(drawing, p0);

    match drawing.kind {
        DrawingKind::TextNote => {
            paint_canvas_label_pill(
                proj,
                &label,
                a.0 + 4.0,
                a.1 - 10.0,
                10.5,
                bg_col,
                stroke_col,
                text_col,
                window,
            );
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::Callout => {
            let b = b_opt.unwrap_or((a.0 + 36.0, a.1 - 28.0));
            if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
                paint_stroke_segment(ca, cb, 1.35, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
            paint_canvas_label_pill(
                proj,
                &label,
                b.0 - 6.0,
                b.1 - 10.0,
                10.5,
                bg_col,
                stroke_col,
                text_col,
                window,
            );
        }
        DrawingKind::PriceLabel => {
            let font_size = 10.0_f32;
            let text_w = layout_canvas_text(&label, font_size, text_col, window)
                .map_or(44.0, |(layout, _)| f32::from(layout.width));
            let pill_w = (text_w + 14.0).max(34.0);
            let ax = a.0.clamp(proj.bx, (proj.right() - pill_w - 10.0).max(proj.bx));
            let ay = a.1.clamp(proj.by + 10.0, proj.bottom() - 10.0);
            let half_h = 9.0_f32;
            let tag = [
                (ax, ay),
                (ax + 8.0, ay - half_h),
                (ax + 8.0 + pill_w, ay - half_h),
                (ax + 8.0 + pill_w, ay + half_h),
                (ax + 8.0, ay + half_h),
            ];
            paint_polygon_filled(
                &tag,
                hex_color_alpha(drawing.color_hex, scale_alpha(215, alpha_scale)),
                stroke_col,
                1.25,
                window,
            );
            let tag_text_col = to_gpui_rgba(Rgba8::rgba(255, 255, 255, scale_alpha(250, alpha_scale)));
            paint_canvas_text(
                &label,
                ax + 12.0,
                ay - half_h + 2.5,
                font_size,
                tag_text_col,
                window,
            );
            paint_anchor(proj, (ax, ay), stroke_col, window);
        }
        DrawingKind::Flag => {
            let ax = a.0.clamp(proj.bx + 2.0, proj.right() - 20.0);
            let ay = a.1.clamp(proj.by + 20.0, proj.bottom() - 2.0);
            paint_quad(ax.round(), (ay - 18.0).round(), 1.5, 18.0, stroke_col, window);
            let pennant = [(ax + 1.0, ay - 18.0), (ax + 14.0, ay - 13.5), (ax + 1.0, ay - 9.0)];
            paint_polygon_filled(
                &pennant,
                hex_color_alpha(drawing.color_hex, scale_alpha(205, alpha_scale)),
                stroke_col,
                1.0,
                window,
            );
            paint_canvas_label_pill(
                proj,
                &label,
                ax + 17.0,
                ay - 21.0,
                9.5,
                bg_col,
                stroke_col,
                text_col,
                window,
            );
            paint_anchor(proj, (ax, ay), stroke_col, window);
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_drawing(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    drawing: &CanvasDrawing,
    style: DrawingStyle,
    alpha_scale: f32,
    is_selected: bool,
    hovered_anchor_idx: Option<usize>,
    window: &mut Window,
) {
    let Some(&p0) = drawing.points.first() else {
        return;
    };
    let a = proj.project_point(bars, p0);
    let b_opt = drawing.points.get(1).map(|&p| proj.project_point(bars, p));
    let stroke_col = hex_color_alpha(drawing.color_hex, scale_alpha(240, alpha_scale));
    let fill_a = (style.fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    let fill_col = hex_color_alpha(drawing.color_hex, scale_alpha(fill_a, alpha_scale));
    let base_w = style.line_width.clamp(0.75, 6.0);
    let line_w = if is_selected { (base_w + 0.5).min(6.5) } else { base_w };
    let line_style = style.line_style;

    match drawing.kind {
        DrawingKind::Trendline => {
            if let Some(b) = b_opt {
                if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
                    paint_styled_segment(ca, cb, line_w, line_style, stroke_col, window);
                }
                paint_anchor(proj, b, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::Ray => {
            if let Some(b) = b_opt {
                if (b.0 - a.0).hypot(b.1 - a.1) > 0.5
                    && let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1e5))
                {
                    paint_styled_segment(ca, cb, line_w, line_style, stroke_col, window);
                }
                paint_anchor(proj, b, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::ExtendedLine => {
            if let Some(b) = b_opt {
                if (b.0 - a.0).hypot(b.1 - a.1) > 0.5
                    && let Some((ca, cb)) = clip_parametric_line(proj, a, b, (-1e5, 1e5))
                {
                    paint_styled_segment(ca, cb, line_w, line_style, stroke_col, window);
                }
                paint_anchor(proj, b, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::HorizontalLine => {
            if a.1 >= proj.by && a.1 <= proj.bottom() {
                paint_styled_h_line(
                    proj.bx,
                    proj.right(),
                    a.1.round(),
                    line_w,
                    line_style,
                    stroke_col,
                    window,
                );
                if let Some(lbl) = drawing.label.as_deref().filter(|s| !s.trim().is_empty()) {
                    let pill_bg = to_gpui_rgba(Rgba8::rgba(
                        pal.bg.r,
                        pal.bg.g,
                        pal.bg.b,
                        scale_alpha(210, alpha_scale),
                    ));
                    paint_canvas_label_pill(
                        proj,
                        lbl,
                        proj.bx + 8.0,
                        a.1 - 15.0,
                        9.5,
                        pill_bg,
                        stroke_col,
                        stroke_col,
                        window,
                    );
                }
            }
        }
        DrawingKind::HorizontalRay => {
            if a.1 >= proj.by && a.1 <= proj.bottom() {
                let sx = a.0.clamp(proj.bx, proj.right());
                paint_styled_h_line(
                    sx,
                    proj.right(),
                    a.1.round(),
                    line_w,
                    line_style,
                    stroke_col,
                    window,
                );
                if let Some(lbl) = drawing.label.as_deref().filter(|s| !s.trim().is_empty()) {
                    let pill_bg = to_gpui_rgba(Rgba8::rgba(
                        pal.bg.r,
                        pal.bg.g,
                        pal.bg.b,
                        scale_alpha(210, alpha_scale),
                    ));
                    paint_canvas_label_pill(
                        proj,
                        lbl,
                        sx + 6.0,
                        a.1 - 15.0,
                        9.5,
                        pill_bg,
                        stroke_col,
                        stroke_col,
                        window,
                    );
                }
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::VerticalLine => {
            if a.0 >= proj.bx && a.0 <= proj.right() {
                paint_styled_v_line(
                    a.0.round(),
                    proj.by,
                    proj.bottom(),
                    line_w,
                    line_style,
                    stroke_col,
                    window,
                );
            }
        }
        DrawingKind::CrossLine => {
            if a.1 >= proj.by && a.1 <= proj.bottom() {
                paint_styled_h_line(
                    proj.bx,
                    proj.right(),
                    a.1.round(),
                    line_w * 0.85,
                    line_style,
                    stroke_col,
                    window,
                );
            }
            if a.0 >= proj.bx && a.0 <= proj.right() {
                paint_styled_v_line(
                    a.0.round(),
                    proj.by,
                    proj.bottom(),
                    line_w * 0.85,
                    line_style,
                    stroke_col,
                    window,
                );
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::ParallelChannel => {
            if let Some(b) = b_opt {
                let c_opt = drawing.points.get(2).map(|&p| proj.project_point(bars, p));
                let dy = channel_offset_y(proj, a, b, c_opt);
                let a2 = (a.0, a.1 + dy);
                let b2 = (b.0, b.1 + dy);
                let poly = [
                    (a.0.clamp(proj.bx, proj.right()), a.1.clamp(proj.by, proj.bottom())),
                    (b.0.clamp(proj.bx, proj.right()), b.1.clamp(proj.by, proj.bottom())),
                    (b2.0.clamp(proj.bx, proj.right()), b2.1.clamp(proj.by, proj.bottom())),
                    (a2.0.clamp(proj.bx, proj.right()), a2.1.clamp(proj.by, proj.bottom())),
                ];
                paint_polygon_filled(
                    &poly,
                    fill_col,
                    hex_color_alpha(drawing.color_hex, 0),
                    0.0,
                    window,
                );
                if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
                    paint_styled_segment(ca, cb, line_w, line_style, stroke_col, window);
                }
                if let Some((ca2, cb2)) = clip_parametric_line(proj, a2, b2, (0.0, 1.0)) {
                    paint_styled_segment(ca2, cb2, line_w, line_style, stroke_col, window);
                }
                let mid_a = (a.0, a.1 + dy * 0.5);
                let mid_b = (b.0, b.1 + dy * 0.5);
                if let Some((cm1, cm2)) = clip_parametric_line(proj, mid_a, mid_b, (0.0, 1.0)) {
                    paint_styled_segment(
                        cm1,
                        cm2,
                        1.0,
                        LineStyle::Dashed,
                        hex_color_alpha(drawing.color_hex, scale_alpha(135, alpha_scale)),
                        window,
                    );
                }
                paint_anchor(proj, b, stroke_col, window);
                if let Some(c) = c_opt {
                    paint_anchor(proj, c, stroke_col, window);
                } else {
                    paint_anchor(proj, a2, stroke_col, window);
                    paint_anchor(proj, b2, stroke_col, window);
                }
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::FibRetracement | DrawingKind::FibExtension => {
            paint_fib_drawing(proj, bars, pal, drawing, alpha_scale, window);
        }
        DrawingKind::Rectangle
        | DrawingKind::FairValueGap
        | DrawingKind::OrderBlock
        | DrawingKind::DatePriceRange => {
            let b = b_opt.unwrap_or((a.0 + proj.bw * 0.12, a.1 + proj.bh * 0.08));
            paint_box_drawing(proj, pal, a, b, drawing, style, alpha_scale, window);
        }
        DrawingKind::Ellipse => {
            let b = b_opt.unwrap_or((a.0 + proj.bw * 0.12, a.1 + proj.bh * 0.10));
            paint_ellipse_drawing(proj, a, b, drawing.color_hex, style, alpha_scale, window);
        }
        DrawingKind::Triangle => {
            if let Some(tri) = triangle_vertices(proj, bars, &drawing.points) {
                let [v0, v1, v2] = tri;
                let clamped = [
                    (v0.0.clamp(proj.bx, proj.right()), v0.1.clamp(proj.by, proj.bottom())),
                    (v1.0.clamp(proj.bx, proj.right()), v1.1.clamp(proj.by, proj.bottom())),
                    (v2.0.clamp(proj.bx, proj.right()), v2.1.clamp(proj.by, proj.bottom())),
                ];
                paint_polygon_filled(
                    &clamped,
                    fill_col,
                    hex_color_alpha(drawing.color_hex, 0),
                    0.0,
                    window,
                );
                let [c0, c1, c2] = clamped;
                let ring = [c0, c1, c2, c0];
                paint_styled_polyline(&ring, line_w, line_style, stroke_col, window);
                for v in tri {
                    paint_anchor(proj, v, stroke_col, window);
                }
            }
        }
        DrawingKind::Brush => {
            let pts: Vec<(f32, f32)> = drawing
                .points
                .iter()
                .map(|&pt| {
                    let (x, y) = proj.project_point(bars, pt);
                    (x.clamp(proj.bx, proj.right()), y.clamp(proj.by, proj.bottom()))
                })
                .collect();
            if pts.len() < 2 {
                paint_anchor(proj, a, stroke_col, window);
            } else {
                paint_styled_polyline(&pts, line_w.max(1.75), line_style, stroke_col, window);
            }
        }
        DrawingKind::Arrow => {
            if let Some(b) = b_opt {
                if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
                    paint_styled_segment(ca, cb, line_w, line_style, stroke_col, window);
                    paint_arrow_head(ca, cb, 10.0, stroke_col, window);
                }
            } else {
                paint_anchor(proj, a, stroke_col, window);
            }
        }
        DrawingKind::XabcdPattern => {
            let pts = xabcd_vertices(proj, bars, &drawing.points);
            if let (Some(&v0), Some(&v1), Some(&v2)) = (pts.first(), pts.get(1), pts.get(2)) {
                paint_polygon_filled(
                    &[v0, v1, v2],
                    fill_col,
                    hex_color_alpha(drawing.color_hex, 0),
                    0.0,
                    window,
                );
            }
            if let (Some(&v2), Some(&v3), Some(&v4)) = (pts.get(2), pts.get(3), pts.get(4)) {
                paint_polygon_filled(
                    &[v2, v3, v4],
                    fill_col,
                    hex_color_alpha(drawing.color_hex, 0),
                    0.0,
                    window,
                );
            }
            if pts.len() >= 2 {
                let clamped: Vec<(f32, f32)> = pts
                    .iter()
                    .map(|&(x, y)| (x.clamp(proj.bx, proj.right()), y.clamp(proj.by, proj.bottom())))
                    .collect();
                paint_styled_polyline(&clamped, line_w, line_style, stroke_col, window);
            }
            const XABCD_TAGS: [&str; 5] = ["X", "A", "B", "C", "D"];
            for (idx, &v) in pts.iter().enumerate() {
                paint_anchor(proj, v, stroke_col, window);
                if let Some(&tag) = XABCD_TAGS.get(idx) {
                    paint_canvas_text(tag, v.0 + 4.0, v.1 - 12.0, 9.5, stroke_col, window);
                }
            }
        }
        DrawingKind::LongPosition | DrawingKind::ShortPosition => {
            paint_position_drawing(proj, bars, pal, drawing, style, alpha_scale, window);
        }
        DrawingKind::AnchoredVwap => {
            let pts = anchored_vwap_points(proj, bars, p0.time_ms);
            if pts.len() >= 2 {
                let clamped: Vec<(f32, f32)> = pts
                    .iter()
                    .map(|&(x, y)| (x.clamp(proj.bx, proj.right()), y.clamp(proj.by, proj.bottom())))
                    .collect();
                paint_styled_polyline(&clamped, line_w, line_style, stroke_col, window);
            }
            if let Some(&first_pt) = pts.first() {
                paint_anchor(proj, first_pt, stroke_col, window);
            } else {
                paint_anchor(proj, a, stroke_col, window);
            }
        }
        DrawingKind::TextNote
        | DrawingKind::Callout
        | DrawingKind::PriceLabel
        | DrawingKind::Flag => {
            paint_annotation_drawing(proj, pal, p0, a, b_opt, drawing, alpha_scale, window);
        }
    }

    // Selected-drawing resize handles (Vela-style high-contrast interactive anchor squares)
    if is_selected {
        let ring_col = to_gpui_rgba(pal.accent_bright);
        let center_fill = to_gpui_rgba(pal.bg);
        let hover_fill = to_gpui_rgba(pal.flare_warm);
        for anchor_idx in drawing_control_anchor_indices(drawing) {
            if let Some(&pt) = drawing.points.get(anchor_idx) {
                let pos = proj.project_point(bars, pt);
                let is_hov = hovered_anchor_idx == Some(anchor_idx);
                paint_selected_handle(
                    proj,
                    pos,
                    if is_hov { hover_fill } else { ring_col },
                    center_fill,
                    is_hov,
                    window,
                );
            }
        }
    }
}

/// Renders on-chart position entry, open order, and draggable SL/TP overlay lines with price-axis badges.
#[allow(dead_code)]
pub fn paint_trade_overlay_lines(
    bounds: Bounds<Pixels>,
    data: &CanvasPaintData,
    overlays: &[ChartTradeOverlayLine],
    scale_mode: PriceScaleMode,
    window: &mut Window,
) {
    let opts = ChartPaintOptions {
        scale_mode,
        ..ChartPaintOptions::default()
    };
    let axis = data.compute_axis_summary_with_options(&opts);
    let mode = effective_scale_mode(data, &opts);
    let proj = ChartProj::for_bounds_with_scale(bounds, data, &axis, mode);
    paint_trade_overlay_lines_projected(&proj, data, overlays, mode, window);
}

fn paint_trade_overlay_lines_projected(
    proj: &ChartProj,
    data: &CanvasPaintData,
    overlays: &[ChartTradeOverlayLine],
    scale_mode: PriceScaleMode,
    window: &mut Window,
) {
    if overlays.is_empty() || data.bars.is_empty() {
        return;
    }
    let pal = data.palette;
    let base_price = price_scale_base(&data.bars);

    for ov in overlays {
        if !ov.price.is_finite() || ov.price <= 0.0 {
            continue;
        }
        let y = proj.price_to_y(ov.price);
        if y < proj.by || y > proj.by + proj.pad_t + proj.price_h {
            continue;
        }
        let (line_rgba, line_style, stroke_w) = match ov.kind {
            TradeOverlayKind::PositionEntry => {
                let c = if ov.side_buy { pal.up } else { pal.down };
                (c, LineStyle::Solid, 1.5_f32)
            }
            TradeOverlayKind::TakeProfit => (pal.up, LineStyle::Dashed, 1.25_f32),
            TradeOverlayKind::StopLoss => (pal.down, LineStyle::Dashed, 1.25_f32),
            TradeOverlayKind::LimitOrder => (pal.accent_bright, LineStyle::Dashed, 1.25_f32),
            TradeOverlayKind::StopOrder => (pal.flare_warm, LineStyle::Dotted, 1.5_f32),
        };
        let line_col = to_gpui_rgba(Rgba8::rgba(line_rgba.r, line_rgba.g, line_rgba.b, 220));
        paint_styled_h_line(proj.bx, proj.right(), y.round(), stroke_w, line_style, line_col, window);

        // Left/center order & PnL badge
        let qty_str = if ov.qty.abs() >= 1.0 {
            format!("{:.2}", ov.qty)
        } else {
            format!("{:.4}", ov.qty)
        };
        let badge_text = match &ov.pnl_text {
            Some(pnl) if !pnl.trim().is_empty() => {
                format!("{} {} · {}", ov.label, qty_str, pnl.trim())
            }
            _ => format!("{} {}", ov.label, qty_str),
        };
        let bg_col = to_gpui_rgba(Rgba8::rgba(line_rgba.r, line_rgba.g, line_rgba.b, 225));
        let txt_col = to_gpui_rgba(Rgba8::rgba(255, 255, 255, 250));
        paint_canvas_label_pill(
            proj,
            &badge_text,
            proj.bx + 8.0,
            y - 9.0,
            9.5,
            bg_col,
            line_col,
            txt_col,
            window,
        );

        // Right-edge price tag aligned with price axis
        let px_tag = format_scale_price(ov.price, base_price, scale_mode);
        let approx_tag_w = (px_tag.len() as f32) * 6.0 + 12.0;
        paint_canvas_label_pill(
            proj,
            &px_tag,
            proj.right() - approx_tag_w - 4.0,
            y - 9.0,
            9.5,
            bg_col,
            line_col,
            txt_col,
            window,
        );
    }
}

/// Pure normalized-space hit-tester for on-chart position/order/SL/TP lines (prioritizes draggable lines on ties).
#[allow(dead_code)]
pub fn hit_test_trade_overlay_y_frac(
    ry: f32,
    data: &CanvasPaintData,
    overlays: &[ChartTradeOverlayLine],
    scale_mode: PriceScaleMode,
    tolerance_frac: f32,
) -> Option<String> {
    let opts = ChartPaintOptions {
        scale_mode,
        ..ChartPaintOptions::default()
    };
    hit_test_trade_overlay_y_frac_with_options(ry, data, overlays, &opts, tolerance_frac)
}

/// Full options-aware normalized hit-tester for on-chart position/order/SL/TP lines (honors manual Y-range).
#[allow(dead_code)]
pub fn hit_test_trade_overlay_y_frac_with_options(
    ry: f32,
    data: &CanvasPaintData,
    overlays: &[ChartTradeOverlayLine],
    options: &ChartPaintOptions,
    tolerance_frac: f32,
) -> Option<String> {
    if overlays.is_empty() || data.bars.is_empty() || !ry.is_finite() {
        return None;
    }
    let mode = effective_scale_mode(data, options);
    let axis = data.compute_axis_summary_with_options(options);
    let invert = data.chart_settings.invert_scale;
    let tol = tolerance_frac.max(1e-5);

    let mut best: Option<(f32, bool, &str)> = None;
    for ov in overlays {
        if !ov.price.is_finite() || ov.price <= 0.0 {
            continue;
        }
        let oy = project_price_to_y_frac(ov.price, axis.min_p, axis.max_p, invert, mode);
        let dist = (ry - oy).abs();
        if dist <= tol {
            let draggable = ov.kind.is_draggable();
            let replace = match best {
                None => true,
                Some((bd, b_drag, _)) => {
                    dist + 1e-4 < bd || ((dist - bd).abs() <= 1e-4 && draggable && !b_drag)
                }
            };
            if replace {
                best = Some((dist, draggable, ov.id.as_str()));
            }
        }
    }
    best.map(|(_, _, id)| id.to_owned())
}

/// Pixel-space hit-tester for on-chart position/order/SL/TP lines (for drag-to-modify SL/TP/Limit orders).
#[allow(dead_code)]
pub fn hit_test_trade_overlay_line(
    pos: Point<Pixels>,
    bounds: Bounds<Pixels>,
    data: &CanvasPaintData,
    overlays: &[ChartTradeOverlayLine],
    scale_mode: PriceScaleMode,
    tolerance_px: f32,
) -> Option<String> {
    let opts = ChartPaintOptions {
        scale_mode,
        ..ChartPaintOptions::default()
    };
    hit_test_trade_overlay_line_with_options(pos, bounds, data, overlays, &opts, tolerance_px)
}

/// Full options-aware pixel-space hit-tester for on-chart trade overlay lines (honors manual Y-range).
#[allow(dead_code)]
pub fn hit_test_trade_overlay_line_with_options(
    pos: Point<Pixels>,
    bounds: Bounds<Pixels>,
    data: &CanvasPaintData,
    overlays: &[ChartTradeOverlayLine],
    options: &ChartPaintOptions,
    tolerance_px: f32,
) -> Option<String> {
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(1.0);
    let bh = f32::from(bounds.size.height).max(1.0);
    let px_x = f32::from(pos.x);
    let px_y = f32::from(pos.y);
    if px_x < bx || px_x > bx + bw || px_y < by || px_y > by + bh {
        return None;
    }
    let ry = (px_y - by) / bh;
    let tol_frac = tolerance_px.max(1.0) / bh;
    hit_test_trade_overlay_y_frac_with_options(ry, data, overlays, options, tol_frac)
}

fn paint_measure_overlay(
    proj: &ChartProj,
    bars: &[Bar],
    m: &MeasureOverlay,
    window: &mut Window,
) {
    let a = proj.project_point(bars, m.anchor);
    let c = proj.project_point(bars, m.cursor);
    let is_up = m.cursor.price >= m.anchor.price;
    let hex: u32 = if is_up { 0x2962FF } else { 0xF23645 };

    let x0 = a.0.min(c.0).clamp(proj.bx, proj.right());
    let x1 = a.0.max(c.0).clamp(proj.bx, proj.right());
    let y0 = a.1.min(c.1).clamp(proj.by, proj.bottom());
    let y1 = a.1.max(c.1).clamp(proj.by, proj.bottom());
    let w = (x1 - x0).max(2.0);
    let h = (y1 - y0).max(2.0);

    paint_quad(x0, y0, w, h, hex_color_alpha(hex, 48), window);
    let edge = hex_color_alpha(hex, 215);
    paint_rect_border(x0, y0, w, h, 1.25, edge, window);
    paint_double_arrows_in_box(x0, y0, x0 + w, y0 + h, edge, window);
    paint_anchor(proj, a, edge, window);
    paint_anchor(proj, c, edge, window);
}

fn paint_capture_rect(proj: &ChartProj, r: CaptureRect, window: &mut Window) {
    let x0 = (proj.bx + r.x0.min(r.x1).clamp(0.0, 1.0) * proj.bw).round();
    let x1 = (proj.bx + r.x0.max(r.x1).clamp(0.0, 1.0) * proj.bw).round();
    let y0 = (proj.by + r.y0.min(r.y1).clamp(0.0, 1.0) * proj.bh).round();
    let y1 = (proj.by + r.y0.max(r.y1).clamp(0.0, 1.0) * proj.bh).round();
    let w = (x1 - x0).max(2.0);
    let h = (y1 - y0).max(2.0);

    let dim = to_gpui_rgba(Rgba8::rgba(0, 0, 0, 105));
    paint_quad(proj.bx, proj.by, proj.bw, (y0 - proj.by).max(0.0), dim, window);
    paint_quad(proj.bx, y1, proj.bw, (proj.bottom() - y1).max(0.0), dim, window);
    paint_quad(proj.bx, y0, (x0 - proj.bx).max(0.0), h, dim, window);
    paint_quad(x1, y0, (proj.right() - x1).max(0.0), h, dim, window);

    let border_col = hex_color(0xA855F7);
    paint_rect_border(x0, y0, w, h, 1.5, border_col, window);

    // Crisp corner brackets
    let bracket_col = hex_color(0xC084FC);
    let blen = 10.0_f32.min(w * 0.4).min(h * 0.4);
    let bt = 2.5_f32;
    paint_quad(x0, y0, blen, bt, bracket_col, window);
    paint_quad(x0, y0, bt, blen, bracket_col, window);
    paint_quad(x0 + w - blen, y0, blen, bt, bracket_col, window);
    paint_quad(x0 + w - bt, y0, bt, blen, bracket_col, window);
    paint_quad(x0, y0 + h - bt, blen, bt, bracket_col, window);
    paint_quad(x0, y0 + h - blen, bt, blen, bracket_col, window);
    paint_quad(x0 + w - blen, y0 + h - bt, blen, bt, bracket_col, window);
    paint_quad(x0 + w - bt, y0 + h - blen, bt, blen, bracket_col, window);
}

/// Direct GPU chart painting inside GPUI `canvas()` with TradingView-grade scale,
/// symmetric odd-parity split-wick candles, all 12 price styles, and anti-aliased vector overlays.
#[allow(dead_code)]
pub fn paint_gpui_chart(bounds: Bounds<Pixels>, data: &CanvasPaintData, window: &mut Window) {
    paint_gpui_chart_with_options(bounds, data, &ChartPaintOptions::default(), window);
}

/// Extended GPU chart painter supporting manual Y-axis scaling, [`PriceScaleMode`] (`Log`/`%`/`100`),
/// magnet snap, multi-pane synced crosshair, session breaks, VPVR, High/Low markers, Bid/Ask lines,
/// Ruler Measure Box, Compare `%` normalization, indicator clouds, selected drawing handles, and trade lines.
pub fn paint_gpui_chart_with_options(
    bounds: Bounds<Pixels>,
    data: &CanvasPaintData,
    options: &ChartPaintOptions,
    window: &mut Window,
) {
    let pal = data.palette;
    let mode = effective_scale_mode(data, options);
    let axis = data.compute_axis_summary_with_options(options);
    let proj = ChartProj::for_bounds_with_scale(bounds, data, &axis, mode);
    let vol_h = (proj.bh * PLOT_VOL_FRAC).max(12.0);
    let vol_base = (proj.bottom() - 2.0).round();

    paint_quad(proj.bx, proj.by, proj.bw, proj.bh, to_gpui_rgba(pal.bg), window);

    // 1. Horizontal gridlines aligned 1:1 with TradingView nice round PriceTicks
    if data.chart_settings.show_grid_h {
        for tick in &axis.price_ticks {
            let gy = (proj.by + tick.y_frac * proj.bh).round();
            paint_quad(proj.bx, gy, proj.bw, 1.0, to_gpui_rgba(pal.grid_line), window);
        }
    }

    // 2. Vertical gridlines aligned 1:1 with TradingView weighted TimeTicks
    if data.chart_settings.show_grid_v {
        for tick in &axis.time_ticks {
            let gx = (proj.bx + tick.x_frac * proj.bw).round();
            paint_quad(gx, proj.by, 1.0, proj.bh, to_gpui_rgba(pal.grid_line), window);
        }
    }

    if data.bars.is_empty() {
        return;
    }

    // 2b. Optional Session Breaks (vertical dashed lines at timezone session boundaries)
    if options.show_session_breaks {
        paint_session_breaks(
            &proj,
            &data.bars,
            data.timeframe,
            options.timezone_offset_mins,
            pal,
            window,
        );
    }

    // 2c. Optional Volume Profile Visible Range (VPVR) along the right edge behind price action
    if options.show_vpvr {
        paint_vpvr(&proj, &data.bars, pal, window);
    }

    let max_vol = data
        .bars
        .iter()
        .map(|b| b.volume)
        .fold(1.0_f64, f64::max);

    // Optional right-edge consolidated L2 liquidity depth overlay
    if data.show_depth
        && let Some(depth) = &data.depth
    {
        let max_q = depth
            .bids
            .iter()
            .chain(depth.asks.iter())
            .map(|l| l.quantity)
            .fold(1e-6_f64, f64::max);
        let max_bar = (proj.bw * 0.12).max(16.0);
        let bid_c = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 42));
        let ask_c = to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 42));
        for lvl in &depth.bids {
            if lvl.price >= proj.min_p && lvl.price <= proj.max_p {
                let y = proj.price_to_y_plot(lvl.price).round();
                let w = ((lvl.quantity / max_q) as f32) * max_bar;
                paint_quad(proj.right() - w, y - 2.0, w, 4.0, bid_c, window);
            }
        }
        for lvl in &depth.asks {
            if lvl.price >= proj.min_p && lvl.price <= proj.max_p {
                let y = proj.price_to_y_plot(lvl.price).round();
                let w = ((lvl.quantity / max_q) as f32) * max_bar;
                paint_quad(proj.right() - w, y - 2.0, w, 4.0, ask_c, window);
            }
        }
    }

    let body_w = optimal_candlestick_width(proj.step_x);
    let half_body = ((body_w - 1.0) * 0.5).floor();

    // 3. Volume histogram (bottom 16%, aligned symmetrically with candle centers)
    for (i, bar) in data.bars.iter().enumerate() {
        let cx = proj.bar_center_x(i).round();
        let vh = (((bar.volume / max_vol) as f32) * vol_h).round().max(1.0);
        let vcol = if bar.is_bullish() {
            to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 82))
        } else {
            to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 82))
        };
        paint_quad(cx - half_body, vol_base - vh, body_w, vh, vcol, window);
    }

    // 3b. Shaded indicator clouds (Bollinger Bands, Ichimoku Kumo, Keltner, Donchian, VWAP bands)
    if !options.indicator_clouds.is_empty() {
        paint_indicator_clouds(&proj, &options.indicator_clouds, window);
    }

    // 4. All 12 PriceStyles (+ High-Low bar mode) rendered cleanly via GPU quads & PathBuilder
    if options.show_high_low_bars {
        paint_high_low_bars(&proj, &data.bars, pal, body_w, window);
    } else {
        match data.style {
            PriceStyle::Candles | PriceStyle::HeikinAshi => {
                paint_candles(&proj, &data.bars, pal, false, body_w, window);
            }
            PriceStyle::HollowCandles => {
                paint_candles(&proj, &data.bars, pal, true, body_w, window);
            }
            PriceStyle::Bars => {
                paint_ohlc_bars(&proj, &data.bars, pal, body_w, window);
            }
            PriceStyle::Line | PriceStyle::LineMarkers | PriceStyle::StepLine | PriceStyle::Area => {
                paint_line_or_area(&proj, &data.bars, pal, data.style, window);
            }
            PriceStyle::Baseline => {
                paint_baseline(&proj, &data.bars, pal, options.baseline_price, window);
            }
            PriceStyle::Columns => {
                paint_columns(&proj, &data.bars, pal, body_w, window);
            }
            PriceStyle::Footprint => {
                paint_footprint(&proj, &data.bars, pal, max_vol, body_w, window);
            }
            PriceStyle::Tpo => {
                paint_tpo(&proj, &data.bars, pal, window);
            }
        }
    }

    // 5. Compare overlays (TradingView Same % Scale + right-edge per-compare tags)
    paint_compare_overlays(
        &proj,
        &data.bars,
        pal,
        &data.compare_lines,
        &options.compare_series,
        window,
    );

    // 6. Smooth GPU vector polylines for overlay indicators (EMA, SMA, VWAP, BB, Ichimoku, Pivots, Swings)
    for (color_hex, vals) in &data.indicator_lines {
        let col = hex_color_alpha(*color_hex, 200);
        let mut pb = PathBuilder::stroke(px(1.35));
        let mut started = false;
        let mut has_seg = false;
        for (i, v_opt) in vals.iter().enumerate() {
            if let Some(v) = *v_opt {
                let cx = proj.bar_center_x(i);
                let y = proj.price_to_y_plot(v);
                if !started {
                    pb.move_to(point(px(cx), px(y)));
                    started = true;
                } else {
                    pb.line_to(point(px(cx), px(y)));
                    has_seg = true;
                }
            } else {
                started = false;
            }
        }
        if has_seg && let Ok(path) = pb.build() {
            window.paint_path(path, col);
        }
    }

    // 6b. Optional Visible High / Low Price Markers (`H <price>` / `L <price>`)
    if options.show_high_low_markers {
        paint_high_low_markers(&proj, &data.bars, pal, window);
    }

    // 6c. Optional Bid / Ask thin horizontal lines + right-edge tags
    paint_bid_ask_lines(&proj, data, options, pal, window);

    // 7. User multi-point drawings (all 26 DrawingKinds) + selected handles + live preview
    if data.drawings.is_empty() {
        for (color_hex, price) in &data.drawing_prices {
            if *price >= proj.min_p && *price <= proj.max_p {
                let y = proj.price_to_y_plot(*price).round();
                paint_quad(proj.bx, y, proj.bw, 1.25, hex_color(*color_hex), window);
            }
        }
    } else {
        for drawing in &data.drawings {
            let is_selected = options
                .selected_drawing_id
                .as_deref()
                .is_some_and(|sel| sel == drawing.id);
            let hovered_anchor_idx = options
                .hovered_anchor
                .as_ref()
                .and_then(|(id, idx)| (id == &drawing.id).then_some(*idx));
            let style = options
                .drawing_styles
                .get(&drawing.id)
                .copied()
                .unwrap_or_default();
            paint_drawing(
                &proj,
                &data.bars,
                pal,
                drawing,
                style,
                1.0,
                is_selected,
                hovered_anchor_idx,
                window,
            );
        }
    }

    if !options.pending_brush_points.is_empty() {
        let preview = CanvasDrawing {
            id: "pending-brush".to_owned(),
            kind: DrawingKind::Brush,
            points: options.pending_brush_points.clone(),
            color_hex: if options.pending_brush_color == 0 {
                0x0038_C0FD
            } else {
                options.pending_brush_color
            },
            label: None,
            locked: false,
        };
        paint_drawing(
            &proj,
            &data.bars,
            pal,
            &preview,
            DrawingStyle::default(),
            0.85,
            false,
            None,
            window,
        );
    } else if let Some(kind) = options.pending_multi_kind
        && !options.pending_multi_points.is_empty()
    {
        let preview = CanvasDrawing {
            id: "pending-multi".to_owned(),
            kind,
            points: options.pending_multi_points.clone(),
            color_hex: if options.pending_multi_color == 0 {
                0x0038_C0FD
            } else {
                options.pending_multi_color
            },
            label: None,
            locked: false,
        };
        paint_drawing(
            &proj,
            &data.bars,
            pal,
            &preview,
            DrawingStyle::default(),
            0.82,
            false,
            None,
            window,
        );
    } else if let Some(pending) = &data.pending_drawing {
        let preview = CanvasDrawing {
            id: "pending".to_owned(),
            kind: pending.kind,
            points: vec![pending.anchor, pending.cursor],
            color_hex: pending.color_hex,
            label: None,
            locked: false,
        };
        paint_drawing(
            &proj,
            &data.bars,
            pal,
            &preview,
            DrawingStyle::default(),
            0.78,
            false,
            None,
            window,
        );
    }

    // 7b. On-chart position, open order & SL/TP overlay lines (honoring manual Y-range!)
    if !options.trade_overlays.is_empty() {
        paint_trade_overlay_lines_projected(&proj, data, &options.trade_overlays, mode, window);
    }

    // 8. Measure Ruler overlay & TradingView Ruler Measure Box
    if let Some(measure) = &data.measure_overlay {
        paint_measure_overlay(&proj, &data.bars, measure, window);
    }
    if let Some(mbox) = options.measure_box {
        paint_measure_box(&proj, data, mbox, options, window);
    }

    // 9. Dotted horizontal last-price reference line extending cleanly to the right price pill
    if data.chart_settings.show_last_price_line
        && let Some(last) = data.bars.last()
    {
        let y_last = proj.price_to_y_plot(last.close).round();
        let line_c = if last.is_bullish() {
            to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 175))
        } else {
            to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 175))
        };
        paint_dashed_h(proj.bx, proj.right(), y_last, 3.0, 3.0, line_c, window);
    }

    // 10. TradingView dashed interactive crosshair (or multi-pane synchronized vertical crosshair)
    let ch_col = to_gpui_rgba(Rgba8::rgba(pal.fg_soft.r, pal.fg_soft.g, pal.fg_soft.b, 115));
    if let Some(ch) = &axis.crosshair {
        let cx = (proj.bx + ch.x_frac * proj.bw).round();
        let cy = (proj.by + ch.y_frac * proj.bh).round();
        paint_dashed_v(cx, proj.by, proj.bottom(), 4.0, 4.0, ch_col, window);
        paint_dashed_h(proj.bx, proj.right(), cy, 4.0, 4.0, ch_col, window);
        let active_magnet = options
            .magnet_mode
            .unwrap_or_else(|| MagnetMode::from_snap_mode(data.snap_mode));
        if active_magnet != MagnetMode::Off {
            let dot_col = to_gpui_rgba(pal.accent_bright);
            paint_quad(cx - 2.0, cy - 2.0, 5.0, 5.0, dot_col, window);
        }
    } else if let Some(sync_x_frac) = axis.synced_crosshair_x_frac {
        let cx = (proj.bx + sync_x_frac * proj.bw).round();
        paint_dashed_v(cx, proj.by, proj.bottom(), 4.0, 4.0, ch_col, window);
        if let Some(sync_ms) = options.synced_crosshair_time_ms {
            let lbl = format_crosshair_timestamp_with_tz(sync_ms, options.timezone_offset_mins);
            let approx_w = (lbl.len() as f32) * 5.8 + 10.0;
            let pill_bg = to_gpui_rgba(Rgba8::rgba(
                pal.surface_elev.r,
                pal.surface_elev.g,
                pal.surface_elev.b,
                232,
            ));
            let pill_border = to_gpui_rgba(pal.border_strong);
            let pill_txt = to_gpui_rgba(pal.fg_bright);
            paint_canvas_label_pill(
                &proj,
                &lbl,
                cx - approx_w * 0.5,
                proj.bottom() - 18.0,
                9.0,
                pill_bg,
                pill_border,
                pill_txt,
                window,
            );
        }
    }

    // 11. Capture-for-Quant selection overlay (topmost layer)
    if let Some(cap) = data.capture_rect {
        paint_capture_rect(&proj, cap, window);
    }
}

/// Computes independent Y-axis `(min_v, max_v)` auto-scaling bounds for a single [`SubpaneSpec`].
#[allow(dead_code)]
pub fn subpane_value_bounds(spec: &SubpaneSpec) -> Option<(f64, f64)> {
    if spec.bounded_0_100 {
        return Some((0.0, 100.0));
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for line in &spec.lines {
        for v in line.values.iter().flatten() {
            if v.is_finite() {
                lo = lo.min(*v);
                hi = hi.max(*v);
            }
        }
    }
    for r in &spec.reference_lines {
        if r.value.is_finite() {
            lo = lo.min(r.value);
            hi = hi.max(r.value);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    let span = (hi - lo).abs().max(1e-6);
    let pad = span * 0.12;
    Some((lo - pad, hi + pad))
}

/// Paints multiple independently scaled oscillator / Pine subpanes vertically stacked inside `bounds`,
/// each with its own Y-axis auto-scaling, reference lines, histograms, title/value header, and right-edge scale ticks.
#[allow(dead_code)]
pub fn paint_stacked_subpanes(
    bounds: Bounds<Pixels>,
    subpanes: &[SubpaneSpec],
    right_margin_frac: f32,
    window: &mut Window,
) {
    let count = subpanes.len();
    if count == 0 {
        return;
    }
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(32.0);
    let total_h = f32::from(bounds.size.height).max(24.0);
    let pane_h = (total_h / (count as f32)).max(24.0);
    let plot_w = (bw - 56.0).max(16.0) * (1.0 - right_margin_frac.clamp(0.0, 0.45));

    for (pane_idx, spec) in subpanes.iter().enumerate() {
        let pal = spec.palette;
        let py = (by + (pane_idx as f32) * pane_h).round();
        let ph = if pane_idx + 1 == count {
            (by + total_h - py).max(20.0)
        } else {
            pane_h
        };
        paint_quad(bx, py, bw, ph, to_gpui_rgba(pal.bg), window);
        if pane_idx > 0 {
            paint_quad(bx, py, bw, 1.0, to_gpui_rgba(pal.chrome_line), window);
        }

        let header_h = 15.0_f32.min(ph * 0.28);
        let plot_top = py + header_h + 2.0;
        let plot_h = (ph - header_h - 6.0).max(10.0);

        // Title + live latest values readout in top-left of each independent subpane
        let mut readout = spec.title.clone();
        for line in spec.lines.iter().take(3) {
            if let Some(last_v) = line.values.iter().rev().flatten().copied().next() {
                readout.push_str(&format!("  {} {:.2}", line.name, last_v));
            }
        }
        paint_canvas_text(
            &readout,
            bx + 8.0,
            py + 2.0,
            9.5,
            to_gpui_rgba(pal.fg_soft),
            window,
        );

        let Some((min_v, max_v)) = subpane_value_bounds(spec) else {
            continue;
        };
        let span = (max_v - min_v).max(1e-9);
        let val_to_y = |v: f64| -> f32 {
            let norm = ((v - min_v) / span).clamp(0.0, 1.0) as f32;
            plot_top + (1.0 - norm) * plot_h
        };

        // Bounded 0..100 shaded middle zone (30..70)
        if spec.bounded_0_100 {
            let y70 = val_to_y(70.0).round();
            let y30 = val_to_y(30.0).round();
            paint_quad(
                bx,
                y70.min(y30),
                bw - 50.0,
                (y30 - y70).abs().max(1.0),
                to_gpui_rgba(Rgba8::rgba(
                    pal.accent_bright.r,
                    pal.accent_bright.g,
                    pal.accent_bright.b,
                    16,
                )),
                window,
            );
        }

        // Reference lines (custom or auto 30/70 + auto 0-line when crossing zero)
        if spec.reference_lines.is_empty() && !spec.bounded_0_100 && min_v < 0.0 && max_v > 0.0 {
            let y0 = val_to_y(0.0).round();
            paint_dashed_h(bx, bx + bw - 50.0, y0, 3.0, 3.0, to_gpui_rgba(pal.grid_line), window);
        }
        for r in &spec.reference_lines {
            if r.value >= min_v && r.value <= max_v {
                let yr = val_to_y(r.value).round();
                let rc = hex_color_alpha(r.color_hex, 130);
                if r.dashed {
                    paint_dashed_h(bx, bx + bw - 50.0, yr, 3.0, 3.0, rc, window);
                } else {
                    paint_quad(bx, yr, (bw - 50.0).max(1.0), 1.0, rc, window);
                }
            }
        }

        // Plot histograms & smooth lines
        for line in &spec.lines {
            if line.values.is_empty() {
                continue;
            }
            let step_x = plot_w / (line.values.len() as f32);
            if line.histogram {
                let y_zero = val_to_y(0.0);
                let bar_w = (step_x * 0.62).clamp(1.5, 10.0);
                for (i, v_opt) in line.values.iter().enumerate() {
                    if let Some(v) = *v_opt
                        && v.is_finite()
                    {
                        let cx = bx + 6.0 + ((i as f32) + 0.5) * step_x;
                        let cy = val_to_y(v);
                        let top = cy.min(y_zero);
                        let h = (cy - y_zero).abs().max(1.0);
                        let col = if v >= 0.0 {
                            to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 155))
                        } else {
                            to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 155))
                        };
                        paint_quad(cx - bar_w * 0.5, top, bar_w, h, col, window);
                    }
                }
                continue;
            }
            let mut pb = PathBuilder::stroke(px(1.4));
            let mut started = false;
            let mut has_seg = false;
            for (i, v_opt) in line.values.iter().enumerate() {
                if let Some(v) = *v_opt
                    && v.is_finite()
                {
                    let cx = bx + 6.0 + ((i as f32) + 0.5) * step_x;
                    let cy = val_to_y(v);
                    if !started {
                        pb.move_to(point(px(cx), px(cy)));
                        started = true;
                    } else {
                        pb.line_to(point(px(cx), px(cy)));
                        has_seg = true;
                    }
                } else {
                    started = false;
                }
            }
            if has_seg && let Ok(path) = pb.build() {
                window.paint_path(path, hex_color_alpha(line.color_hex, 235));
            }
        }

        // Right-edge independent Y-axis scale ticks (top, mid, bottom)
        let axis_x = bx + bw - 48.0;
        paint_quad(axis_x - 2.0, py, 1.0, ph, to_gpui_rgba(pal.chrome_line), window);
        let tick_vals = if spec.bounded_0_100 {
            [70.0, 30.0]
        } else {
            [max_v, min_v]
        };
        for tv in tick_vals {
            let ty = val_to_y(tv).clamp(plot_top, plot_top + plot_h - 10.0);
            let lbl = if tv.abs() >= 1_000.0 {
                format_compact_vol(tv)
            } else {
                format!("{tv:.1}")
            };
            paint_canvas_text(&lbl, axis_x + 2.0, ty - 5.0, 8.5, to_gpui_rgba(pal.fg_muted), window);
        }
    }
}

#[allow(dead_code)]
pub fn paint_rsi_subpane(bounds: Bounds<Pixels>, data: &RsiPaintData, window: &mut Window) {
    paint_rsi_subpane_with_margin(bounds, data, PLOT_RIGHT_MARGIN_FRAC, window);
}

/// Paints a generalized oscillator subpane aligned with an explicit `right_margin_frac`.
#[allow(dead_code)]
pub fn paint_rsi_subpane_with_margin(
    bounds: Bounds<Pixels>,
    data: &RsiPaintData,
    right_margin_frac: f32,
    window: &mut Window,
) {
    let pal = data.palette;
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(32.0);
    let bh = f32::from(bounds.size.height).max(20.0);
    let plot_w = (bw - 12.0).max(16.0) * (1.0 - right_margin_frac.clamp(0.0, 0.45));

    let (min_v, max_v) = if data.bounded_0_100 {
        let y70 = (by + bh * 0.30).round();
        let y30 = (by + bh * 0.70).round();
        paint_quad(bx, y70, bw, 1.0, to_gpui_rgba(pal.grid_line), window);
        paint_quad(bx, y30, bw, 1.0, to_gpui_rgba(pal.grid_line), window);
        paint_quad(
            bx,
            y70,
            bw,
            (y30 - y70).max(1.0),
            to_gpui_rgba(Rgba8::rgba(
                pal.accent_bright.r,
                pal.accent_bright.g,
                pal.accent_bright.b,
                16,
            )),
            window,
        );
        (0.0_f64, 100.0_f64)
    } else {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for line in &data.lines {
            for v in line.values.iter().flatten() {
                if v.is_finite() {
                    lo = lo.min(*v);
                    hi = hi.max(*v);
                }
            }
        }
        if !lo.is_finite() || !hi.is_finite() {
            return;
        }
        let span = (hi - lo).abs().max(1e-6);
        let pad = span * 0.10;
        let min_b = lo - pad;
        let max_b = hi + pad;
        if min_b < 0.0 && max_b > 0.0 {
            let zero_norm = ((0.0 - min_b) / (max_b - min_b)).clamp(0.0, 1.0) as f32;
            let y0 = (by + (1.0 - zero_norm) * (bh - 8.0) + 4.0).round();
            paint_dashed_h(bx, bx + bw, y0, 3.0, 3.0, to_gpui_rgba(pal.grid_line), window);
        }
        (min_b, max_b)
    };

    let span = (max_v - min_v).max(1e-9);
    let val_to_y = |v: f64| -> f32 {
        let norm = ((v - min_v) / span).clamp(0.0, 1.0) as f32;
        by + (1.0 - norm) * (bh - 8.0) + 4.0
    };

    for line in &data.lines {
        if line.values.is_empty() {
            continue;
        }
        let step_x = plot_w / (line.values.len() as f32);
        if line.histogram {
            let y_zero = val_to_y(0.0);
            let bar_w = (step_x * 0.62).clamp(1.5, 10.0);
            for (i, v_opt) in line.values.iter().enumerate() {
                if let Some(v) = *v_opt
                    && v.is_finite()
                {
                    let cx = bx + 6.0 + ((i as f32) + 0.5) * step_x;
                    let cy = val_to_y(v);
                    let top = cy.min(y_zero);
                    let h = (cy - y_zero).abs().max(1.0);
                    let col = if v >= 0.0 {
                        to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 150))
                    } else {
                        to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 150))
                    };
                    paint_quad(cx - bar_w * 0.5, top, bar_w, h, col, window);
                }
            }
            continue;
        }

        let mut pb = PathBuilder::stroke(px(1.4));
        let mut started = false;
        let mut has_seg = false;
        for (i, v_opt) in line.values.iter().enumerate() {
            if let Some(v) = *v_opt
                && v.is_finite()
            {
                let cx = bx + 6.0 + ((i as f32) + 0.5) * step_x;
                let cy = val_to_y(v);
                if !started {
                    pb.move_to(point(px(cx), px(cy)));
                    started = true;
                } else {
                    pb.line_to(point(px(cx), px(cy)));
                    has_seg = true;
                }
            } else {
                started = false;
            }
        }
        if has_seg && let Ok(path) = pb.build() {
            window.paint_path(path, hex_color_alpha(line.color_hex, 235));
        }
    }
}

#[allow(dead_code)]
pub fn paint_equity_curve(bounds: Bounds<Pixels>, data: &EquityPaintData, window: &mut Window) {
    paint_equity_curve_with_benchmark(bounds, data, None, window);
}

/// Paints the strategy equity curve alongside an optional Buy-and-Hold benchmark equity curve.
pub fn paint_equity_curve_with_benchmark(
    bounds: Bounds<Pixels>,
    data: &EquityPaintData,
    benchmark_equity: Option<&[f64]>,
    window: &mut Window,
) {
    let pal = data.palette;
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(32.0);
    let bh = f32::from(bounds.size.height).max(20.0);

    paint_quad(bx, by, bw, bh, to_gpui_rgba(pal.bg), window);
    if data.equity.len() < 2 {
        return;
    }
    let bench_iter = benchmark_equity.into_iter().flatten().copied();
    let min_v = data
        .equity
        .iter()
        .copied()
        .chain(bench_iter.clone())
        .fold(data.initial_capital, f64::min);
    let max_v = data
        .equity
        .iter()
        .copied()
        .chain(bench_iter)
        .fold(data.initial_capital, f64::max);
    let span = (max_v - min_v).max(1.0);
    let step_x = (bw - 12.0) / ((data.equity.len() - 1) as f32);
    let base_norm = ((data.initial_capital - min_v) / span) as f32;
    let base_y = (by + (1.0 - base_norm) * (bh - 10.0) + 5.0).round();
    paint_quad(bx + 6.0, base_y, bw - 12.0, 1.0, to_gpui_rgba(pal.grid_line), window);

    // Optional Buy-and-Hold benchmark polyline behind the strategy curve
    if let Some(bench) = benchmark_equity
        && bench.len() >= 2
    {
        let bench_step = (bw - 12.0) / ((bench.len() - 1) as f32);
        let mut b_line = PathBuilder::stroke(px(1.25));
        for (i, val) in bench.iter().enumerate() {
            let norm = ((*val - min_v) / span) as f32;
            let cx = bx + 6.0 + (i as f32) * bench_step;
            let cy = by + (1.0 - norm) * (bh - 10.0) + 5.0;
            if i == 0 {
                b_line.move_to(point(px(cx), px(cy)));
            } else {
                b_line.line_to(point(px(cx), px(cy)));
            }
        }
        if let Ok(path) = b_line.build() {
            window.paint_path(
                path,
                to_gpui_rgba(Rgba8::rgba(pal.fg_muted.r, pal.fg_muted.g, pal.fg_muted.b, 175)),
            );
        }
    }

    let final_up = data
        .equity
        .last()
        .copied()
        .unwrap_or(data.initial_capital)
        >= data.initial_capital;
    let col = if final_up { pal.up } else { pal.down };

    let mut area = PathBuilder::fill();
    area.move_to(point(px(bx + 6.0), px(by + bh - 4.0)));
    let mut line = PathBuilder::stroke(px(1.75));
    for (i, val) in data.equity.iter().enumerate() {
        let norm = ((*val - min_v) / span) as f32;
        let cx = bx + 6.0 + (i as f32) * step_x;
        let cy = by + (1.0 - norm) * (bh - 10.0) + 5.0;
        area.line_to(point(px(cx), px(cy)));
        if i == 0 {
            line.move_to(point(px(cx), px(cy)));
        } else {
            line.line_to(point(px(cx), px(cy)));
        }
    }
    area.line_to(point(px(bx + bw - 6.0), px(by + bh - 4.0)));
    area.close();
    if let Ok(path) = area.build() {
        window.paint_path(path, to_gpui_rgba(Rgba8::rgba(col.r, col.g, col.b, 36)));
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, to_gpui_rgba(col));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn sample_bars(count: usize) -> Vec<Bar> {
        (0..count)
            .filter_map(|i| {
                let p = 94_000.0 + (i as f64) * 65.0;
                Bar::new(
                    1_766_000_000_000 + (i as i64) * 900_000,
                    p,
                    p + 80.0,
                    p - 80.0,
                    p + 25.0,
                    500.0 + (i as f64) * 10.0,
                )
                .ok()
            })
            .collect()
    }

    fn make_paint_data(bars: Vec<Bar>) -> CanvasPaintData {
        CanvasPaintData {
            bars,
            style: PriceStyle::Candles,
            timeframe: Timeframe::M15,
            palette: galer_theme::DARK_PALETTE,
            indicator_lines: Vec::new(),
            drawing_prices: Vec::new(),
            drawings: Vec::new(),
            pending_drawing: None,
            measure_overlay: None,
            capture_rect: None,
            compare_lines: Vec::new(),
            chart_settings: ChartSettings::default(),
            y_scale_zoom: 1.0,
            depth: None,
            show_depth: false,
            crosshair_norm: None,
            snap_mode: SnapMode::Off,
        }
    }

    #[test]
    fn price_tick_span_produces_round_tradingview_steps() {
        let btc_span = nice_price_tick_span(100_469.9, 88_782.1, 7);
        assert!((btc_span - 2_000.0).abs() < 1e-6 || (btc_span - 2_500.0).abs() < 1e-6);

        let nvda_span = nice_price_tick_span(151.89, 137.86, 7);
        assert!((nvda_span - 2.0).abs() < 1e-6 || (nvda_span - 2.5).abs() < 1e-6);

        let fx_span = nice_price_tick_span(1.0925, 0.9497, 7);
        assert!((fx_span - 0.02).abs() < 1e-6 || (fx_span - 0.025).abs() < 1e-6);
    }

    #[test]
    fn candlestick_width_preserves_odd_parity_for_centered_wick() {
        for spacing in [2.5_f32, 4.0, 6.0, 8.5, 12.0, 18.0] {
            let w = optimal_candlestick_width(spacing) as i32;
            assert!(w >= 1);
            if w >= 2 {
                assert_eq!(w % 2, 1, "expected odd body width for spacing {spacing}, got {w}");
            }
        }
    }

    #[test]
    fn normal_crosshair_tracks_exact_cursor_with_zero_offset() {
        let mut data = make_paint_data(sample_bars(40));
        data.crosshair_norm = Some((0.4321, 0.6185));

        let summary = data.compute_axis_summary();
        let ch = summary.crosshair.expect("crosshair should exist");
        assert!((ch.x_frac - 0.4321).abs() < 1e-6);
        assert!((ch.y_frac - 0.6185).abs() < 1e-6);

        let norm_from_bottom = (ch.price - summary.min_p) / (summary.max_p - summary.min_p);
        let roundtrip_y = PLOT_TOP_FRAC + (1.0 - norm_from_bottom as f32) * PLOT_PRICE_FRAC;
        assert!((roundtrip_y - 0.6185).abs() < 1e-5);
    }

    #[test]
    fn inverted_scale_and_y_zoom_preserve_crosshair_roundtrip() {
        let mut data = make_paint_data(sample_bars(60));
        data.y_scale_zoom = 1.8;
        data.chart_settings.invert_scale = true;
        data.chart_settings.right_margin_bars = 12;
        data.crosshair_norm = Some((0.37, 0.41));

        let summary = data.compute_axis_summary();
        let ch = summary.crosshair.expect("crosshair should exist");
        assert!((ch.x_frac - 0.37).abs() < 1e-6);
        assert!((ch.y_frac - 0.41).abs() < 1e-6);

        // Inverted scale: higher y_frac maps to higher price!
        let (p_top, _) = data.price_and_time_at(0.37, 0.20).unwrap();
        let (p_bot, _) = data.price_and_time_at(0.37, 0.70).unwrap();
        assert!(p_bot > p_top, "inverted scale must put higher prices at bottom");

        let norm_from_bottom = (ch.price - summary.min_p) / (summary.max_p - summary.min_p);
        let roundtrip_y = PLOT_TOP_FRAC + (norm_from_bottom as f32) * PLOT_PRICE_FRAC;
        assert!((roundtrip_y - 0.41).abs() < 1e-5);
    }

    #[test]
    fn hit_test_drawing_handles_segments_boxes_and_skips_locked() {
        let bars = sample_bars(50);
        let b10 = *bars.get(10).unwrap();
        let b30 = *bars.get(30).unwrap();
        let b35 = *bars.get(35).unwrap();
        let b45 = *bars.get(45).unwrap();
        let mut data = make_paint_data(bars);
        data.drawings = vec![
            CanvasDrawing {
                id: "drw-locked".to_owned(),
                kind: DrawingKind::HorizontalLine,
                points: vec![ChartPoint {
                    time_ms: b10.time_ms,
                    price: b10.close,
                }],
                color_hex: 0x2962FF,
                label: None,
                locked: true,
            },
            CanvasDrawing {
                id: "drw-trend".to_owned(),
                kind: DrawingKind::Trendline,
                points: vec![
                    ChartPoint {
                        time_ms: b10.time_ms,
                        price: b10.close,
                    },
                    ChartPoint {
                        time_ms: b30.time_ms,
                        price: b30.close,
                    },
                ],
                color_hex: 0x38C0FD,
                label: None,
                locked: false,
            },
            CanvasDrawing {
                id: "drw-rect".to_owned(),
                kind: DrawingKind::Rectangle,
                points: vec![
                    ChartPoint {
                        time_ms: b35.time_ms,
                        price: b35.low,
                    },
                    ChartPoint {
                        time_ms: b45.time_ms,
                        price: b45.high,
                    },
                ],
                color_hex: 0x089981,
                label: None,
                locked: false,
            },
        ];

        let axis = data.compute_axis_summary();
        let proj = ChartProj::normalized(&data, &axis);

        // Midpoint of trendline should hit `drw-trend` and never return `drw-locked`
        let trend = data.drawings.get(1).unwrap();
        let p_a = proj.project_point(&data.bars, *trend.points.first().unwrap());
        let p_b = proj.project_point(&data.bars, *trend.points.get(1).unwrap());
        let mid_x = (p_a.0 + p_b.0) * 0.5;
        let mid_y = (p_a.1 + p_b.1) * 0.5;
        assert_eq!(hit_test_drawing(&data, mid_x, mid_y).as_deref(), Some("drw-trend"));

        // Center of rectangle should hit `drw-rect`
        let rect = data.drawings.get(2).unwrap();
        let r_a = proj.project_point(&data.bars, *rect.points.first().unwrap());
        let r_b = proj.project_point(&data.bars, *rect.points.get(1).unwrap());
        assert_eq!(
            hit_test_drawing(&data, (r_a.0 + r_b.0) * 0.5, (r_a.1 + r_b.1) * 0.5).as_deref(),
            Some("drw-rect")
        );

        // Clicking far away should miss all drawings
        assert_eq!(hit_test_drawing(&data, 0.02, 0.95), None);
    }

    #[test]
    fn compute_measure_badge_formats_price_percent_bars_and_duration() {
        let bars = sample_bars(50);
        let anchor_bar = *bars.get(10).unwrap();
        let cursor_bar = *bars.get(28).unwrap(); // 18 bars * 15m = 4h 30m
        let data = make_paint_data(bars);
        let overlay = MeasureOverlay {
            cell_idx: 0,
            anchor: ChartPoint {
                time_ms: anchor_bar.time_ms,
                price: 94_000.0,
            },
            cursor: ChartPoint {
                time_ms: cursor_bar.time_ms,
                price: 95_240.50,
            },
            locked: false,
            timeframe_ms: 900_000,
        };

        let badge = compute_measure_badge(&data, &overlay).expect("badge should compute");
        assert!(badge.is_up);
        assert_eq!(badge.text, "+1,240.50 (+1.32%) · 18 bars · 4h 30m");
        assert!((0.0..=1.0).contains(&badge.x_frac));
        assert!((0.0..=1.0).contains(&badge.y_frac));

        // Downward move checks sign & `is_up == false`
        let down_overlay = MeasureOverlay {
            cursor: ChartPoint {
                time_ms: cursor_bar.time_ms,
                price: 92_759.50,
            },
            ..overlay
        };
        let dn_badge = measure_summary(&data, &down_overlay).expect("down badge should compute");
        assert!(!dn_badge.is_up);
        assert!(dn_badge.text.starts_with("-1,240.50 (-1.32%) · 18 bars · 4h 30m"));
    }

    #[test]
    fn hit_test_covers_ray_positions_ellipse_and_anchored_vwap() {
        let bars = sample_bars(60);
        let b5 = *bars.get(5).unwrap();
        let b15 = *bars.get(15).unwrap();
        let b32 = *bars.get(32).unwrap();
        let b44 = *bars.get(44).unwrap();
        let b48 = *bars.get(48).unwrap();
        let mut data = make_paint_data(bars);
        data.drawings = vec![
            CanvasDrawing {
                id: "drw-ray".to_owned(),
                kind: DrawingKind::Ray,
                points: vec![
                    ChartPoint { time_ms: b5.time_ms, price: b5.low },
                    ChartPoint { time_ms: b15.time_ms, price: b15.low },
                ],
                color_hex: 0x38C0FD,
                label: None,
                locked: false,
            },
            CanvasDrawing {
                id: "drw-ellipse".to_owned(),
                kind: DrawingKind::Ellipse,
                points: vec![
                    ChartPoint { time_ms: b5.time_ms, price: b44.high },
                    ChartPoint { time_ms: b15.time_ms, price: b48.high },
                ],
                color_hex: 0xFF9800,
                label: None,
                locked: false,
            },
            CanvasDrawing {
                id: "drw-long".to_owned(),
                kind: DrawingKind::LongPosition,
                points: vec![
                    ChartPoint { time_ms: b32.time_ms, price: b32.close },
                    ChartPoint { time_ms: b44.time_ms, price: b44.high },
                ],
                color_hex: 0x089981,
                label: None,
                locked: false,
            },
            CanvasDrawing {
                id: "drw-avwap".to_owned(),
                kind: DrawingKind::AnchoredVwap,
                points: vec![ChartPoint { time_ms: b48.time_ms, price: b48.close }],
                color_hex: 0xA855F7,
                label: None,
                locked: false,
            },
        ];

        let axis = data.compute_axis_summary();
        let proj = ChartProj::normalized(&data, &axis);

        // Ray extension beyond p1 (at bar ~21, well clear of drw-long at bar 32..44)
        let p0 = proj.project_point(&data.bars, *data.drawings.first().unwrap().points.first().unwrap());
        let p1 = proj.project_point(&data.bars, *data.drawings.first().unwrap().points.get(1).unwrap());
        let ext_x = p1.0 + (p1.0 - p0.0) * 0.6;
        let ext_y = p1.1 + (p1.1 - p0.1) * 0.6;
        assert_eq!(hit_test_drawing(&data, ext_x, ext_y).as_deref(), Some("drw-ray"));

        // Center of Ellipse
        let e0 = proj.project_point(&data.bars, *data.drawings.get(1).unwrap().points.first().unwrap());
        let e1 = proj.project_point(&data.bars, *data.drawings.get(1).unwrap().points.get(1).unwrap());
        assert_eq!(
            hit_test_drawing(&data, (e0.0 + e1.0) * 0.5, (e0.1 + e1.1) * 0.5).as_deref(),
            Some("drw-ellipse")
        );

        // Inside LongPosition target zone
        let (lx0, lx1, y_entry, y_tp, _, _) =
            position_zone_bounds(&proj, &data.bars, &data.drawings.get(2).unwrap().points, true)
                .unwrap();
        assert_eq!(
            hit_test_drawing(&data, (lx0 + lx1) * 0.5, (y_entry + y_tp) * 0.5).as_deref(),
            Some("drw-long")
        );

        // On Anchored VWAP line near bar 54
        let vwap_pts = anchored_vwap_points(&proj, &data.bars, b48.time_ms);
        let sample_pt = *vwap_pts.get(6).unwrap();
        assert_eq!(
            hit_test_drawing(&data, sample_pt.0, sample_pt.1).as_deref(),
            Some("drw-avwap")
        );
    }

    #[test]
    fn right_margin_frac_scales_and_clamps_from_settings() {
        let mut data = make_paint_data(sample_bars(100));
        data.chart_settings.right_margin_bars = 10;
        assert!((data.right_margin_frac() - 0.10).abs() < 1e-6);

        data.chart_settings.right_margin_bars = 0;
        assert!((data.right_margin_frac() - 0.03).abs() < 1e-6);

        data.chart_settings.right_margin_bars = 80;
        assert!((data.right_margin_frac() - 0.28).abs() < 1e-6);
    }

    #[test]
    fn drawing_labels_cover_annotations_fib_ratios_and_date_price_range() {
        let bars = sample_bars(50);
        let b10 = *bars.get(10).unwrap();
        let b28 = *bars.get(28).unwrap();
        let mut data = make_paint_data(bars);
        data.drawings = vec![
            CanvasDrawing {
                id: "txt-1".to_owned(),
                kind: DrawingKind::TextNote,
                points: vec![ChartPoint { time_ms: b10.time_ms, price: 94_500.0 }],
                color_hex: 0x38C0FD,
                label: Some("Breakout Zone".to_owned()),
                locked: false,
            },
            CanvasDrawing {
                id: "call-1".to_owned(),
                kind: DrawingKind::Callout,
                points: vec![
                    ChartPoint { time_ms: b10.time_ms, price: 94_600.0 },
                    ChartPoint { time_ms: b28.time_ms, price: 95_200.0 },
                ],
                color_hex: 0xFF9800,
                label: Some("Liquidity Sweep".to_owned()),
                locked: false,
            },
            CanvasDrawing {
                id: "px-1".to_owned(),
                kind: DrawingKind::PriceLabel,
                points: vec![ChartPoint { time_ms: b10.time_ms, price: 95_125.50 }],
                color_hex: 0x089981,
                label: None,
                locked: false,
            },
            CanvasDrawing {
                id: "flg-1".to_owned(),
                kind: DrawingKind::Flag,
                points: vec![ChartPoint { time_ms: b28.time_ms, price: 95_500.0 }],
                color_hex: 0xF23645,
                label: Some("Event".to_owned()),
                locked: false,
            },
            CanvasDrawing {
                id: "fib-ret".to_owned(),
                kind: DrawingKind::FibRetracement,
                points: vec![
                    ChartPoint { time_ms: b10.time_ms, price: 94_000.0 },
                    ChartPoint { time_ms: b28.time_ms, price: 96_000.0 },
                ],
                color_hex: 0x2962FF,
                label: None,
                locked: false,
            },
            CanvasDrawing {
                id: "fib-ext".to_owned(),
                kind: DrawingKind::FibExtension,
                points: vec![
                    ChartPoint { time_ms: b10.time_ms, price: 94_000.0 },
                    ChartPoint { time_ms: b28.time_ms, price: 96_000.0 },
                ],
                color_hex: 0x9C27B0,
                label: None,
                locked: false,
            },
            CanvasDrawing {
                id: "dpr-1".to_owned(),
                kind: DrawingKind::DatePriceRange,
                points: vec![
                    ChartPoint { time_ms: b10.time_ms, price: 94_000.0 },
                    ChartPoint { time_ms: b28.time_ms, price: 95_240.50 },
                ],
                color_hex: 0x2962FF,
                label: None,
                locked: false,
            },
        ];

        let labels = compute_drawing_labels(&data);
        assert!(labels.iter().any(|l| l.drawing_id == "txt-1" && l.text == "Breakout Zone"));
        assert!(labels.iter().any(|l| l.drawing_id == "call-1" && l.text == "Liquidity Sweep"));
        assert!(labels.iter().any(|l| l.drawing_id == "px-1" && l.text == "95,125.50"));
        assert!(labels.iter().any(|l| l.drawing_id == "flg-1" && l.text == "Event"));

        let fib_ret: Vec<&str> = labels
            .iter()
            .filter(|l| l.drawing_id == "fib-ret")
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(fib_ret.len(), 7);
        assert!(fib_ret.contains(&"0% (94,000.00)"));
        assert!(fib_ret.contains(&"23.6% (94,472.00)"));
        assert!(fib_ret.contains(&"38.2% (94,764.00)"));
        assert!(fib_ret.contains(&"50% (95,000.00)"));
        assert!(fib_ret.contains(&"61.8% (95,236.00)"));
        assert!(fib_ret.contains(&"78.6% (95,572.00)"));
        assert!(fib_ret.contains(&"100% (96,000.00)"));

        let fib_ext: Vec<&str> = labels
            .iter()
            .filter(|l| l.drawing_id == "fib-ext")
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(fib_ext.len(), 9);
        assert!(fib_ext.contains(&"127.2% (96,544.00)"));
        assert!(fib_ext.contains(&"161.8% (97,236.00)"));

        let dpr = labels.iter().find(|l| l.drawing_id == "dpr-1").unwrap();
        assert_eq!(dpr.text, "+1,240.50 (+1.32%) · 18 bars · 4h 30m");
    }

    #[test]
    fn hit_test_anchor_and_canvas_drawing_move_resize_work() {
        let bars = sample_bars(50);
        let b10 = *bars.get(10).unwrap();
        let b30 = *bars.get(30).unwrap();
        let mut data = make_paint_data(bars);
        data.drawings = vec![CanvasDrawing {
            id: "drw-1".to_owned(),
            kind: DrawingKind::Trendline,
            points: vec![
                ChartPoint { time_ms: b10.time_ms, price: b10.close },
                ChartPoint { time_ms: b30.time_ms, price: b30.close },
            ],
            color_hex: 0x38C0FD,
            label: None,
            locked: false,
        }];

        let axis = data.compute_axis_summary();
        let proj = ChartProj::normalized(&data, &axis);
        let p1 = proj.project_point(&data.bars, *data.drawings.first().unwrap().points.get(1).unwrap());
        let hit = hit_test_anchor(&data, p1.0 + 0.003, p1.1 - 0.002).expect("should hit anchor 1");
        assert_eq!(hit.drawing_id, "drw-1");
        assert_eq!(hit.anchor_index, 1);

        let drw = data.drawings.first_mut().unwrap();
        assert!(move_canvas_drawing_by_delta(drw, 900_000, 100.0));
        assert!((drw.points.first().unwrap().price - (b10.close + 100.0)).abs() < 1e-9);
        assert!(resize_canvas_drawing_anchor(
            drw,
            1,
            ChartPoint { time_ms: b30.time_ms, price: 96_500.0 }
        ));
        assert!((drw.points.get(1).unwrap().price - 96_500.0).abs() < 1e-9);
    }

    #[test]
    fn bar_countdown_uses_real_utc_remainder_not_frozen_third() {
        // 15m bar (900s): 200s into bar -> 700s remaining = 11:40
        let (rem1, lbl1) = bar_countdown_at(1_700_000_100 + 200, 900);
        assert_eq!(rem1, 700);
        assert_eq!(lbl1, "11:40");

        // 1 second later -> 699s remaining = 11:39 (strictly ticking!)
        let (rem2, lbl2) = bar_countdown_at(1_700_000_100 + 201, 900);
        assert_eq!(rem2, 699);
        assert_eq!(lbl2, "11:39");

        // 1h bar (3600s): 600s elapsed -> 3000s = 00:50:00
        let (rem_h, lbl_h) = bar_countdown_at(3_600 * 10 + 600, 3_600);
        assert_eq!(rem_h, 3_000);
        assert_eq!(lbl_h, "00:50:00");
    }

    #[test]
    fn footprint_conserves_ohlcv_volume_with_true_poc_and_70_pct_value_area() {
        let bull = Bar::new(1_000, 100.0, 110.0, 98.0, 108.0, 1_000.0).unwrap();
        let fp = compute_bar_footprint(&bull, 8);
        assert_eq!(fp.rows.len(), 8);
        let sum_vol: f64 = fp.rows.iter().map(FootprintRow::total_vol).sum();
        assert!((sum_vol - 1_000.0).abs() < 1e-6, "volume must conserve: {sum_vol}");
        assert!(fp.delta > 0.0, "bullish bar should have net positive delta");

        let va_vol: f64 = fp
            .rows
            .iter()
            .filter(|r| r.in_value_area)
            .map(FootprintRow::total_vol)
            .sum();
        assert!(
            va_vol >= fp.total_volume * 0.70 - 1e-6,
            "Value Area must contain >= 70% of volume: {va_vol} / {}",
            fp.total_volume
        );
        assert!(fp.rows.get(fp.poc_index).unwrap().is_poc);
        assert!(fp.rows.get(fp.poc_index).unwrap().in_value_area);

        // Calling on the exact same bar twice yields bit-identical output (zero bar-index hash noise)
        let fp2 = compute_bar_footprint(&bull, 8);
        assert_eq!(fp, fp2);
    }

    #[test]
    fn tpo_profiles_group_real_sessions_with_letters_poc_and_70_pct_va() {
        // 2 distinct UTC days, 8 hourly bars each
        let day0 = 1_766_016_000_000_i64; // aligned UTC midnight
        let mut bars = Vec::new();
        for d in 0..2_i64 {
            for h in 0..8_i64 {
                let p = 100.0 + (d as f64) * 5.0 + ((h as f64) - 3.5).abs() * 0.6;
                bars.push(
                    Bar::new(
                        day0 + d * 86_400_000 + h * 3_600_000,
                        p,
                        p + 1.5,
                        p - 1.5,
                        p + 0.4,
                        250.0,
                    )
                    .unwrap(),
                );
            }
        }
        let profiles = compute_tpo_profiles(&bars, 16);
        assert_eq!(profiles.len(), 2, "expected 2 UTC day TPO sessions");
        for prof in &profiles {
            let total_tpos: usize = prof.bins.iter().map(|b| b.letters.len()).sum();
            let va_tpos: usize = prof
                .bins
                .iter()
                .filter(|b| b.in_value_area)
                .map(|b| b.letters.len())
                .sum();
            assert!(total_tpos > 0);
            assert!(
                (va_tpos as f64) >= (total_tpos as f64) * 0.70 - 1e-6,
                "TPO Value Area must cover >= 70% of TPOs ({va_tpos}/{total_tpos})"
            );
            assert!(prof.bins.iter().any(|b| b.letters.contains('A')));
            assert!(prof.bins.iter().any(|b| b.letters.contains('H')));
            assert!(prof.vah_price >= prof.poc_price && prof.poc_price >= prof.val_price);
            assert!(prof.ib_high >= prof.ib_low);
        }
    }

    #[test]
    fn price_scale_modes_log_percent_and_indexed_100_roundtrip_accurately() {
        let mut bars = Vec::new();
        for i in 0..20 {
            let p = 100.0 * 1.05_f64.powi(i);
            bars.push(Bar::new(i as i64 * 900_000, p, p * 1.02, p * 0.98, p * 1.01, 100.0).unwrap());
        }
        let data = make_paint_data(bars);

        // Logarithmic midpoint of [100, 400] is geometric mean 200 (not arithmetic 250!)
        let y_200 = project_price_to_y_frac(200.0, 100.0, 400.0, false, PriceScaleMode::Logarithmic);
        let y_mid = PLOT_TOP_FRAC + 0.5 * PLOT_PRICE_FRAC;
        assert!((y_200 - y_mid).abs() < 1e-5, "log midpoint of 100..400 must be 200");

        for mode in PriceScaleMode::ALL {
            for invert in [false, true] {
                let y = project_price_to_y_frac(175.0, 100.0, 400.0, invert, mode);
                let back = unproject_y_frac_to_price(y, 100.0, 400.0, invert, mode);
                assert!(
                    (back - 175.0).abs() < 1e-3,
                    "roundtrip failed for {mode:?} invert={invert}: got {back}"
                );
            }
        }

        // Percent axis formats ticks with `%` and IndexedTo100 formats around 100.00
        let pct_axis = data.compute_axis_summary_with_scale(PriceScaleMode::Percent);
        assert!(!pct_axis.price_ticks.is_empty());
        assert!(pct_axis.price_ticks.iter().all(|t| t.label.ends_with('%')));

        let idx_axis = data.compute_axis_summary_with_scale(PriceScaleMode::IndexedTo100);
        assert!(!idx_axis.price_ticks.is_empty());
        assert!(idx_axis.price_ticks.iter().any(|t| t.label == "100.00"));
    }

    #[test]
    fn crosshair_bar_index_aligns_with_right_margin_frac_for_every_bar() {
        let mut data = make_paint_data(sample_bars(60));
        data.chart_settings.right_margin_bars = 12;
        let rm = data.right_margin_frac();
        let bar_span = 1.0 - rm;
        let step = bar_span / 60.0;

        for expected_idx in [0_usize, 1, 17, 35, 58, 59] {
            let center_x = ((expected_idx as f32) + 0.5) * step;
            assert_eq!(data.bar_index_at_x(center_x), Some(expected_idx));
            assert_eq!(bar_index_for_x_frac(center_x, 60, rm), Some(expected_idx));

            data.crosshair_norm = Some((center_x, 0.5));
            let axis = data.compute_axis_summary();
            let ch = axis.crosshair.expect("crosshair should exist");
            assert_eq!(ch.bar_index, expected_idx);
            assert_eq!(ch.bar.time_ms, data.bars.get(expected_idx).unwrap().time_ms);
        }

        // Hovering inside future right-margin space clamps cleanly to last bar
        assert_eq!(data.bar_index_at_x(0.98), Some(59));
    }

    #[test]
    fn stacked_subpanes_compute_independent_y_bounds_without_crushing_mixed_scales() {
        let pal = galer_theme::DARK_PALETTE;
        let rsi_spec = SubpaneSpec::from_oscillator(
            "rsi-14",
            "RSI 14",
            vec![OscillatorLine {
                name: "RSI".to_owned(),
                color_hex: 0x00B6_D2F9,
                values: vec![Some(35.0), Some(52.0), Some(68.0)],
                histogram: false,
            }],
            true,
            pal,
        );
        let macd_spec = SubpaneSpec::from_oscillator(
            "macd",
            "MACD",
            vec![
                OscillatorLine {
                    name: "MACD".to_owned(),
                    color_hex: 0x0038_BDF8,
                    values: vec![Some(-120.0), Some(45.0), Some(210.0)],
                    histogram: false,
                },
                OscillatorLine {
                    name: "Hist".to_owned(),
                    color_hex: 0x0022_AB94,
                    values: vec![Some(-40.0), Some(15.0), Some(80.0)],
                    histogram: true,
                },
            ],
            false,
            pal,
        );
        let obv_spec = SubpaneSpec::from_oscillator(
            "obv",
            "OBV",
            vec![OscillatorLine {
                name: "OBV".to_owned(),
                color_hex: 0x0034_D399,
                values: vec![Some(1_000_000.0), Some(1_250_000.0), Some(1_500_000.0)],
                histogram: false,
            }],
            false,
            pal,
        );

        assert_eq!(subpane_value_bounds(&rsi_spec), Some((0.0, 100.0)));
        let (macd_lo, macd_hi) = subpane_value_bounds(&macd_spec).unwrap();
        assert!(macd_lo < -120.0 && macd_hi > 210.0 && macd_hi < 300.0);
        let (obv_lo, obv_hi) = subpane_value_bounds(&obv_spec).unwrap();
        assert!(obv_lo < 1_000_000.0 && obv_hi > 1_500_000.0);
        // RSI, MACD, and OBV maintain completely separate Y scales!
        assert!(obv_lo > macd_hi * 100.0);
    }

    #[test]
    fn trade_overlay_lines_hit_test_and_prioritize_draggable_sl_tp() {
        let bars = sample_bars(50);
        let data = make_paint_data(bars);
        let axis = data.compute_axis_summary();
        let entry_p = (axis.min_p + axis.max_p) * 0.5;
        let tp_p = entry_p + (axis.max_p - axis.min_p) * 0.15;
        let sl_p = entry_p - (axis.max_p - axis.min_p) * 0.12;

        let overlays = vec![
            ChartTradeOverlayLine {
                id: "pos-1".to_owned(),
                kind: TradeOverlayKind::PositionEntry,
                price: entry_p,
                qty: 0.5,
                side_buy: true,
                label: "LONG".to_owned(),
                pnl_text: Some("+$240.00".to_owned()),
            },
            ChartTradeOverlayLine {
                id: "tp-1".to_owned(),
                kind: TradeOverlayKind::TakeProfit,
                price: tp_p,
                qty: 0.5,
                side_buy: false,
                label: "TP".to_owned(),
                pnl_text: None,
            },
            ChartTradeOverlayLine {
                id: "sl-1".to_owned(),
                kind: TradeOverlayKind::StopLoss,
                price: sl_p,
                qty: 0.5,
                side_buy: false,
                label: "SL".to_owned(),
                pnl_text: None,
            },
        ];

        let bounds = Bounds::new(point(px(100.0), px(50.0)), gpui::size(px(800.0), px(500.0)));
        let y_tp_frac = project_price_to_y_frac(tp_p, axis.min_p, axis.max_p, false, PriceScaleMode::Linear);
        let y_sl_frac = project_price_to_y_frac(sl_p, axis.min_p, axis.max_p, false, PriceScaleMode::Linear);

        let hit_tp = hit_test_trade_overlay_line(
            point(px(300.0), px(50.0 + y_tp_frac * 500.0 + 2.0)),
            bounds,
            &data,
            &overlays,
            PriceScaleMode::Linear,
            8.0,
        );
        assert_eq!(hit_tp.as_deref(), Some("tp-1"));

        let hit_sl = hit_test_trade_overlay_line(
            point(px(300.0), px(50.0 + y_sl_frac * 500.0 - 3.0)),
            bounds,
            &data,
            &overlays,
            PriceScaleMode::Linear,
            8.0,
        );
        assert_eq!(hit_sl.as_deref(), Some("sl-1"));

        // Far away from all lines misses cleanly
        let miss = hit_test_trade_overlay_line(
            point(px(300.0), px(55.0)),
            bounds,
            &data,
            &overlays,
            PriceScaleMode::Linear,
            6.0,
        );
        assert_eq!(miss, None);
    }

    #[test]
    fn three_point_long_position_computes_live_rr_and_hits_sl_anchor() {
        let bars = sample_bars(50);
        let b10 = *bars.get(10).unwrap();
        let b30 = *bars.get(30).unwrap();
        let mut data = make_paint_data(bars);
        // Entry = 95_000, TP = 96_500 (+1500), SL = 94_500 (-500) => live R:R = 3.0!
        data.drawings = vec![CanvasDrawing {
            id: "pos-3pt".to_owned(),
            kind: DrawingKind::LongPosition,
            points: vec![
                ChartPoint { time_ms: b10.time_ms, price: 95_000.0 },
                ChartPoint { time_ms: b30.time_ms, price: 96_500.0 },
                ChartPoint { time_ms: b30.time_ms, price: 94_500.0 },
            ],
            color_hex: 0x089981,
            label: None,
            locked: false,
        }];

        let axis = data.compute_axis_summary();
        let proj = ChartProj::normalized(&data, &axis);
        let (_, _, _, _, _, rr) =
            position_zone_bounds(&proj, &data.bars, &data.drawings.first().unwrap().points, true)
                .unwrap();
        assert!((rr - 3.0).abs() < 1e-6, "expected live 3:1 R:R, got {rr}");

        // Hit-test the 3rd anchor (Stop Loss at index 2)
        let sl_pt = proj.project_point(
            &data.bars,
            *data.drawings.first().unwrap().points.get(2).unwrap(),
        );
        let anchor_hit = hit_test_anchor(&data, sl_pt.0, sl_pt.1).expect("should hit SL anchor");
        assert_eq!(anchor_hit.drawing_id, "pos-3pt");
        assert_eq!(anchor_hit.anchor_index, 2);
    }

    #[test]
    fn manual_y_range_zoom_pan_and_drawing_hit_testing_align() {
        let bars = sample_bars(50);
        let b20 = *bars.get(20).unwrap();
        let mut data = make_paint_data(bars);
        data.drawings = vec![CanvasDrawing {
            id: "hline-manual".to_owned(),
            kind: DrawingKind::HorizontalLine,
            points: vec![ChartPoint {
                time_ms: b20.time_ms,
                price: 96_000.0,
            }],
            color_hex: 0x38C0FD,
            label: None,
            locked: false,
        }];

        let opts = ChartPaintOptions {
            manual_price_range: Some((90_000.0, 102_000.0)),
            ..ChartPaintOptions::default()
        };
        let axis = data.compute_axis_summary_with_options(&opts);
        assert!((axis.min_p - 90_000.0).abs() < 1e-9);
        assert!((axis.max_p - 102_000.0).abs() < 1e-9);

        // 96_000 is exact midpoint of [90_000, 102_000]
        let mid_y = project_price_to_y_frac(96_000.0, 90_000.0, 102_000.0, false, PriceScaleMode::Linear);
        let (unproj_p, _) = data.price_and_time_at_with_options(0.4, mid_y, &opts).unwrap();
        assert!((unproj_p - 96_000.0).abs() < 1e-3);
        assert_eq!(
            hit_test_drawing_with_options(&data, 0.4, mid_y, &opts).as_deref(),
            Some("hline-manual")
        );

        // Zoom & pan helpers preserve center and shift monotonically
        let zoomed = zoom_price_range_around_center((90_000.0, 102_000.0), 0.5, false);
        assert!((zoomed.0 - 93_000.0).abs() < 1e-6);
        assert!((zoomed.1 - 99_000.0).abs() < 1e-6);

        let panned = pan_price_range((90_000.0, 102_000.0), 0.1, false, false);
        assert!(panned.0 > 90_000.0 && panned.1 > 102_000.0);
        assert!(((panned.1 - panned.0) - 12_000.0).abs() < 1e-6);

        // Clearing manual_price_range snaps cleanly back to Auto-Scale
        let auto_axis = data.compute_axis_summary_with_options(&ChartPaintOptions::default());
        assert!(auto_axis.min_p > 90_000.0 && auto_axis.max_p < 102_000.0);
    }

    #[test]
    fn magnet_snap_ohlc_and_synced_crosshair_work() {
        let bar = Bar::new(1_766_000_000_000, 100.0, 110.0, 92.0, 106.0, 500.0).unwrap();

        // Off never modifies price
        assert!((snap_price_to_ohlc(&bar, 108.5, 100.0, MagnetMode::Off) - 108.5).abs() < 1e-9);
        // Weak snaps within 6% of y_span (<= 6.0): 108.5 -> 110.0 (dist 1.5 <= 6.0)
        assert!((snap_price_to_ohlc(&bar, 108.5, 100.0, MagnetMode::Weak) - 110.0).abs() < 1e-9);
        // Weak does NOT snap outside 6% of y_span: 130.0 (dist 20.0 > 6.0) stays 130.0
        assert!((snap_price_to_ohlc(&bar, 130.0, 100.0, MagnetMode::Weak) - 130.0).abs() < 1e-9);
        // Strong ALWAYS snaps even far away: 130.0 -> 110.0
        assert!((snap_price_to_ohlc(&bar, 130.0, 100.0, MagnetMode::Strong) - 110.0).abs() < 1e-9);

        // Multi-pane synced crosshair resolves matching bar timestamp X fraction
        let bars = sample_bars(50);
        let target_ts = bars.get(25).unwrap().time_ms;
        let data = make_paint_data(bars);
        let opts = ChartPaintOptions {
            synced_crosshair_time_ms: Some(target_ts),
            ..ChartPaintOptions::default()
        };
        let axis = data.compute_axis_summary_with_options(&opts);
        assert!(axis.crosshair.is_none());
        let sx = axis.synced_crosshair_x_frac.expect("synced crosshair X should resolve");
        assert!((0.3..=0.6).contains(&sx));
    }

    #[test]
    fn vpvr_session_breaks_timezone_high_low_measure_box_compare_and_clouds_work() {
        // Build 96 x 15m bars spanning > 1 full UTC day (24h)
        let start_ms = 1_766_016_000_000_i64; // exact UTC midnight
        let mut bars = Vec::new();
        for i in 0..96_usize {
            let wave = ((i as f64) * 0.25).sin() * 120.0;
            let p = 1000.0 + (i as f64) * 2.0 + wave;
            bars.push(
                Bar::new(
                    start_ms + (i as i64) * 900_000,
                    p,
                    p + 25.0,
                    p - 25.0,
                    p + 8.0,
                    100.0 + (i as f64) * 5.0,
                )
                .unwrap(),
            );
        }
        // Add 10 more bars on the next UTC day so a session break exists at bar 96
        for i in 96..106_usize {
            let p = 1200.0 + ((i - 96) as f64) * 5.0;
            bars.push(
                Bar::new(
                    start_ms + (i as i64) * 900_000,
                    p,
                    p + 20.0,
                    p - 20.0,
                    p + 6.0,
                    200.0,
                )
                .unwrap(),
            );
        }

        // Session breaks detect UTC midnight at bar 96
        let breaks_utc = find_session_break_indices(&bars, Timeframe::M15, 0);
        assert_eq!(breaks_utc, vec![96]);

        // Timezone formatting shifts hours cleanly (UTC+8 vs UTC)
        let ts_utc = format_crosshair_timestamp_with_tz(start_ms, 0);
        let ts_plus8 = format_crosshair_timestamp_with_tz(start_ms, 480);
        assert!(ts_utc.ends_with("00:00"));
        assert!(ts_plus8.ends_with("08:00"));
        assert_eq!(format_timezone_label(0), "UTC");
        assert_eq!(format_timezone_label(480), "UTC+8");
        assert_eq!(format_timezone_label(-300), "UTC-5");

        // Visible High / Low markers identify exact extrema
        let ((hi_i, hi_v), (lo_i, lo_v)) = visible_high_low_bars(&bars).unwrap();
        assert!(hi_v >= bars.get(hi_i).unwrap().high - 1e-9);
        assert!(lo_v <= bars.get(lo_i).unwrap().low + 1e-9);
        assert!(bars.iter().all(|b| b.high <= hi_v + 1e-9 && b.low >= lo_v - 1e-9));

        // VPVR conserves 100% of total volume and computes >= 70% Value Area + POC
        let vpvr = compute_vpvr(&bars, 24).expect("VPVR should compute");
        let sum_v: f64 = vpvr.bins.iter().map(VpvrBin::total_volume).sum();
        assert!((sum_v - vpvr.total_volume).abs() < 1e-4);
        let va_v: f64 = vpvr
            .bins
            .iter()
            .filter(|b| b.in_value_area)
            .map(VpvrBin::total_volume)
            .sum();
        assert!(va_v >= vpvr.total_volume * 0.70 - 1e-4);
        assert!(vpvr.vah_price >= vpvr.poc_price && vpvr.poc_price >= vpvr.val_price);

        // Heikin Ashi transform preserves count & ordering invariants
        let ha = compute_heikin_ashi_bars(&bars);
        assert_eq!(ha.len(), bars.len());
        assert!(ha.iter().all(|b| b.high >= b.low && b.high >= b.open && b.high >= b.close));

        // Ruler MeasureBox includes ΔPrice, Δ%, N bars, Duration, and Total Vol
        let mut data = make_paint_data(bars.clone());
        let mbox = MeasureBox {
            start_bar_idx: 10,
            end_bar_idx: 28,
            start_price: 1000.0,
            end_price: 1125.0,
        };
        let summary = compute_measure_box_summary(&data, mbox, &ChartPaintOptions::default())
            .expect("measure box summary should compute");
        assert!(summary.is_up);
        assert_eq!(summary.bar_count, 18);
        assert!((summary.delta_pct - 12.5).abs() < 1e-6);
        assert!(summary.total_volume > 0.0);
        assert!(summary.line1.contains("+125.00 (+12.50%)"));
        assert!(summary.line2.contains("18 bars"));
        assert!(summary.line2.contains("Vol "));

        // Compare % Normalization auto-promotes Linear -> Percent and emits per-compare tags
        let cmp_closes: Vec<f64> = (0..bars.len())
            .map(|i| 50.0 * (1.0 + 0.002 * (i as f64)))
            .collect();
        data.compare_lines = vec![CompareOverlay {
            label: "ETHUSDT".to_owned(),
            color_hex: 0x00F5_9E0B,
            closes: cmp_closes,
        }];
        let cmp_axis = data.compute_axis_summary_with_options(&ChartPaintOptions::default());
        assert_eq!(cmp_axis.effective_scale_mode, PriceScaleMode::Percent);
        assert!(cmp_axis.price_ticks.iter().all(|t| t.label.ends_with('%')));
        assert_eq!(cmp_axis.compare_tags.len(), 1);
        assert!(cmp_axis.compare_tags.first().unwrap().formatted.starts_with("ETHUSDT +"));

        // Indicator clouds extract both Ichimoku Kumo and Bollinger Bands clouds
        let series = BarSeries::from_bars(
            galer_types::InstrumentId::new("BINANCE:BTCUSDT").unwrap(),
            Timeframe::M15,
            bars,
        )
        .unwrap();
        let mut plots = galer_indicators::evaluate_slug(&series, "ichimoku");
        plots.extend(galer_indicators::evaluate_slug(&series, "bb-20"));
        let clouds = extract_indicator_clouds(&plots, 0, series.len());
        assert_eq!(clouds.len(), 2);
        assert_eq!(clouds.first().unwrap().bull_color_hex, 0x0022_AB94);
        assert_eq!(clouds.first().unwrap().bear_color_hex, 0x00F2_3645);
    }
}
