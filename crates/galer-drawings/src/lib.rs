use galer_types::{Bar, InstrumentId, SnapMode};
use serde::{Deserialize, Serialize};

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
            | Self::ParallelChannel
            | Self::FibRetracement
            | Self::FibExtension
            | Self::FairValueGap
            | Self::OrderBlock
            | Self::XabcdPattern
            | Self::Rectangle
            | Self::Ellipse
            | Self::Triangle
            | Self::Brush
            | Self::Arrow
            | Self::LongPosition
            | Self::ShortPosition
            | Self::DatePriceRange => 2,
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
}

impl DrawingStore {
    pub fn add(
        &mut self,
        instrument: InstrumentId,
        kind: DrawingKind,
        points: Vec<ChartPoint>,
        label: Option<String>,
        color_hex: u32,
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
        };
        self.objects.push(obj.clone());
        obj
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.objects.len();
        self.objects.retain(|o| o.id != id);
        self.objects.len() != before
    }

    pub fn for_instrument(&self, instrument: &InstrumentId) -> Vec<&DrawingObject> {
        self.objects
            .iter()
            .filter(|o| o.instrument == *instrument)
            .collect()
    }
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
}
