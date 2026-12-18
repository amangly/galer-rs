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
use galer_drawings::{ChartPoint, DrawingKind};
use galer_liquidity::ConsolidatedDepth;
use galer_series::BarSeries;
use galer_theme::{Rgba8, ThemePalette};
use galer_types::{Bar, PriceStyle, SnapMode, Timeframe};
use galer_workspace::ChartSettings;
use gpui::{Bounds, PathBuilder, Pixels, Window, fill, point, px, rgba};

/// Shared fractional vertical layout constants so GPUI's price axis, horizontal gridlines,
/// live price pill, and crosshair price badge align to the single pixel at every window height.
pub const PLOT_TOP_FRAC: f32 = 0.035;
pub const PLOT_PRICE_FRAC: f32 = 0.775;
pub const PLOT_VOL_FRAC: f32 = 0.16;
pub const PLOT_RIGHT_MARGIN_FRAC: f32 = 0.09;

const FIB_RETRACEMENT_LEVELS: &[(f64, u32)] = &[
    (0.0, 0x787B86),
    (0.236, 0xF23645),
    (0.382, 0xFF9800),
    (0.5, 0x4CAF50),
    (0.618, 0x089981),
    (0.786, 0x2962FF),
    (1.0, 0x787B86),
];

const FIB_EXTENSION_LEVELS: &[(f64, u32)] = &[
    (0.0, 0x787B86),
    (0.236, 0xF23645),
    (0.382, 0xFF9800),
    (0.5, 0x4CAF50),
    (0.618, 0x089981),
    (0.786, 0x2962FF),
    (1.0, 0x787B86),
    (1.272, 0x9C27B0),
    (1.618, 0xE91E63),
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

/// Live crosshair tracking readout with exact canvas fractions `[0.0, 1.0]`.
#[derive(Debug, Clone)]
pub struct CrosshairReadout {
    pub x_frac: f32,
    pub y_frac: f32,
    pub price: f64,
    pub time_ms: i64,
    pub price_label: String,
    pub time_label: String,
    pub bar: Bar,
}

/// Computed axis tick labels & crosshair readout shared identically by GPU painter and GPUI overlays.
#[derive(Debug, Clone)]
pub struct AxisSummary {
    pub min_p: f64,
    pub max_p: f64,
    pub price_ticks: Vec<PriceTick>,
    pub time_ticks: Vec<TimeTick>,
    pub last_price: f64,
    pub last_bullish: bool,
    pub last_price_y_frac: f32,
    pub countdown: String,
    pub crosshair: Option<CrosshairReadout>,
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

fn price_to_y_frac(price: f64, min_p: f64, max_p: f64, invert_scale: bool) -> f32 {
    let span = (max_p - min_p).max(1e-9);
    let norm = (price - min_p) / span;
    let from_top = if invert_scale { norm } else { 1.0 - norm };
    PLOT_TOP_FRAC + (from_top as f32) * PLOT_PRICE_FRAC
}

fn y_frac_to_price(ry: f32, min_p: f64, max_p: f64, invert_scale: bool) -> f64 {
    let norm_from_top = (f64::from(ry) - f64::from(PLOT_TOP_FRAC)) / f64::from(PLOT_PRICE_FRAC);
    let span = max_p - min_p;
    if invert_scale {
        min_p + norm_from_top * span
    } else {
        max_p - norm_from_top * span
    }
}

impl CanvasPaintData {
    /// Effective right-side future margin fraction derived from `chart_settings.right_margin_bars`.
    pub fn right_margin_frac(&self) -> f32 {
        ((self.chart_settings.right_margin_bars as f32) / (self.bars.len().max(20) as f32))
            .clamp(0.03, 0.28)
    }

    fn price_range(&self) -> Option<(f64, f64)> {
        let (raw_min, raw_max) = BarSeries::price_bounds(&self.bars)?;
        let span = (raw_max - raw_min).max(1e-6);
        let zoom = if self.y_scale_zoom.is_finite() {
            self.y_scale_zoom.clamp(0.2, 5.0)
        } else {
            1.0
        };
        let top_pad = (span * 0.16) / zoom;
        let bot_pad = (span * 0.10) / zoom;
        let mid = (raw_min + raw_max) * 0.5;
        let half = (span * 0.5) / zoom;
        Some(((mid - half) - bot_pad, (mid + half) + top_pad))
    }

    fn compute_crosshair_at(
        &self,
        raw_x: f32,
        raw_y: f32,
        min_p: f64,
        max_p: f64,
    ) -> Option<CrosshairReadout> {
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

        let (bar, snapped_x_frac, time_ms) = if rx <= bar_span_frac {
            let bar_idx = ((rx / bar_span_frac) * (n as f32))
                .floor()
                .clamp(0.0, (n.saturating_sub(1)) as f32) as usize;
            let b = *self.bars.get(bar_idx)?;
            let cx_frac = (((bar_idx as f32) + 0.5) * step_frac).clamp(0.0, 1.0);
            (b, cx_frac, b.time_ms)
        } else {
            let b = *self.bars.last()?;
            let extra = ((rx - bar_span_frac) / step_frac).ceil().max(1.0) as i64;
            let future_ms = b
                .time_ms
                .saturating_add(extra.saturating_mul(i64::from(self.timeframe.seconds) * 1_000));
            (b, rx, future_ms)
        };

        let raw_price = y_frac_to_price(ry, min_p, max_p, invert);
        let span = (max_p - min_p).max(1e-9);

        let (final_x_frac, final_y_frac, final_price) = match self.snap_mode {
            SnapMode::Off => (rx, ry, raw_price),
            SnapMode::Weak | SnapMode::Strong => {
                let candidates = [bar.open, bar.high, bar.low, bar.close];
                let nearest = candidates
                    .into_iter()
                    .min_by(|a, b| {
                        (a - raw_price)
                            .abs()
                            .total_cmp(&(b - raw_price).abs())
                    })
                    .unwrap_or(raw_price);
                let use_snap = self.snap_mode == SnapMode::Strong
                    || ((nearest - raw_price).abs() / span) <= 0.06;
                if use_snap && rx <= bar_span_frac {
                    let sy = price_to_y_frac(nearest, min_p, max_p, invert).clamp(0.0, 1.0);
                    (snapped_x_frac, sy, nearest)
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
            price_label: format_price(final_price),
            time_label: format_crosshair_timestamp(time_ms),
            bar,
        })
    }

    pub fn compute_axis_summary(&self) -> AxisSummary {
        let Some((min_p, max_p)) = self.price_range() else {
            return AxisSummary {
                min_p: 0.0,
                max_p: 1.0,
                price_ticks: Vec::new(),
                time_ticks: Vec::new(),
                last_price: 0.0,
                last_bullish: true,
                last_price_y_frac: 0.5,
                countdown: "00:00".to_owned(),
                crosshair: None,
            };
        };
        let invert = self.chart_settings.invert_scale;
        let right_margin = self.right_margin_frac();

        // 1. TradingView PriceTickSpanCalculator: round human price levels (top-to-bottom order)
        let tick_span = nice_price_tick_span(max_p, min_p, 7);
        let first_k = (min_p / tick_span).ceil() as i64;
        let last_k = (max_p / tick_span).floor() as i64;
        let mut price_ticks = Vec::new();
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
            let y_frac = price_to_y_frac(val, min_p, max_p, invert)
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

        // 2. TradingView Weighted TimeTickMarks using effective right_margin_frac
        let time_ticks = compute_weighted_time_ticks_with_margin(&self.bars, right_margin);

        // 3. Last price + countdown pill coordinates
        let last = self.bars.last().copied();
        let last_price = last.map_or(0.0, |b| b.close);
        let last_bullish = last.is_none_or(Bar::is_bullish);
        let last_price_y_frac = price_to_y_frac(last_price, min_p, max_p, invert)
            .clamp(PLOT_TOP_FRAC, PLOT_TOP_FRAC + PLOT_PRICE_FRAC);

        let rem_secs = (self.timeframe.seconds / 3).max(15);
        let countdown = format!("{:02}:{:02}", rem_secs / 60, rem_secs % 60);

        // 4. Exact zero-offset interactive crosshair readout
        let crosshair = self
            .crosshair_norm
            .and_then(|(raw_x, raw_y)| self.compute_crosshair_at(raw_x, raw_y, min_p, max_p));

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
        }
    }

    /// Converts an exact canvas-normalized cursor `(raw_x, raw_y)` into `(price, time_ms)`.
    pub fn price_and_time_at(&self, raw_x: f32, raw_y: f32) -> Option<(f64, i64)> {
        let (min_p, max_p) = self.price_range()?;
        self.compute_crosshair_at(raw_x, raw_y, min_p, max_p)
            .map(|ch| (ch.price, ch.time_ms))
    }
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
    let n = bars.len();
    if n == 0 {
        return Vec::new();
    }
    let bar_span_frac = (1.0 - right_margin_frac.clamp(0.0, 0.45)).max(0.2);
    let min_gap_frac = 0.135_f32;

    let mut candidates: Vec<(u8, usize, String, f32, bool)> = Vec::with_capacity(n);
    let mut prev_day: Option<i64> = None;
    let mut prev_month: Option<(i64, u32)> = None;

    for (i, bar) in bars.iter().enumerate() {
        let day = bar.time_ms.div_euclid(86_400_000);
        let (year, month, dom) = civil_from_days(day);
        let secs = bar.time_ms.div_euclid(1_000).rem_euclid(86_400);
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
    tf_ms: i64,
}

impl ChartProj {
    fn for_bounds(bounds: Bounds<Pixels>, data: &CanvasPaintData, axis: &AxisSummary) -> Self {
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
            tf_ms: (i64::from(data.timeframe.seconds) * 1_000).max(1),
        }
    }

    fn normalized(data: &CanvasPaintData, axis: &AxisSummary) -> Self {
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
            tf_ms: (i64::from(data.timeframe.seconds) * 1_000).max(1),
        }
    }

    fn bar_center_x(&self, idx: usize) -> f32 {
        self.bx + ((idx as f32) + 0.5) * self.step_x
    }

    fn price_to_y(&self, price: f64) -> f32 {
        let span = (self.max_p - self.min_p).max(1e-9);
        let norm = (price - self.min_p) / span;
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
) -> Option<(f32, f32, f32, f32, f32)> {
    let p0 = *points.first()?;
    let a = proj.project_point(bars, p0);
    let b_opt = points.get(1).map(|&p| (p, proj.project_point(bars, p)));
    let target_diff = match b_opt {
        Some((p1, _)) if (p1.price - p0.price).abs() > 1e-9 => (p1.price - p0.price).abs(),
        _ => (p0.price.abs() * 0.02).max((proj.max_p - proj.min_p) * 0.08),
    };
    let (tp_price, sl_price) = if is_long {
        (p0.price + target_diff, p0.price - target_diff * 0.5)
    } else {
        (p0.price - target_diff, p0.price + target_diff * 0.5)
    };
    let y_entry = proj.price_to_y(p0.price);
    let y_tp = proj.price_to_y(tp_price);
    let y_sl = proj.price_to_y(sl_price);
    let min_w = (proj.step_x * 6.0).max(proj.bw * 0.06);
    let (x0, mut x1) = match b_opt {
        Some((_, b)) => (a.0.min(b.0), a.0.max(b.0)),
        None => (a.0, a.0 + min_w),
    };
    if x1 - x0 < min_w {
        x1 = x0 + min_w;
    }
    Some((x0, x1, y_entry, y_tp, y_sl))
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
            let Some((x0, x1, y_entry, y_tp, y_sl)) =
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

/// Hit-tests drawings at normalized canvas coordinates `(rx, ry)` for Eraser click/drag deletion.
#[allow(dead_code)]
pub fn hit_test_drawing(data: &CanvasPaintData, rx: f32, ry: f32) -> Option<String> {
    if data.bars.is_empty() || data.drawings.is_empty() {
        return None;
    }
    let axis = data.compute_axis_summary();
    let proj = ChartProj::normalized(data, &axis);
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

fn format_crosshair_timestamp(time_ms: i64) -> String {
    let day = time_ms.div_euclid(86_400_000);
    let (_, m, d) = civil_from_days(day);
    let secs = time_ms.div_euclid(1_000).rem_euclid(86_400);
    let hh = secs / 3_600;
    let mm = (secs % 3_600) / 60;
    format!("{} {d} {hh:02}:{mm:02}", month_abbrev(m))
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

fn paint_anchor(proj: &ChartProj, pt: (f32, f32), col: gpui::Rgba, window: &mut Window) {
    if pt.0 >= proj.bx - 4.0
        && pt.0 <= proj.right() + 4.0
        && pt.1 >= proj.by - 4.0
        && pt.1 <= proj.bottom() + 4.0
    {
        paint_quad((pt.0 - 2.0).round(), (pt.1 - 2.0).round(), 4.0, 4.0, col, window);
    }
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
        let col = to_gpui_rgba(if bar.is_bullish() { pal.up } else { pal.down });
        let y_hi = proj.price_to_y_plot(bar.high).round();
        let y_lo = proj.price_to_y_plot(bar.low).round();
        let y_op = proj.price_to_y_plot(bar.open).round();
        let y_cl = proj.price_to_y_plot(bar.close).round();
        let top = y_op.min(y_cl);
        let bottom = y_op.max(y_cl);
        let body_h = (bottom - top).max(1.0);
        let wick_top = y_hi.min(y_lo);
        let wick_bot = y_hi.max(y_lo);

        if top > wick_top {
            paint_quad(cx, wick_top, 1.0, top - wick_top, col, window);
        }
        if wick_bot > bottom {
            paint_quad(cx, bottom + 1.0, 1.0, (wick_bot - bottom).max(1.0), col, window);
        }

        let left = cx - half_body;
        if hollow && bar.is_bullish() && body_w >= 3.0 {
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
        paint_quad(cx, top, 1.0, (bot - top).max(1.0), col, window);
        paint_quad(cx - tick, y_op, tick, 1.0, col, window);
        paint_quad(cx, y_cl, tick + 1.0, 1.0, col, window);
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

fn paint_baseline(proj: &ChartProj, bars: &[Bar], pal: ThemePalette, window: &mut Window) {
    let Some(first) = bars.first() else {
        return;
    };
    let base_price = first.close;
    let base_y = proj.price_to_y_plot(base_price);

    let mid_col = to_gpui_rgba(Rgba8::rgba(pal.fg_muted.r, pal.fg_muted.g, pal.fg_muted.b, 130));
    paint_dashed_h(proj.bx, proj.right(), base_y.round(), 4.0, 4.0, mid_col, window);

    let up_fill = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 48));
    let dn_fill = to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 48));
    let mut up_stroke = PathBuilder::stroke(px(1.75));
    let mut dn_stroke = PathBuilder::stroke(px(1.75));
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

fn paint_footprint(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    max_vol: f64,
    body_w: f32,
    window: &mut Window,
) {
    let max_micro_w = (proj.step_x * 0.44).max(2.0);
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

        let rows = ((range_h / 4.0).floor().clamp(3.0, 9.0)) as usize;
        let row_h = (range_h / (rows as f32)).max(1.0);
        let vol_scale = ((bar.volume / max_vol).clamp(0.15, 1.0)).sqrt();
        let price_range = (bar.high - bar.low).max(1e-9);
        let close_bias = ((bar.close - bar.open) / price_range).clamp(-1.0, 1.0);

        for r in 0..rows {
            let frac = (r as f64 + 0.5) / (rows as f64);
            let wave = (((i.wrapping_mul(19).wrapping_add(r.wrapping_mul(37))) % 100) as f64) / 100.0;
            let buy_strength =
                ((0.35 + 0.45 * (1.0 - frac) + 0.25 * close_bias.max(0.0) + 0.25 * wave) * vol_scale)
                    .clamp(0.12, 1.0);
            let sell_strength =
                ((0.35 + 0.45 * frac + 0.25 * (-close_bias).max(0.0) + 0.25 * (1.0 - wave)) * vol_scale)
                    .clamp(0.12, 1.0);
            let ry = (range_top + (r as f32) * row_h).round();
            let bar_h = (row_h - 1.0).clamp(1.0, 3.0);
            let buy_w = ((buy_strength as f32) * max_micro_w).round().max(1.0);
            let sell_w = ((sell_strength as f32) * max_micro_w).round().max(1.0);

            let buy_alpha = if buy_strength > sell_strength * 1.25 { 225 } else { 150 };
            let sell_alpha = if sell_strength > buy_strength * 1.25 { 225 } else { 150 };
            paint_quad(
                cx + 1.0,
                ry,
                buy_w,
                bar_h,
                to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, buy_alpha)),
                window,
            );
            paint_quad(
                cx - sell_w,
                ry,
                sell_w,
                bar_h,
                to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, sell_alpha)),
                window,
            );
        }

        // Hollow candlestick frame around body
        let frame_w = body_w.max(3.0);
        let frame_half = ((frame_w - 1.0) * 0.5).floor();
        let frame_col = to_gpui_rgba(Rgba8::rgba(col.r, col.g, col.b, 220));
        paint_rect_border(cx - frame_half, top, frame_w, body_h, 1.0, frame_col, window);
    }
}

fn paint_tpo(proj: &ChartProj, bars: &[Bar], pal: ThemePalette, window: &mut Window) {
    let n = bars.len();
    if n == 0 {
        return;
    }
    let cluster_size = (n / 6).clamp(4, 24);
    const TPO_BINS: usize = 16;
    let divider_col = to_gpui_rgba(Rgba8::rgba(
        pal.border_strong.r,
        pal.border_strong.g,
        pal.border_strong.b,
        95,
    ));

    let mut start = 0_usize;
    while start < n {
        let end = (start + cluster_size).min(n);
        let Some(slice) = bars.get(start..end) else {
            break;
        };
        let Some((c_low, c_high)) = BarSeries::price_bounds(slice) else {
            start = end;
            continue;
        };
        let c_span = (c_high - c_low).max(1e-6);
        let mut counts = [0_u32; TPO_BINS];
        for bar in slice {
            for (b_idx, slot) in counts.iter_mut().enumerate() {
                let lo = c_low + ((b_idx as f64) / (TPO_BINS as f64)) * c_span;
                let hi = c_low + (((b_idx + 1) as f64) / (TPO_BINS as f64)) * c_span;
                if bar.high >= lo && bar.low <= hi {
                    *slot = slot.saturating_add(1);
                }
            }
        }
        let max_cnt = counts.iter().copied().max().unwrap_or(1).max(1);
        let poc_idx = counts
            .iter()
            .enumerate()
            .max_by_key(|&(_, &c)| c)
            .map_or(0, |(idx, _)| idx);

        let cluster_x = (proj.bx + (start as f32) * proj.step_x).round();
        let cluster_w = (((end - start) as f32) * proj.step_x).max(4.0);
        paint_quad(
            cluster_x,
            proj.by + proj.pad_t,
            1.0,
            proj.price_h,
            divider_col,
            window,
        );

        let cell_stride = ((cluster_w - 3.0) / (max_cnt as f32)).clamp(2.0, 6.0);
        let cell_w = (cell_stride - 1.0).max(1.0);

        for (b_idx, &cnt) in counts.iter().enumerate() {
            if cnt == 0 {
                continue;
            }
            let p_lo = c_low + ((b_idx as f64) / (TPO_BINS as f64)) * c_span;
            let p_hi = c_low + (((b_idx + 1) as f64) / (TPO_BINS as f64)) * c_span;
            let y0 = proj.price_to_y_plot(p_hi).round();
            let y1 = proj.price_to_y_plot(p_lo).round();
            let top = y0.min(y1);
            let h = ((y0 - y1).abs() - 1.0).max(2.0);

            let is_poc = b_idx == poc_idx;
            let is_va = cnt.saturating_mul(2) >= max_cnt;
            let col = if is_poc {
                to_gpui_rgba(Rgba8::rgba(
                    pal.flare_warm.r,
                    pal.flare_warm.g,
                    pal.flare_warm.b,
                    235,
                ))
            } else if is_va {
                to_gpui_rgba(Rgba8::rgba(
                    pal.accent_bright.r,
                    pal.accent_bright.g,
                    pal.accent_bright.b,
                    180,
                ))
            } else {
                to_gpui_rgba(Rgba8::rgba(pal.accent.r, pal.accent.g, pal.accent.b, 115))
            };

            for k in 0..cnt {
                let tx = cluster_x + 2.0 + (k as f32) * cell_stride;
                if tx + cell_w <= cluster_x + cluster_w {
                    paint_quad(tx, top, cell_w, h, col, window);
                }
            }
        }
        start = end;
    }
}

fn paint_compare_overlays(
    proj: &ChartProj,
    bars: &[Bar],
    compares: &[CompareOverlay],
    window: &mut Window,
) {
    let Some(ref_main) = bars
        .first()
        .map(|b| b.close)
        .filter(|v| v.is_finite() && v.abs() > 1e-12)
    else {
        return;
    };
    let n = bars.len();
    for cmp in compares {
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
        let mut pb = PathBuilder::stroke(px(1.4));
        let mut has_seg = false;
        for (j, &c) in slice.iter().enumerate() {
            let norm_p = ref_main * (c / ref_cmp);
            let cx = proj.bar_center_x(offset + j);
            let cy = proj.price_to_y_plot(norm_p);
            if j == 0 {
                pb.move_to(point(px(cx), px(cy)));
            } else {
                pb.line_to(point(px(cx), px(cy)));
                has_seg = true;
            }
        }
        if has_seg && let Ok(path) = pb.build() {
            window.paint_path(path, hex_color_alpha(cmp.color_hex, 220));
        }
    }
}

fn paint_fib_drawing(
    proj: &ChartProj,
    bars: &[Bar],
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

    let mut prev_y: Option<f32> = None;
    for &(lvl, hex) in levels {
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
            paint_quad(
                x0,
                y.round(),
                span_w,
                1.25,
                hex_color_alpha(hex, scale_alpha(220, alpha_scale)),
                window,
            );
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

fn paint_position_drawing(
    proj: &ChartProj,
    bars: &[Bar],
    pal: ThemePalette,
    drawing: &CanvasDrawing,
    alpha_scale: f32,
    window: &mut Window,
) {
    let is_long = drawing.kind == DrawingKind::LongPosition;
    let Some((x0_raw, x1_raw, y_entry, y_tp, y_sl)) =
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

    let up_fill = to_gpui_rgba(Rgba8::rgba(
        pal.up.r,
        pal.up.g,
        pal.up.b,
        scale_alpha(48, alpha_scale),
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
        scale_alpha(48, alpha_scale),
    ));
    let dn_edge = to_gpui_rgba(Rgba8::rgba(
        pal.down.r,
        pal.down.g,
        pal.down.b,
        scale_alpha(220, alpha_scale),
    ));

    let tp_top = y_entry.min(y_tp).clamp(proj.by, proj.bottom());
    let tp_bot = y_entry.max(y_tp).clamp(proj.by, proj.bottom());
    if tp_bot > tp_top {
        paint_quad(x0, tp_top, w, tp_bot - tp_top, up_fill, window);
    }
    if y_tp >= proj.by && y_tp <= proj.bottom() {
        paint_quad(x0, y_tp.round(), w, 1.25, up_edge, window);
    }

    let sl_top = y_entry.min(y_sl).clamp(proj.by, proj.bottom());
    let sl_bot = y_entry.max(y_sl).clamp(proj.by, proj.bottom());
    if sl_bot > sl_top {
        paint_quad(x0, sl_top, w, sl_bot - sl_top, dn_fill, window);
    }
    if y_sl >= proj.by && y_sl <= proj.bottom() {
        paint_quad(x0, y_sl.round(), w, 1.25, dn_edge, window);
    }

    if y_entry >= proj.by && y_entry <= proj.bottom() {
        let entry_c = to_gpui_rgba(Rgba8::rgba(
            pal.fg_bright.r,
            pal.fg_bright.g,
            pal.fg_bright.b,
            scale_alpha(225, alpha_scale),
        ));
        paint_quad(x0, y_entry.round(), w, 1.5, entry_c, window);
    }
}

fn paint_box_drawing(
    proj: &ChartProj,
    a: (f32, f32),
    b: (f32, f32),
    drawing: &CanvasDrawing,
    alpha_scale: f32,
    window: &mut Window,
) {
    let x0 = a.0.min(b.0).clamp(proj.bx, proj.right());
    let x1 = a.0.max(b.0).clamp(proj.bx, proj.right());
    let y0 = a.1.min(b.1).clamp(proj.by, proj.bottom());
    let y1 = a.1.max(b.1).clamp(proj.by, proj.bottom());
    let w = (x1 - x0).max(2.0);
    let h = (y1 - y0).max(2.0);

    let fill_alpha = match drawing.kind {
        DrawingKind::OrderBlock => 44,
        DrawingKind::FairValueGap => 40,
        _ => 36,
    };
    let fill_col = hex_color_alpha(drawing.color_hex, scale_alpha(fill_alpha, alpha_scale));
    let stroke_col = hex_color_alpha(drawing.color_hex, scale_alpha(230, alpha_scale));
    paint_quad(x0, y0, w, h, fill_col, window);
    paint_rect_border(x0, y0, w, h, 1.25, stroke_col, window);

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
        }
        DrawingKind::OrderBlock => {
            paint_quad(x0, y0, 3.5_f32.min(w), h, stroke_col, window);
        }
        DrawingKind::DatePriceRange => {
            paint_double_arrows_in_box(x0, y0, x0 + w, y0 + h, stroke_col, window);
        }
        _ => {}
    }

    paint_anchor(proj, a, stroke_col, window);
    paint_anchor(proj, b, stroke_col, window);
}

fn paint_ellipse_drawing(
    proj: &ChartProj,
    a: (f32, f32),
    b: (f32, f32),
    color_hex: u32,
    alpha_scale: f32,
    window: &mut Window,
) {
    let cx = (a.0 + b.0) * 0.5;
    let cy = (a.1 + b.1) * 0.5;
    let rx = ((b.0 - a.0).abs() * 0.5).max(2.0);
    let ry = ((b.1 - a.1).abs() * 0.5).max(2.0);
    let segs = 28_usize;

    let mut fill_pb = PathBuilder::fill();
    let mut stroke_pb = PathBuilder::stroke(px(1.5));
    for i in 0..=segs {
        let theta = ((i as f32) / (segs as f32)) * std::f32::consts::TAU;
        let x = (cx + rx * theta.cos()).clamp(proj.bx - 2.0, proj.right() + 2.0);
        let y = (cy + ry * theta.sin()).clamp(proj.by - 2.0, proj.bottom() + 2.0);
        let pt = point(px(x), px(y));
        if i == 0 {
            fill_pb.move_to(pt);
            stroke_pb.move_to(pt);
        } else {
            fill_pb.line_to(pt);
            stroke_pb.line_to(pt);
        }
    }
    fill_pb.close();
    if let Ok(path) = fill_pb.build() {
        window.paint_path(path, hex_color_alpha(color_hex, scale_alpha(34, alpha_scale)));
    }
    if let Ok(path) = stroke_pb.build() {
        window.paint_path(path, hex_color_alpha(color_hex, scale_alpha(230, alpha_scale)));
    }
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

fn paint_annotation_drawing(
    proj: &ChartProj,
    a: (f32, f32),
    b_opt: Option<(f32, f32)>,
    drawing: &CanvasDrawing,
    alpha_scale: f32,
    window: &mut Window,
) {
    let stroke_col = hex_color_alpha(drawing.color_hex, scale_alpha(235, alpha_scale));
    let fill_col = hex_color_alpha(drawing.color_hex, scale_alpha(52, alpha_scale));
    match drawing.kind {
        DrawingKind::TextNote => {
            let x = (a.0 - 9.0).clamp(proj.bx, proj.right() - 18.0).round();
            let y = (a.1 - 8.0).clamp(proj.by, proj.bottom() - 16.0).round();
            paint_quad(x, y, 18.0, 16.0, fill_col, window);
            paint_rect_border(x, y, 18.0, 16.0, 1.25, stroke_col, window);
            // Crisp 'T' mark
            paint_quad(x + 5.0, y + 4.0, 8.0, 1.5, stroke_col, window);
            paint_quad(x + 8.5, y + 4.0, 1.5, 8.0, stroke_col, window);
        }
        DrawingKind::Callout => {
            let b = b_opt.unwrap_or((a.0 + 28.0, a.1 - 24.0));
            if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
                paint_stroke_segment(ca, cb, 1.35, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
            let bx_c = (b.0 - 11.0).clamp(proj.bx, proj.right() - 22.0).round();
            let by_c = (b.1 - 8.0).clamp(proj.by, proj.bottom() - 16.0).round();
            paint_quad(bx_c, by_c, 22.0, 16.0, fill_col, window);
            paint_rect_border(bx_c, by_c, 22.0, 16.0, 1.25, stroke_col, window);
            paint_quad(bx_c + 4.0, by_c + 5.0, 14.0, 1.5, stroke_col, window);
            paint_quad(bx_c + 4.0, by_c + 9.5, 9.0, 1.5, stroke_col, window);
        }
        DrawingKind::PriceLabel => {
            let ax = a.0.clamp(proj.bx, proj.right() - 28.0);
            let ay = a.1.clamp(proj.by + 8.0, proj.bottom() - 8.0);
            let tag = [
                (ax, ay),
                (ax + 7.0, ay - 7.0),
                (ax + 28.0, ay - 7.0),
                (ax + 28.0, ay + 7.0),
                (ax + 7.0, ay + 7.0),
            ];
            paint_polygon_filled(
                &tag,
                hex_color_alpha(drawing.color_hex, scale_alpha(68, alpha_scale)),
                stroke_col,
                1.25,
                window,
            );
            paint_anchor(proj, (ax, ay), stroke_col, window);
        }
        DrawingKind::Flag => {
            let ax = a.0.clamp(proj.bx + 2.0, proj.right() - 16.0);
            let ay = a.1.clamp(proj.by + 20.0, proj.bottom() - 2.0);
            paint_quad(ax.round(), (ay - 18.0).round(), 1.5, 18.0, stroke_col, window);
            let pennant = [(ax + 1.0, ay - 18.0), (ax + 14.0, ay - 13.5), (ax + 1.0, ay - 9.0)];
            paint_polygon_filled(
                &pennant,
                hex_color_alpha(drawing.color_hex, scale_alpha(190, alpha_scale)),
                stroke_col,
                1.0,
                window,
            );
            paint_anchor(proj, (ax, ay), stroke_col, window);
        }
        _ => {}
    }
}

fn paint_drawing(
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
    let b_opt = drawing.points.get(1).map(|&p| proj.project_point(bars, p));
    let stroke_col = hex_color_alpha(drawing.color_hex, scale_alpha(240, alpha_scale));
    let fill_col = hex_color_alpha(drawing.color_hex, scale_alpha(34, alpha_scale));

    match drawing.kind {
        DrawingKind::Trendline => {
            if let Some(b) = b_opt {
                if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
                    paint_stroke_segment(ca, cb, 1.75, stroke_col, window);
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
                    paint_stroke_segment(ca, cb, 1.75, stroke_col, window);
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
                    paint_stroke_segment(ca, cb, 1.75, stroke_col, window);
                }
                paint_anchor(proj, b, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::HorizontalLine => {
            if a.1 >= proj.by && a.1 <= proj.bottom() {
                paint_quad(proj.bx, a.1.round(), proj.bw, 1.5, stroke_col, window);
            }
        }
        DrawingKind::HorizontalRay => {
            if a.1 >= proj.by && a.1 <= proj.bottom() {
                let sx = a.0.clamp(proj.bx, proj.right());
                paint_quad(sx, a.1.round(), proj.right() - sx, 1.5, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::VerticalLine => {
            if a.0 >= proj.bx && a.0 <= proj.right() {
                paint_quad(a.0.round(), proj.by, 1.5, proj.bh, stroke_col, window);
            }
        }
        DrawingKind::CrossLine => {
            if a.1 >= proj.by && a.1 <= proj.bottom() {
                paint_quad(proj.bx, a.1.round(), proj.bw, 1.25, stroke_col, window);
            }
            if a.0 >= proj.bx && a.0 <= proj.right() {
                paint_quad(a.0.round(), proj.by, 1.25, proj.bh, stroke_col, window);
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
                    paint_stroke_segment(ca, cb, 1.5, stroke_col, window);
                }
                if let Some((ca2, cb2)) = clip_parametric_line(proj, a2, b2, (0.0, 1.0)) {
                    paint_stroke_segment(ca2, cb2, 1.5, stroke_col, window);
                }
                let mid_a = (a.0, a.1 + dy * 0.5);
                let mid_b = (b.0, b.1 + dy * 0.5);
                if let Some((cm1, cm2)) = clip_parametric_line(proj, mid_a, mid_b, (0.0, 1.0)) {
                    paint_stroke_segment(
                        cm1,
                        cm2,
                        1.0,
                        hex_color_alpha(drawing.color_hex, scale_alpha(120, alpha_scale)),
                        window,
                    );
                }
                paint_anchor(proj, b, stroke_col, window);
                paint_anchor(proj, a2, stroke_col, window);
                paint_anchor(proj, b2, stroke_col, window);
            }
            paint_anchor(proj, a, stroke_col, window);
        }
        DrawingKind::FibRetracement | DrawingKind::FibExtension => {
            paint_fib_drawing(proj, bars, drawing, alpha_scale, window);
        }
        DrawingKind::Rectangle
        | DrawingKind::FairValueGap
        | DrawingKind::OrderBlock
        | DrawingKind::DatePriceRange => {
            let b = b_opt.unwrap_or((a.0 + proj.bw * 0.12, a.1 + proj.bh * 0.08));
            paint_box_drawing(proj, a, b, drawing, alpha_scale, window);
        }
        DrawingKind::Ellipse => {
            let b = b_opt.unwrap_or((a.0 + proj.bw * 0.12, a.1 + proj.bh * 0.10));
            paint_ellipse_drawing(proj, a, b, drawing.color_hex, alpha_scale, window);
        }
        DrawingKind::Triangle => {
            if let Some(tri) = triangle_vertices(proj, bars, &drawing.points) {
                let [v0, v1, v2] = tri;
                let clamped = [
                    (v0.0.clamp(proj.bx, proj.right()), v0.1.clamp(proj.by, proj.bottom())),
                    (v1.0.clamp(proj.bx, proj.right()), v1.1.clamp(proj.by, proj.bottom())),
                    (v2.0.clamp(proj.bx, proj.right()), v2.1.clamp(proj.by, proj.bottom())),
                ];
                paint_polygon_filled(&clamped, fill_col, stroke_col, 1.5, window);
                for v in tri {
                    paint_anchor(proj, v, stroke_col, window);
                }
            }
        }
        DrawingKind::Brush => {
            let pts: Vec<(f32, f32)> = drawing
                .points
                .iter()
                .map(|&pt| proj.project_point(bars, pt))
                .collect();
            if pts.len() < 2 {
                paint_anchor(proj, a, stroke_col, window);
            } else {
                let mut pb = PathBuilder::stroke(px(1.75));
                for (i, &(x, y)) in pts.iter().enumerate() {
                    let pt = point(
                        px(x.clamp(proj.bx, proj.right())),
                        px(y.clamp(proj.by, proj.bottom())),
                    );
                    if i == 0 {
                        pb.move_to(pt);
                    } else {
                        pb.line_to(pt);
                    }
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
        }
        DrawingKind::Arrow => {
            if let Some(b) = b_opt {
                if let Some((ca, cb)) = clip_parametric_line(proj, a, b, (0.0, 1.0)) {
                    paint_stroke_segment(ca, cb, 1.75, stroke_col, window);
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
                let mut pb = PathBuilder::stroke(px(1.6));
                for (i, &(x, y)) in pts.iter().enumerate() {
                    let pt = point(
                        px(x.clamp(proj.bx, proj.right())),
                        px(y.clamp(proj.by, proj.bottom())),
                    );
                    if i == 0 {
                        pb.move_to(pt);
                    } else {
                        pb.line_to(pt);
                    }
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
            for &v in &pts {
                paint_anchor(proj, v, stroke_col, window);
            }
        }
        DrawingKind::LongPosition | DrawingKind::ShortPosition => {
            paint_position_drawing(proj, bars, pal, drawing, alpha_scale, window);
        }
        DrawingKind::AnchoredVwap => {
            let pts = anchored_vwap_points(proj, bars, p0.time_ms);
            if pts.len() >= 2 {
                let mut pb = PathBuilder::stroke(px(1.75));
                for (i, &(x, y)) in pts.iter().enumerate() {
                    let pt = point(
                        px(x.clamp(proj.bx, proj.right())),
                        px(y.clamp(proj.by, proj.bottom())),
                    );
                    if i == 0 {
                        pb.move_to(pt);
                    } else {
                        pb.line_to(pt);
                    }
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_col);
                }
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
            paint_annotation_drawing(proj, a, b_opt, drawing, alpha_scale, window);
        }
    }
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
pub fn paint_gpui_chart(bounds: Bounds<Pixels>, data: &CanvasPaintData, window: &mut Window) {
    let pal = data.palette;
    let axis = data.compute_axis_summary();
    let proj = ChartProj::for_bounds(bounds, data, &axis);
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

    // Optional Bid / Ask dashed reference lines from L2 consolidated NBBO
    if data.chart_settings.show_bid_ask
        && let Some(depth) = &data.depth
    {
        if let Some(best_bid) = depth
            .bids
            .iter()
            .map(|l| l.price)
            .max_by(f64::total_cmp)
            && best_bid >= proj.min_p
            && best_bid <= proj.max_p
        {
            let y_bid = proj.price_to_y_plot(best_bid).round();
            let col = to_gpui_rgba(Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 155));
            paint_dashed_h(proj.bx, proj.right(), y_bid, 4.0, 4.0, col, window);
        }
        if let Some(best_ask) = depth
            .asks
            .iter()
            .map(|l| l.price)
            .min_by(f64::total_cmp)
            && best_ask >= proj.min_p
            && best_ask <= proj.max_p
        {
            let y_ask = proj.price_to_y_plot(best_ask).round();
            let col = to_gpui_rgba(Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 155));
            paint_dashed_h(proj.bx, proj.right(), y_ask, 4.0, 4.0, col, window);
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

    // 4. All 12 PriceStyles rendered cleanly via GPU quads & PathBuilder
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
            paint_baseline(&proj, &data.bars, pal, window);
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

    // 5. Compare overlays (normalized onto visible main-series scale)
    paint_compare_overlays(&proj, &data.bars, &data.compare_lines, window);

    // 6. Smooth GPU vector polylines for overlay indicators (EMA, SMA, VWAP, BB, Swings)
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

    // 7. User multi-point drawings (all 26 DrawingKinds) + live rubber-band preview
    if data.drawings.is_empty() {
        for (color_hex, price) in &data.drawing_prices {
            if *price >= proj.min_p && *price <= proj.max_p {
                let y = proj.price_to_y_plot(*price).round();
                paint_quad(proj.bx, y, proj.bw, 1.25, hex_color(*color_hex), window);
            }
        }
    } else {
        for drawing in &data.drawings {
            paint_drawing(&proj, &data.bars, pal, drawing, 1.0, window);
        }
    }

    if let Some(pending) = &data.pending_drawing {
        let preview = CanvasDrawing {
            id: "pending".to_owned(),
            kind: pending.kind,
            points: vec![pending.anchor, pending.cursor],
            color_hex: pending.color_hex,
            label: None,
            locked: false,
        };
        paint_drawing(&proj, &data.bars, pal, &preview, 0.78, window);
    }

    // 8. Measure Ruler overlay
    if let Some(measure) = &data.measure_overlay {
        paint_measure_overlay(&proj, &data.bars, measure, window);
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

    // 10. TradingView dashed interactive crosshair
    if let Some(ch) = &axis.crosshair {
        let ch_col = to_gpui_rgba(Rgba8::rgba(pal.fg_soft.r, pal.fg_soft.g, pal.fg_soft.b, 115));
        let cx = (proj.bx + ch.x_frac * proj.bw).round();
        let cy = (proj.by + ch.y_frac * proj.bh).round();
        paint_dashed_v(cx, proj.by, proj.bottom(), 4.0, 4.0, ch_col, window);
        paint_dashed_h(proj.bx, proj.right(), cy, 4.0, 4.0, ch_col, window);
    }

    // 11. Capture-for-Quant selection overlay (topmost layer)
    if let Some(cap) = data.capture_rect {
        paint_capture_rect(&proj, cap, window);
    }
}

pub fn paint_rsi_subpane(bounds: Bounds<Pixels>, data: &RsiPaintData, window: &mut Window) {
    let pal = data.palette;
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(32.0);
    let bh = f32::from(bounds.size.height).max(20.0);
    let plot_w = (bw - 12.0).max(16.0) * (1.0 - PLOT_RIGHT_MARGIN_FRAC);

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

pub fn paint_equity_curve(bounds: Bounds<Pixels>, data: &EquityPaintData, window: &mut Window) {
    let pal = data.palette;
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(32.0);
    let bh = f32::from(bounds.size.height).max(20.0);

    paint_quad(bx, by, bw, bh, to_gpui_rgba(pal.bg), window);
    if data.equity.len() < 2 {
        return;
    }
    let min_v = data
        .equity
        .iter()
        .copied()
        .fold(data.initial_capital, f64::min);
    let max_v = data
        .equity
        .iter()
        .copied()
        .fold(data.initial_capital, f64::max);
    let span = (max_v - min_v).max(1.0);
    let step_x = (bw - 12.0) / ((data.equity.len() - 1) as f32);
    let base_norm = ((data.initial_capital - min_v) / span) as f32;
    let base_y = (by + (1.0 - base_norm) * (bh - 10.0) + 5.0).round();
    paint_quad(bx + 6.0, base_y, bw - 12.0, 1.0, to_gpui_rgba(pal.grid_line), window);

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
        let (lx0, lx1, y_entry, y_tp, _) =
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
}
