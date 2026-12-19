use galer_types::{Bar, InstrumentId, SnapMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Metadata descriptor for each drawing tool exposed in the left rail & command bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingToolSpec {
    pub id: String,
    pub label: String,
    pub group: String,
    pub short_glyph: String,
}

/// Pure-data anchor point in chart `(time_ms, price)` coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChartPoint {
    pub time_ms: i64,
    pub price: f64,
}

/// Supported drawing primitive types matching Vela's complete left-rail tool groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawingKind {
    Trendline,
    Ray,
    ExtendedLine,
    HorizontalLine,
    HorizontalRay,
    VerticalLine,
    CrossLine,
    ParallelChannel,
    FibRetracement,
    FibExtension,
    FairValueGap,
    OrderBlock,
    XabcdPattern,
    Rectangle,
    Ellipse,
    Triangle,
    Brush,
    Arrow,
    LongPosition,
    ShortPosition,
    DatePriceRange,
    AnchoredVwap,
    TextNote,
    Callout,
    PriceLabel,
    Flag,
}

impl DrawingKind {
    pub fn from_tool_id(id: &str) -> Option<Self> {
        match id {
            "trendline" => Some(Self::Trendline),
            "ray" => Some(Self::Ray),
            "extended-line" => Some(Self::ExtendedLine),
            "hline" => Some(Self::HorizontalLine),
            "hray" => Some(Self::HorizontalRay),
            "vline" => Some(Self::VerticalLine),
            "cross-line" => Some(Self::CrossLine),
            "channel" => Some(Self::ParallelChannel),
            "fib-retracement" => Some(Self::FibRetracement),
            "fib-extension" => Some(Self::FibExtension),
            "fvg" => Some(Self::FairValueGap),
            "order-block" => Some(Self::OrderBlock),
            "xabcd" | "patterns" => Some(Self::XabcdPattern),
            "rect" => Some(Self::Rectangle),
            "ellipse" => Some(Self::Ellipse),
            "triangle" => Some(Self::Triangle),
            "brush" => Some(Self::Brush),
            "arrow" => Some(Self::Arrow),
            "long-position" => Some(Self::LongPosition),
            "short-position" => Some(Self::ShortPosition),
            "date-price-range" => Some(Self::DatePriceRange),
            "anchored-vwap" => Some(Self::AnchoredVwap),
            "text" => Some(Self::TextNote),
            "callout" => Some(Self::Callout),
            "price-label" => Some(Self::PriceLabel),
            "flag" => Some(Self::Flag),
            _ => None,
        }
    }

    /// Number of anchor clicks required to commit this drawing on the chart canvas.
    pub const fn required_points(self) -> usize {
        match self {
            Self::HorizontalLine
            | Self::HorizontalRay
            | Self::VerticalLine
            | Self::CrossLine
            | Self::AnchoredVwap
            | Self::TextNote
            | Self::Callout
            | Self::PriceLabel
            | Self::Flag => 1,
            Self::Trendline
            | Self::Ray
            | Self::ExtendedLine
            | Self::FibRetracement
            | Self::FibExtension
            | Self::FairValueGap
            | Self::OrderBlock
            | Self::Rectangle
            | Self::Ellipse
            | Self::Brush
            | Self::Arrow
            | Self::DatePriceRange => 2,
            Self::ParallelChannel
            | Self::Triangle
            | Self::LongPosition
            | Self::ShortPosition => 3,
            Self::XabcdPattern => 5,
        }
    }

    pub const fn tool_id(self) -> &'static str {
        match self {
            Self::Trendline => "trendline",
            Self::Ray => "ray",
            Self::ExtendedLine => "extended-line",
            Self::HorizontalLine => "hline",
            Self::HorizontalRay => "hray",
            Self::VerticalLine => "vline",
            Self::CrossLine => "cross-line",
            Self::ParallelChannel => "channel",
            Self::FibRetracement => "fib-retracement",
            Self::FibExtension => "fib-extension",
            Self::FairValueGap => "fvg",
            Self::OrderBlock => "order-block",
            Self::XabcdPattern => "xabcd",
            Self::Rectangle => "rect",
            Self::Ellipse => "ellipse",
            Self::Triangle => "triangle",
            Self::Brush => "brush",
            Self::Arrow => "arrow",
            Self::LongPosition => "long-position",
            Self::ShortPosition => "short-position",
            Self::DatePriceRange => "date-price-range",
            Self::AnchoredVwap => "anchored-vwap",
            Self::TextNote => "text",
            Self::Callout => "callout",
            Self::PriceLabel => "price-label",
            Self::Flag => "flag",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Trendline => "Trend Line",
            Self::Ray => "Ray",
            Self::ExtendedLine => "Extended Line",
            Self::HorizontalLine => "Horizontal Line",
            Self::HorizontalRay => "Horizontal Ray",
            Self::VerticalLine => "Vertical Line",
            Self::CrossLine => "Cross Line",
            Self::ParallelChannel => "Parallel Channel",
            Self::FibRetracement => "Fib Retracement",
            Self::FibExtension => "Fib Extension",
            Self::FairValueGap => "Fair Value Gap",
            Self::OrderBlock => "Order Block",
            Self::XabcdPattern => "XABCD Pattern",
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Triangle => "Triangle",
            Self::Brush => "Brush",
            Self::Arrow => "Arrow",
            Self::LongPosition => "Long Position",
            Self::ShortPosition => "Short Position",
            Self::DatePriceRange => "Date & Price Range",
            Self::AnchoredVwap => "Anchored VWAP",
            Self::TextNote => "Text",
            Self::Callout => "Callout",
            Self::PriceLabel => "Price Label",
            Self::Flag => "Flag",
        }
    }

    /// Returns `true` for freehand multi-point polyline tools (`Brush`).
    pub const fn is_freehand(self) -> bool {
        matches!(self, Self::Brush)
    }
}

/// Pure-data chart viewport mapping `(time_ms, price)` anchors into normalized `[0, 1] × [0, 1]` space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawingViewport {
    pub min_time_ms: i64,
    pub max_time_ms: i64,
    pub min_price: f64,
    pub max_price: f64,
    pub invert_scale: bool,
}

impl DrawingViewport {
    /// Projects a chart-space point into normalized `[0, 1] × [0, 1]` coordinates (origin top-left).
    pub fn project(&self, pt: ChartPoint) -> (f64, f64) {
        let time_span = (self.max_time_ms - self.min_time_ms).max(1) as f64;
        let price_span = (self.max_price - self.min_price).abs().max(1e-9);
        let nx = ((pt.time_ms - self.min_time_ms) as f64) / time_span;
        let norm_p = (pt.price - self.min_price) / price_span;
        let ny = if self.invert_scale {
            norm_p
        } else {
            1.0 - norm_p
        };
        (nx, ny)
    }
}

/// Anchor hit result returned by [`hit_test_anchor`] and [`DrawingStore::hit_test_anchor`].
#[derive(Debug, Clone, PartialEq)]
pub struct DrawingAnchorHit {
    pub drawing_id: String,
    pub anchor_index: usize,
    pub distance: f64,
}

/// Stroke dash style for chart vector drawings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

impl LineStyle {
    pub const ALL: [Self; 3] = [Self::Solid, Self::Dashed, Self::Dotted];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Dashed => "Dashed",
            Self::Dotted => "Dotted",
        }
    }
}

/// Visual stroke and fill styling attached to every [`DrawingObject`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DrawingStyle {
    pub line_width: f32,
    pub line_style: LineStyle,
    pub fill_opacity: f32,
}

impl Default for DrawingStyle {
    fn default() -> Self {
        Self {
            line_width: 1.75,
            line_style: LineStyle::Solid,
            fill_opacity: 0.16,
        }
    }
}

/// Resolved Entry / Take-Profit / Stop-Loss levels and live Risk:Reward ratio for position tools.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PositionLevels {
    pub entry_price: f64,
    pub tp_price: f64,
    pub sl_price: f64,
    pub risk_reward: f64,
}

/// Resolves Entry (`points[0]`), Take Profit (`points[1]`), and Stop Loss (`points[2]`)
/// for `LongPosition` / `ShortPosition` drawings with dynamic Risk:Reward calculation.
/// Gracefully supports legacy 2-point drawings by deriving a 2:1 default stop when `points[2]` is absent.
pub fn position_levels(
    kind: DrawingKind,
    points: &[ChartPoint],
    fallback_span: f64,
) -> Option<PositionLevels> {
    if !matches!(kind, DrawingKind::LongPosition | DrawingKind::ShortPosition) {
        return None;
    }
    let p0 = *points.first()?;
    let is_long = kind == DrawingKind::LongPosition;
    let default_diff = (p0.price.abs() * 0.02).max(fallback_span.abs() * 0.08).max(1e-6);

    let tp_price = match points.get(1) {
        Some(&p1) if (p1.price - p0.price).abs() > 1e-9 => {
            if is_long {
                if p1.price > p0.price {
                    p1.price
                } else {
                    p0.price + (p0.price - p1.price)
                }
            } else if p1.price < p0.price {
                p1.price
            } else {
                p0.price - (p1.price - p0.price)
            }
        }
        _ => {
            if is_long {
                p0.price + default_diff
            } else {
                p0.price - default_diff
            }
        }
    };

    let sl_price = match points.get(2) {
        Some(&p2) if p2.price.is_finite() && (p2.price - p0.price).abs() > 1e-9 => p2.price,
        _ => {
            let reward_diff = (tp_price - p0.price).abs().max(default_diff);
            if is_long {
                p0.price - reward_diff * 0.5
            } else {
                p0.price + reward_diff * 0.5
            }
        }
    };

    let reward = (tp_price - p0.price).abs();
    let risk = (p0.price - sl_price).abs();
    let risk_reward = if risk > 1e-9 { reward / risk } else { 0.0 };

    Some(PositionLevels {
        entry_price: p0.price,
        tp_price,
        sl_price,
        risk_reward,
    })
}

/// Serializable chart drawing object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawingObject {
    pub id: String,
    pub instrument: InstrumentId,
    pub kind: DrawingKind,
    pub points: Vec<ChartPoint>,
    pub label: Option<String>,
    pub color_hex: u32,
    pub locked: bool,
    #[serde(default)]
    pub style: DrawingStyle,
}

impl DrawingObject {
    /// Translates every anchor point by `(delta_time_ms, delta_price)` unless locked.
    pub fn move_by(&mut self, delta_time_ms: i64, delta_price: f64) -> bool {
        if self.locked || !delta_price.is_finite() {
            return false;
        }
        for pt in &mut self.points {
            pt.time_ms = pt.time_ms.saturating_add(delta_time_ms);
            let next_price = pt.price + delta_price;
            if next_price.is_finite() {
                pt.price = if pt.price > 0.0 {
                    next_price.max(1e-9)
                } else {
                    next_price
                };
            }
        }
        true
    }

    /// Moves a single anchor handle to `new_point` unless locked or out of range.
    pub fn resize_anchor(&mut self, anchor_idx: usize, new_point: ChartPoint) -> bool {
        if self.locked || !new_point.price.is_finite() {
            return false;
        }
        let Some(slot) = self.points.get_mut(anchor_idx) else {
            return false;
        };
        *slot = new_point;
        true
    }

    /// Appends a new sample point onto a freehand `Brush` polyline, deduplicating micro-jitter.
    pub fn push_brush_point(
        &mut self,
        pt: ChartPoint,
        min_time_delta_ms: i64,
        min_price_delta: f64,
    ) -> bool {
        if self.locked || self.kind != DrawingKind::Brush || !pt.price.is_finite() {
            return false;
        }
        if let Some(last) = self.points.last() {
            let dt = pt.time_ms.abs_diff(last.time_ms).min(i64::MAX as u64) as i64;
            let dp = (pt.price - last.price).abs();
            if dt < min_time_delta_ms.max(0) && dp < min_price_delta.max(0.0) {
                return false;
            }
        }
        self.points.push(pt);
        true
    }

    /// Uniformly decimates an over-sampled `Brush` stroke to at most `max_points` vertices
    /// while preserving exact start and end anchors.
    pub fn simplify_brush(&mut self, max_points: usize) {
        if self.kind != DrawingKind::Brush || max_points < 2 || self.points.len() <= max_points {
            return;
        }
        let len = self.points.len();
        let last_idx = len.saturating_sub(1);
        let step = (last_idx as f64) / ((max_points - 1) as f64);
        let mut reduced = Vec::with_capacity(max_points);
        for i in 0..max_points {
            let src_idx = if i + 1 == max_points {
                last_idx
            } else {
                ((i as f64) * step).round() as usize
            };
            if let Some(&pt) = self.points.get(src_idx.min(last_idx)) {
                reduced.push(pt);
            }
        }
        self.points = reduced;
    }

    /// Returns editable control anchor indices for this drawing (decimated for dense `Brush` strokes).
    pub fn control_anchor_indices(&self) -> Vec<usize> {
        let len = self.points.len();
        if len == 0 {
            return Vec::new();
        }
        if self.kind == DrawingKind::Brush && len > 3 {
            vec![0, len / 2, len.saturating_sub(1)]
        } else {
            (0..len).collect()
        }
    }
}

/// Standard catalog of drawing tools matching Vela's 7 left-rail drawing groups.
pub fn catalog() -> Vec<DrawingToolSpec> {
    let raw = [
        // Lines group
        ("trendline", "Trend Line", "Lines", "/"),
        ("hline", "Horizontal Line", "Lines", "─"),
        ("ray", "Ray", "Lines", "↗"),
        ("extended-line", "Extended Line", "Lines", "↔"),
        ("vline", "Vertical Line", "Lines", "│"),
        ("hray", "Horizontal Ray", "Lines", "→"),
        ("cross-line", "Cross Line", "Lines", "┼"),
        ("channel", "Parallel Channel", "Lines", "∥"),
        // Fibonacci & Price Action group
        ("fib-retracement", "Fib Retracement", "Fibonacci", "Fib"),
        ("fib-extension", "Fib Extension", "Fibonacci", "Ext"),
        ("fvg", "Fair Value Gap", "Fibonacci", "FVG"),
        ("order-block", "Order Block", "Fibonacci", "OB"),
        // Patterns group
        ("xabcd", "XABCD Pattern", "Patterns", "M"),
        // Measurements & Volume group
        ("long-position", "Long Position", "Measurements", "▲"),
        ("short-position", "Short Position", "Measurements", "▼"),
        ("date-price-range", "Date & Price Range", "Measurements", "Δ"),
        ("anchored-vwap", "Anchored VWAP", "Measurements", "AV"),
        // Shapes & Brushes group
        ("rect", "Rectangle", "Shapes", "▭"),
        ("ellipse", "Ellipse", "Shapes", "○"),
        ("triangle", "Triangle", "Shapes", "△"),
        ("brush", "Brush", "Shapes", "~"),
        ("arrow", "Arrow", "Shapes", "➔"),
        // Text group
        ("text", "Text", "Text", "T"),
        ("callout", "Callout", "Text", "💬"),
        ("price-label", "Price Label", "Text", "$"),
        // Icons group
        ("flag", "Flag", "Icons", "⚑"),
    ];
    raw.into_iter()
        .map(|(id, label, group, glyph)| DrawingToolSpec {
            id: id.to_owned(),
            label: label.to_owned(),
            group: group.to_owned(),
            short_glyph: glyph.to_owned(),
        })
        .collect()
}

/// Applies OHLC magnet snapping when placing drawing anchors.
pub fn snap_price_to_bar(price: f64, bar: Option<Bar>, mode: SnapMode) -> f64 {
    let Some(b) = bar else {
        return price;
    };
    if mode == SnapMode::Off {
        return price;
    }
    let candidates = [b.open, b.high, b.low, b.close];
    let mut best = price;
    let mut best_dist = f64::INFINITY;
    for c in candidates {
        let d = (c - price).abs();
        if d < best_dist {
            best_dist = d;
            best = c;
        }
    }
    let threshold = match mode {
        SnapMode::Off => 0.0,
        SnapMode::Weak => (b.high - b.low).max(b.close * 0.002) * 1.5,
        SnapMode::Strong => f64::INFINITY,
    };
    if best_dist <= threshold { best } else { price }
}

/// Per-workspace drawing store.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DrawingStore {
    pub objects: Vec<DrawingObject>,
    next_id: u64,
    #[serde(default)]
    pub all_hidden: bool,
    #[serde(default)]
    pub hidden_ids: BTreeSet<String>,
}

impl DrawingStore {
    fn sync_next_id_from_objects(&mut self) {
        let mut max_num = self.next_id.max(self.objects.len() as u64);
        for obj in &self.objects {
            if let Some(suffix) = obj.id.strip_prefix("drw-")
                && let Ok(parsed) = suffix.parse::<u64>()
            {
                max_num = max_num.max(parsed);
            }
        }
        self.next_id = max_num;
    }

    pub fn add(
        &mut self,
        instrument: InstrumentId,
        kind: DrawingKind,
        points: Vec<ChartPoint>,
        label: Option<String>,
        color_hex: u32,
    ) -> DrawingObject {
        self.add_with_style(
            instrument,
            kind,
            points,
            label,
            color_hex,
            DrawingStyle::default(),
        )
    }

    pub fn add_with_style(
        &mut self,
        instrument: InstrumentId,
        kind: DrawingKind,
        points: Vec<ChartPoint>,
        label: Option<String>,
        color_hex: u32,
        style: DrawingStyle,
    ) -> DrawingObject {
        self.next_id = self.next_id.saturating_add(1);
        let obj = DrawingObject {
            id: format!("drw-{:05}", self.next_id),
            instrument,
            kind,
            points,
            label,
            color_hex,
            locked: false,
            style,
        };
        self.objects.push(obj.clone());
        obj
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.objects.len();
        self.objects.retain(|o| o.id != id);
        self.hidden_ids.remove(id);
        self.objects.len() != before
    }

    pub fn for_instrument(&self, instrument: &InstrumentId) -> Vec<&DrawingObject> {
        self.objects
            .iter()
            .filter(|o| o.instrument == *instrument)
            .collect()
    }

    /// Returns visible (non-hidden) drawings for `instrument`.
    pub fn visible_for_instrument(&self, instrument: &InstrumentId) -> Vec<&DrawingObject> {
        if self.all_hidden {
            return Vec::new();
        }
        self.objects
            .iter()
            .filter(|o| o.instrument == *instrument && !self.hidden_ids.contains(&o.id))
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<&DrawingObject> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut DrawingObject> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    /// Translates all anchors of `id` by `(delta_time_ms, delta_price)` unless locked or missing.
    pub fn move_by_delta(&mut self, id: &str, delta_time_ms: i64, delta_price: f64) -> bool {
        self.get_mut(id)
            .is_some_and(|obj| obj.move_by(delta_time_ms, delta_price))
    }

    /// Moves a single anchor handle `anchor_idx` of drawing `id` to `new_point`.
    pub fn resize_anchor(&mut self, id: &str, anchor_idx: usize, new_point: ChartPoint) -> bool {
        self.get_mut(id)
            .is_some_and(|obj| obj.resize_anchor(anchor_idx, new_point))
    }

    /// Appends a vertex onto an unlocked drawing (multi-point `Brush` stroke or pattern vertex).
    pub fn append_point(&mut self, id: &str, pt: ChartPoint) -> bool {
        let Some(obj) = self.get_mut(id) else {
            return false;
        };
        if obj.locked || !pt.price.is_finite() {
            return false;
        }
        obj.points.push(pt);
        true
    }

    /// Appends a deduplicated freehand sample onto an existing `Brush` drawing.
    pub fn push_brush_point(
        &mut self,
        id: &str,
        pt: ChartPoint,
        min_time_delta_ms: i64,
        min_price_delta: f64,
    ) -> bool {
        self.get_mut(id)
            .is_some_and(|obj| obj.push_brush_point(pt, min_time_delta_ms, min_price_delta))
    }

    pub fn set_locked(&mut self, id: &str, locked: bool) -> bool {
        let Some(obj) = self.get_mut(id) else {
            return false;
        };
        obj.locked = locked;
        true
    }

    /// Locks or unlocks every drawing currently stored in the workspace.
    pub fn set_all_locked(&mut self, locked: bool) {
        for obj in &mut self.objects {
            obj.locked = locked;
        }
    }

    /// Returns `true` if there is at least one drawing and all drawings are locked.
    pub fn are_all_locked(&self) -> bool {
        !self.objects.is_empty() && self.objects.iter().all(|o| o.locked)
    }

    /// Hides or reveals all drawings on the chart without deleting them.
    pub fn set_all_hidden(&mut self, hidden: bool) {
        self.all_hidden = hidden;
        if !hidden {
            self.hidden_ids.clear();
        }
    }

    /// Returns `true` when global Hide All Drawings mode is active.
    pub const fn are_all_hidden(&self) -> bool {
        self.all_hidden
    }

    /// Sets per-drawing visibility (`hidden == true` hides `id`; `hidden == false` reveals `id`).
    pub fn set_hidden(&mut self, id: &str, hidden: bool) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        if hidden {
            self.hidden_ids.insert(id.to_owned());
        } else {
            if self.all_hidden {
                for obj in &self.objects {
                    if obj.id != id {
                        self.hidden_ids.insert(obj.id.clone());
                    }
                }
                self.all_hidden = false;
            }
            self.hidden_ids.remove(id);
        }
        true
    }

    /// Returns `true` if drawing `id` is currently hidden (either globally or individually).
    pub fn is_hidden(&self, id: &str) -> bool {
        self.all_hidden || self.hidden_ids.contains(id)
    }

    /// Clones drawing `id` with an optional vertical `price_offset`, returning the new drawing ID.
    pub fn duplicate_drawing(&mut self, id: &str, price_offset: f64) -> Option<String> {
        let orig = self.get(id)?.clone();
        self.sync_next_id_from_objects();
        self.next_id = self.next_id.saturating_add(1);
        let new_id = format!("drw-{:05}", self.next_id);
        let delta_p = if price_offset.is_finite() {
            price_offset
        } else {
            0.0
        };
        let points = orig
            .points
            .into_iter()
            .map(|mut pt| {
                if delta_p != 0.0 {
                    let next = pt.price + delta_p;
                    if next.is_finite() {
                        pt.price = if pt.price > 0.0 {
                            next.max(1e-9)
                        } else {
                            next
                        };
                    }
                }
                pt
            })
            .collect();
        let copy = DrawingObject {
            id: new_id.clone(),
            instrument: orig.instrument,
            kind: orig.kind,
            points,
            label: orig.label,
            color_hex: orig.color_hex,
            locked: false,
            style: orig.style,
        };
        self.objects.push(copy);
        Some(new_id)
    }

    /// Returns an owned snapshot of all drawings for Undo/Redo history stacks.
    pub fn snapshot_objects(&self) -> Vec<DrawingObject> {
        self.objects.clone()
    }

    /// Restores drawings from an Undo/Redo snapshot while preserving monotonic ID generation.
    pub fn restore_objects(&mut self, objects: Vec<DrawingObject>) {
        self.objects = objects;
        let valid_ids: BTreeSet<&str> = self.objects.iter().map(|o| o.id.as_str()).collect();
        self.hidden_ids.retain(|id| valid_ids.contains(id.as_str()));
        self.sync_next_id_from_objects();
    }

    pub fn set_color(&mut self, id: &str, color_hex: u32) -> bool {
        let Some(obj) = self.get_mut(id) else {
            return false;
        };
        obj.color_hex = color_hex;
        true
    }

    pub fn set_label(&mut self, id: &str, label: Option<String>) -> bool {
        let Some(obj) = self.get_mut(id) else {
            return false;
        };
        obj.label = label;
        true
    }

    pub fn set_style(&mut self, id: &str, style: DrawingStyle) -> bool {
        let Some(obj) = self.get_mut(id) else {
            return false;
        };
        if obj.locked {
            return false;
        }
        obj.style = DrawingStyle {
            line_width: style.line_width.clamp(0.5, 8.0),
            line_style: style.line_style,
            fill_opacity: style.fill_opacity.clamp(0.0, 1.0),
        };
        true
    }

    /// Removes all drawings belonging solely to `instrument`, returning how many were removed.
    pub fn remove_for_instrument(&mut self, instrument: &InstrumentId) -> usize {
        let before = self.objects.len();
        self.objects.retain(|o| o.instrument != *instrument);
        let valid_ids: BTreeSet<&str> = self.objects.iter().map(|o| o.id.as_str()).collect();
        self.hidden_ids.retain(|id| valid_ids.contains(id.as_str()));
        before.saturating_sub(self.objects.len())
    }

    /// Hit-tests editable anchor handles for visible drawings on `instrument` in normalized `[0, 1]` viewport space.
    pub fn hit_test_anchor(
        &self,
        instrument: &InstrumentId,
        viewport: &DrawingViewport,
        norm_x: f64,
        norm_y: f64,
        tolerance: f64,
    ) -> Option<DrawingAnchorHit> {
        let objs = self.visible_for_instrument(instrument);
        hit_test_anchor(&objs, viewport, norm_x, norm_y, tolerance)
    }

    /// Hit-tests visible drawing bodies on `instrument` in normalized `[0, 1]` viewport space (topmost first).
    pub fn hit_test_drawing(
        &self,
        instrument: &InstrumentId,
        viewport: &DrawingViewport,
        norm_x: f64,
        norm_y: f64,
        tolerance: f64,
    ) -> Option<String> {
        let objs = self.visible_for_instrument(instrument);
        hit_test_drawing(&objs, viewport, norm_x, norm_y, tolerance)
    }
}

fn dist_to_segment(px: f64, py: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return (px - a.0).hypot(py - a.1);
    }
    let t = (((px - a.0) * dx + (py - a.1) * dy) / len_sq).clamp(0.0, 1.0);
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn dist_to_ray(px: f64, py: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return (px - a.0).hypot(py - a.1);
    }
    let t = (((px - a.0) * dx + (py - a.1) * dy) / len_sq).max(0.0);
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn dist_to_line(px: f64, py: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return (px - a.0).hypot(py - a.1);
    }
    let t = ((px - a.0) * dx + (py - a.1) * dy) / len_sq;
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn point_in_tri(px: f64, py: f64, a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> bool {
    let cross = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| -> f64 {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    let d1 = cross((px, py), a, b);
    let d2 = cross((px, py), b, c);
    let d3 = cross((px, py), c, a);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

/// Hit-tests editable anchor handles across unlocked drawings (closest anchor within `tolerance`, topmost breaks ties).
pub fn hit_test_anchor(
    objects: &[&DrawingObject],
    viewport: &DrawingViewport,
    norm_x: f64,
    norm_y: f64,
    tolerance: f64,
) -> Option<DrawingAnchorHit> {
    let tol = tolerance.max(1e-6);
    let mut best: Option<DrawingAnchorHit> = None;
    for obj in objects.iter().rev() {
        if obj.locked {
            continue;
        }
        for anchor_idx in obj.control_anchor_indices() {
            let Some(&pt) = obj.points.get(anchor_idx) else {
                continue;
            };
            let (ax, ay) = viewport.project(pt);
            let dist = (norm_x - ax).hypot(norm_y - ay);
            if dist <= tol {
                let replace = best.as_ref().is_none_or(|b| dist < b.distance);
                if replace {
                    best = Some(DrawingAnchorHit {
                        drawing_id: obj.id.clone(),
                        anchor_index: anchor_idx,
                        distance: dist,
                    });
                }
            }
        }
    }
    best
}

/// Hit-tests unlocked drawing bodies in normalized `[0, 1]` viewport space (topmost drawing wins).
pub fn hit_test_drawing(
    objects: &[&DrawingObject],
    viewport: &DrawingViewport,
    norm_x: f64,
    norm_y: f64,
    tolerance: f64,
) -> Option<String> {
    let tol = tolerance.max(1e-6);
    for obj in objects.iter().rev() {
        if obj.locked {
            continue;
        }
        let Some(&p0) = obj.points.first() else {
            continue;
        };
        let a = viewport.project(p0);
        let b_opt = obj.points.get(1).map(|&p| viewport.project(p));
        let hit = match obj.kind {
            DrawingKind::HorizontalLine => (norm_y - a.1).abs() <= tol,
            DrawingKind::HorizontalRay => norm_x >= a.0 - tol && (norm_y - a.1).abs() <= tol,
            DrawingKind::VerticalLine => (norm_x - a.0).abs() <= tol,
            DrawingKind::CrossLine => (norm_x - a.0).abs() <= tol || (norm_y - a.1).abs() <= tol,
            DrawingKind::Trendline | DrawingKind::Arrow => match b_opt {
                Some(b) => dist_to_segment(norm_x, norm_y, a, b) <= tol,
                None => (norm_x - a.0).hypot(norm_y - a.1) <= tol,
            },
            DrawingKind::Ray => match b_opt {
                Some(b) => dist_to_ray(norm_x, norm_y, a, b) <= tol,
                None => (norm_x - a.0).hypot(norm_y - a.1) <= tol,
            },
            DrawingKind::ExtendedLine => match b_opt {
                Some(b) => dist_to_line(norm_x, norm_y, a, b) <= tol,
                None => (norm_x - a.0).hypot(norm_y - a.1) <= tol,
            },
            DrawingKind::ParallelChannel => match b_opt {
                Some(b) => {
                    let dy = if let Some(&p2) = obj.points.get(2) {
                        let c = viewport.project(p2);
                        if (b.0 - a.0).abs() > 1e-6 {
                            let t = (c.0 - a.0) / (b.0 - a.0);
                            c.1 - (a.1 + t * (b.1 - a.1))
                        } else {
                            c.1 - a.1
                        }
                    } else {
                        0.07
                    };
                    let a2 = (a.0, a.1 + dy);
                    let b2 = (b.0, b.1 + dy);
                    if dist_to_segment(norm_x, norm_y, a, b) <= tol
                        || dist_to_segment(norm_x, norm_y, a2, b2) <= tol
                    {
                        true
                    } else if norm_x >= a.0.min(b.0) - tol
                        && norm_x <= a.0.max(b.0) + tol
                        && (b.0 - a.0).abs() > 1e-6
                    {
                        let t = ((norm_x - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
                        let y_top = a.1 + t * (b.1 - a.1);
                        let y_bot = y_top + dy;
                        norm_y >= y_top.min(y_bot) - tol && norm_y <= y_top.max(y_bot) + tol
                    } else {
                        false
                    }
                }
                None => (norm_x - a.0).hypot(norm_y - a.1) <= tol,
            },
            DrawingKind::Rectangle
            | DrawingKind::FairValueGap
            | DrawingKind::OrderBlock
            | DrawingKind::DatePriceRange
            | DrawingKind::FibRetracement
            | DrawingKind::FibExtension => {
                let b = b_opt.unwrap_or((a.0 + 0.12, a.1 + 0.08));
                let x0 = a.0.min(b.0);
                let x1 = a.0.max(b.0);
                let mut y0 = a.1.min(b.1);
                let mut y1 = a.1.max(b.1);
                if obj.kind == DrawingKind::FibExtension
                    && let Some(&p1) = obj.points.get(1)
                {
                    let ext = viewport.project(ChartPoint {
                        time_ms: p1.time_ms,
                        price: p0.price + (p1.price - p0.price) * 1.618,
                    });
                    y0 = y0.min(ext.1);
                    y1 = y1.max(ext.1);
                }
                norm_x >= x0 - tol && norm_x <= x1 + tol && norm_y >= y0 - tol && norm_y <= y1 + tol
            }
            DrawingKind::Ellipse => {
                let b = b_opt.unwrap_or((a.0 + 0.1, a.1 + 0.1));
                let cx = (a.0 + b.0) * 0.5;
                let cy = (a.1 + b.1) * 0.5;
                let rx = ((b.0 - a.0).abs() * 0.5).max(tol);
                let ry = ((b.1 - a.1).abs() * 0.5).max(tol);
                let nx = (norm_x - cx) / rx;
                let ny = (norm_y - cy) / ry;
                nx * nx + ny * ny <= 1.25
            }
            DrawingKind::Triangle => {
                let b = b_opt.unwrap_or((a.0 + 0.1, a.1 + 0.1));
                let (v0, v1, v2) = if let Some(&p2) = obj.points.get(2) {
                    (a, b, viewport.project(p2))
                } else {
                    (((a.0 + b.0) * 0.5, a.1), (a.0, b.1), (b.0, b.1))
                };
                point_in_tri(norm_x, norm_y, v0, v1, v2)
                    || dist_to_segment(norm_x, norm_y, v0, v1) <= tol
                    || dist_to_segment(norm_x, norm_y, v1, v2) <= tol
                    || dist_to_segment(norm_x, norm_y, v2, v0) <= tol
            }
            DrawingKind::Brush | DrawingKind::XabcdPattern => {
                let pts: Vec<(f64, f64)> =
                    obj.points.iter().map(|&pt| viewport.project(pt)).collect();
                if pts.len() < 2 {
                    (norm_x - a.0).hypot(norm_y - a.1) <= tol
                } else {
                    pts.windows(2).any(|w| {
                        w.first()
                            .zip(w.get(1))
                            .is_some_and(|(&u, &v)| dist_to_segment(norm_x, norm_y, u, v) <= tol)
                    })
                }
            }
            DrawingKind::LongPosition | DrawingKind::ShortPosition => {
                let b = b_opt.unwrap_or((a.0 + 0.12, a.1));
                let fallback_span = (viewport.max_price - viewport.min_price).abs();
                let Some(lvls) = position_levels(obj.kind, &obj.points, fallback_span) else {
                    continue;
                };
                let y_tp = viewport
                    .project(ChartPoint {
                        time_ms: p0.time_ms,
                        price: lvls.tp_price,
                    })
                    .1;
                let y_sl = viewport
                    .project(ChartPoint {
                        time_ms: p0.time_ms,
                        price: lvls.sl_price,
                    })
                    .1;
                let x0 = a.0.min(b.0);
                let mut x1 = a.0.max(b.0).max(x0 + 0.06);
                if let Some(&p2) = obj.points.get(2) {
                    x1 = x1.max(viewport.project(p2).0);
                }
                let y0 = a.1.min(y_tp).min(y_sl);
                let y1 = a.1.max(y_tp).max(y_sl);
                norm_x >= x0 - tol && norm_x <= x1 + tol && norm_y >= y0 - tol && norm_y <= y1 + tol
            }
            DrawingKind::AnchoredVwap
            | DrawingKind::TextNote
            | DrawingKind::PriceLabel
            | DrawingKind::Flag => (norm_x - a.0).hypot(norm_y - a.1) <= tol.max(0.04),
            DrawingKind::Callout => {
                let b = b_opt.unwrap_or((a.0 + 0.05, a.1 - 0.05));
                (norm_x - a.0).hypot(norm_y - a.1) <= tol.max(0.04)
                    || dist_to_segment(norm_x, norm_y, a, b) <= tol
                    || (norm_x - b.0).hypot(norm_y - b.1) <= tol.max(0.04)
            }
        };
        if hit {
            return Some(obj.id.clone());
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn magnet_snaps_to_nearest_ohlc() {
        let b = Bar::new(1_000, 100.0, 105.0, 95.0, 102.0, 50.0).unwrap();
        assert!((snap_price_to_bar(104.7, Some(b), SnapMode::Strong) - 105.0).abs() < 1e-6);
        assert!((snap_price_to_bar(104.7, Some(b), SnapMode::Off) - 104.7).abs() < 1e-6);
    }

    #[test]
    fn drawing_store_add_and_remove() {
        let mut store = DrawingStore::default();
        let inst = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let obj = store.add(
            inst.clone(),
            DrawingKind::HorizontalLine,
            vec![ChartPoint { time_ms: 1_000, price: 145.0 }],
            Some("Resistance".to_owned()),
            0x00B6_D2F9,
        );
        assert_eq!(store.for_instrument(&inst).len(), 1);
        assert!(store.remove(&obj.id));
        assert!(store.for_instrument(&inst).is_empty());
    }

    #[test]
    fn move_by_delta_and_resize_anchor_respect_lock_state() {
        let mut store = DrawingStore::default();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let obj = store.add(
            inst.clone(),
            DrawingKind::Trendline,
            vec![
                ChartPoint { time_ms: 10_000, price: 100.0 },
                ChartPoint { time_ms: 20_000, price: 120.0 },
            ],
            None,
            0x0038_C0FD,
        );

        assert!(store.move_by_delta(&obj.id, 5_000, 10.0));
        let moved = store.get(&obj.id).unwrap();
        assert_eq!(moved.points.first().unwrap().time_ms, 15_000);
        assert!((moved.points.first().unwrap().price - 110.0).abs() < 1e-9);
        assert_eq!(moved.points.get(1).unwrap().time_ms, 25_000);
        assert!((moved.points.get(1).unwrap().price - 130.0).abs() < 1e-9);

        assert!(store.resize_anchor(
            &obj.id,
            1,
            ChartPoint { time_ms: 30_000, price: 140.0 }
        ));
        let resized = store.get(&obj.id).unwrap();
        assert_eq!(resized.points.get(1).unwrap().time_ms, 30_000);
        assert!((resized.points.get(1).unwrap().price - 140.0).abs() < 1e-9);
        assert!(!store.resize_anchor(&obj.id, 9, ChartPoint { time_ms: 0, price: 1.0 }));

        // Locked drawing cannot be moved or resized
        assert!(store.set_locked(&obj.id, true));
        assert!(!store.move_by_delta(&obj.id, 1_000, 5.0));
        assert!(!store.resize_anchor(
            &obj.id,
            0,
            ChartPoint { time_ms: 0, price: 99.0 }
        ));
    }

    #[test]
    fn hit_test_drawing_and_anchor_support_multipoint_brush_and_trendline() {
        let mut store = DrawingStore::default();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let vp = DrawingViewport {
            min_time_ms: 0,
            max_time_ms: 100_000,
            min_price: 0.0,
            max_price: 100.0,
            invert_scale: false,
        };

        let trend = store.add(
            inst.clone(),
            DrawingKind::Trendline,
            vec![
                ChartPoint { time_ms: 10_000, price: 20.0 },
                ChartPoint { time_ms: 50_000, price: 60.0 },
            ],
            None,
            0x0038_C0FD,
        );

        let brush = store.add(
            inst.clone(),
            DrawingKind::Brush,
            vec![ChartPoint { time_ms: 60_000, price: 20.0 }],
            None,
            0x00F5_9E0B,
        );
        // Push deduplicated multi-point freehand stroke
        assert!(!store.push_brush_point(
            &brush.id,
            ChartPoint { time_ms: 60_100, price: 20.1 },
            500,
            0.5
        ));
        assert!(store.push_brush_point(
            &brush.id,
            ChartPoint { time_ms: 70_000, price: 50.0 },
            500,
            0.5
        ));
        assert!(store.push_brush_point(
            &brush.id,
            ChartPoint { time_ms: 80_000, price: 30.0 },
            500,
            0.5
        ));
        assert!(store.push_brush_point(
            &brush.id,
            ChartPoint { time_ms: 90_000, price: 80.0 },
            500,
            0.5
        ));
        assert_eq!(store.get(&brush.id).unwrap().points.len(), 4);

        // Anchor hit on trendline anchor 1 -> norm (0.5, 0.4)
        let anchor_hit = store
            .hit_test_anchor(&inst, &vp, 0.505, 0.398, 0.03)
            .expect("should hit trendline anchor 1");
        assert_eq!(anchor_hit.drawing_id, trend.id);
        assert_eq!(anchor_hit.anchor_index, 1);

        // Mid-segment hit on curved brush polyline (between (0.7, 0.5) and (0.8, 0.7) -> (0.75, 0.6))
        assert_eq!(
            store.hit_test_drawing(&inst, &vp, 0.75, 0.60, 0.03).as_deref(),
            Some(brush.id.as_str())
        );

        // Brush simplification preserves endpoints
        let brush_mut = store.get_mut(&brush.id).unwrap();
        brush_mut.simplify_brush(3);
        assert_eq!(brush_mut.points.len(), 3);
        assert_eq!(brush_mut.points.first().unwrap().time_ms, 60_000);
        assert_eq!(brush_mut.points.last().unwrap().time_ms, 90_000);
    }

    #[test]
    fn multipoint_drawings_dynamic_rr_and_drawing_style_work() {
        assert_eq!(DrawingKind::ParallelChannel.required_points(), 3);
        assert_eq!(DrawingKind::Triangle.required_points(), 3);
        assert_eq!(DrawingKind::XabcdPattern.required_points(), 5);
        assert_eq!(DrawingKind::LongPosition.required_points(), 3);
        assert_eq!(DrawingKind::ShortPosition.required_points(), 3);

        let mut store = DrawingStore::default();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let vp = DrawingViewport {
            min_time_ms: 0,
            max_time_ms: 100_000,
            min_price: 80.0,
            max_price: 130.0,
            invert_scale: false,
        };

        // 3-anchor LongPosition: Entry=100, TP=120 (+20), SL=95 (-5) => dynamic R:R = 4.0!
        let pos = store.add(
            inst.clone(),
            DrawingKind::LongPosition,
            vec![
                ChartPoint { time_ms: 20_000, price: 100.0 },
                ChartPoint { time_ms: 60_000, price: 120.0 },
                ChartPoint { time_ms: 60_000, price: 95.0 },
            ],
            None,
            0x0008_9981,
        );
        let lvls = position_levels(pos.kind, &pos.points, 50.0).unwrap();
        assert!((lvls.entry_price - 100.0).abs() < 1e-9);
        assert!((lvls.tp_price - 120.0).abs() < 1e-9);
        assert!((lvls.sl_price - 95.0).abs() < 1e-9);
        assert!((lvls.risk_reward - 4.0).abs() < 1e-9);

        // Hit-test SL anchor (index 2) and resize it to 90 -> R:R updates to 2.0!
        let sl_norm = vp.project(ChartPoint { time_ms: 60_000, price: 95.0 });
        let hit = store
            .hit_test_anchor(&inst, &vp, sl_norm.0, sl_norm.1, 0.03)
            .expect("should hit SL anchor index 2");
        assert_eq!(hit.drawing_id, pos.id);
        assert_eq!(hit.anchor_index, 2);
        assert!(store.resize_anchor(
            &pos.id,
            2,
            ChartPoint { time_ms: 60_000, price: 90.0 }
        ));
        let updated = position_levels(pos.kind, &store.get(&pos.id).unwrap().points, 50.0).unwrap();
        assert!((updated.risk_reward - 2.0).abs() < 1e-9);

        // 5-point XABCD pattern anchor hit-test on D vertex (index 4)
        let xabcd = store.add(
            inst.clone(),
            DrawingKind::XabcdPattern,
            vec![
                ChartPoint { time_ms: 10_000, price: 90.0 },
                ChartPoint { time_ms: 20_000, price: 115.0 },
                ChartPoint { time_ms: 30_000, price: 100.0 },
                ChartPoint { time_ms: 40_000, price: 112.0 },
                ChartPoint { time_ms: 50_000, price: 88.0 },
            ],
            None,
            0x00A8_55F7,
        );
        let d_norm = vp.project(ChartPoint { time_ms: 50_000, price: 88.0 });
        let d_hit = store
            .hit_test_anchor(&inst, &vp, d_norm.0, d_norm.1, 0.03)
            .expect("should hit XABCD vertex D");
        assert_eq!(d_hit.drawing_id, xabcd.id);
        assert_eq!(d_hit.anchor_index, 4);

        // DrawingStyle updates and serde default compatibility
        assert!(store.set_style(
            &xabcd.id,
            DrawingStyle {
                line_width: 3.0,
                line_style: LineStyle::Dashed,
                fill_opacity: 0.45,
            }
        ));
        let st = store.get(&xabcd.id).unwrap().style;
        assert!((st.line_width - 3.0).abs() < 1e-6);
        assert_eq!(st.line_style, LineStyle::Dashed);
        assert!((st.fill_opacity - 0.45).abs() < 1e-6);
    }

    #[test]
    fn lock_all_hide_all_duplicate_and_undo_snapshot_restore_work() {
        let mut store = DrawingStore::default();
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let vp = DrawingViewport {
            min_time_ms: 0,
            max_time_ms: 100_000,
            min_price: 0.0,
            max_price: 200.0,
            invert_scale: false,
        };

        let d1 = store.add(
            inst.clone(),
            DrawingKind::HorizontalLine,
            vec![ChartPoint { time_ms: 10_000, price: 100.0 }],
            Some("Support".to_owned()),
            0x0022_AB94,
        );
        let d2 = store.add(
            inst.clone(),
            DrawingKind::Trendline,
            vec![
                ChartPoint { time_ms: 20_000, price: 80.0 },
                ChartPoint { time_ms: 60_000, price: 140.0 },
            ],
            None,
            0x0038_BDF8,
        );

        // Snapshot before mutation
        let snap_before = store.snapshot_objects();
        assert_eq!(snap_before.len(), 2);

        // Lock All blocks movement & hit-testing; Unlock All restores it
        store.set_all_locked(true);
        assert!(store.are_all_locked());
        assert!(!store.move_by_delta(&d1.id, 1_000, 5.0));
        assert!(!store.move_by_delta(&d2.id, 1_000, 5.0));
        store.set_all_locked(false);
        assert!(!store.are_all_locked());

        // Hide All hides from visible_for_instrument and hit_test_drawing without deleting
        store.set_all_hidden(true);
        assert!(store.are_all_hidden());
        assert!(store.is_hidden(&d1.id));
        assert_eq!(store.for_instrument(&inst).len(), 2);
        assert!(store.visible_for_instrument(&inst).is_empty());
        assert_eq!(store.hit_test_drawing(&inst, &vp, 0.10, 0.50, 0.05), None);
        store.set_all_hidden(false);
        assert!(!store.are_all_hidden());
        assert_eq!(store.visible_for_instrument(&inst).len(), 2);
        assert_eq!(
            store.hit_test_drawing(&inst, &vp, 0.10, 0.50, 0.05).as_deref(),
            Some(d1.id.as_str())
        );

        // Duplicate offsets price cleanly, starts unlocked, and produces unique ID
        store.set_locked(&d1.id, true);
        let dup_id = store
            .duplicate_drawing(&d1.id, 12.5)
            .expect("duplicate should succeed");
        assert_ne!(dup_id, d1.id);
        let dup = store.get(&dup_id).unwrap();
        assert!(!dup.locked);
        assert!((dup.points.first().unwrap().price - 112.5).abs() < 1e-9);
        assert_eq!(dup.label.as_deref(), Some("Support"));
        assert_eq!(store.objects.len(), 3);

        // Restore undo snapshot returns exact prior objects and keeps next_id collision-free
        store.restore_objects(snap_before);
        assert_eq!(store.objects.len(), 2);
        assert!(store.get(&dup_id).is_none());
        let d3 = store.add(
            inst.clone(),
            DrawingKind::HorizontalLine,
            vec![ChartPoint { time_ms: 30_000, price: 150.0 }],
            None,
            0x00FF_9800,
        );
        assert_ne!(d3.id, d1.id);
        assert_ne!(d3.id, d2.id);

        let default_store = DrawingStore::default();
        assert!(!default_store.all_hidden);
        assert!(default_store.hidden_ids.is_empty());
    }
}
