use serde::{Deserialize, Serialize};
use std::fmt;

/// Typed error returned across all GALER domain, engine, storage, and rendering crates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GalerError {
    InvalidInput(String),
    NotFound(String),
    RiskRejected(String),
    CommandUnknown(String),
    InvalidPayload(String),
    Storage(String),
    Render(String),
    Network(String),
    Overflow(String),
}

impl fmt::Display for GalerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
            Self::RiskRejected(msg) => write!(f, "risk policy rejected: {msg}"),
            Self::CommandUnknown(cmd) => write!(f, "unknown command: {cmd}"),
            Self::InvalidPayload(msg) => write!(f, "invalid command payload: {msg}"),
            Self::Storage(msg) => write!(f, "storage error: {msg}"),
            Self::Render(msg) => write!(f, "render error: {msg}"),
            Self::Network(msg) => write!(f, "network error: {msg}"),
            Self::Overflow(msg) => write!(f, "arithmetic overflow: {msg}"),
        }
    }
}

impl std::error::Error for GalerError {}

pub type GalerResult<T> = Result<T, GalerError>;

/// Validated market instrument identifier (e.g. `BINANCE:BTCUSDT`, `NASDAQ:NVDA`, `FX:EURUSD`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InstrumentId(String);

impl InstrumentId {
    pub fn new(raw: impl Into<String>) -> GalerResult<Self> {
        let s = raw.into().trim().to_uppercase();
        if s.is_empty() || s.len() > 64 {
            return Err(GalerError::InvalidInput(
                "instrument id must be 1..=64 chars".to_owned(),
            ));
        }
        if !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_' | b'/' | b'.'))
        {
            return Err(GalerError::InvalidInput(format!(
                "instrument id contains illegal characters: {s}"
            )));
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn symbol_part(&self) -> &str {
        self.0
            .split_once(':')
            .map_or(self.0.as_str(), |(_, sym)| sym)
    }

    pub fn exchange_part(&self) -> Option<&str> {
        self.0.split_once(':').map(|(ex, _)| ex)
    }
}

impl fmt::Display for InstrumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Liquidity venue identifier (e.g. `binance`, `coinbase`, `kraken`, `nasdaq`, `cme`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VenueId(String);

impl VenueId {
    pub fn new(raw: impl Into<String>) -> GalerResult<Self> {
        let s = raw.into().trim().to_lowercase();
        if s.is_empty() || s.len() > 32 {
            return Err(GalerError::InvalidInput(
                "venue id must be 1..=32 chars".to_owned(),
            ));
        }
        if !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(GalerError::InvalidInput(format!(
                "venue id contains illegal characters: {s}"
            )));
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VenueId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Asset classification matching the market directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AssetClass {
    Crypto,
    Stocks,
    Forex,
    Etfs,
    Commodities,
}

impl AssetClass {
    pub const ALL: [Self; 5] = [
        Self::Crypto,
        Self::Stocks,
        Self::Forex,
        Self::Etfs,
        Self::Commodities,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Crypto => "Crypto",
            Self::Stocks => "Stocks",
            Self::Forex => "Forex",
            Self::Etfs => "ETFs",
            Self::Commodities => "Commodities",
        }
    }
}

/// Chart bar timeframe (`1s`, `1m`, `5m`, `15m`, `1h`, `4h`, `1D`, `1W`, `1M`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Timeframe {
    pub seconds: u32,
}

impl Timeframe {
    pub const S15: Self = Self { seconds: 15 };
    pub const M1: Self = Self { seconds: 60 };
    pub const M5: Self = Self { seconds: 300 };
    pub const M15: Self = Self { seconds: 900 };
    pub const M30: Self = Self { seconds: 1_800 };
    pub const H1: Self = Self { seconds: 3_600 };
    pub const H2: Self = Self { seconds: 7_200 };
    pub const H4: Self = Self { seconds: 14_400 };
    pub const D1: Self = Self { seconds: 86_400 };
    pub const W1: Self = Self { seconds: 604_800 };
    pub const MO1: Self = Self { seconds: 2_592_000 };

    pub const PRESETS: [Self; 10] = [
        Self::M1,
        Self::M5,
        Self::M15,
        Self::M30,
        Self::H1,
        Self::H2,
        Self::H4,
        Self::D1,
        Self::W1,
        Self::MO1,
    ];

    pub fn parse(spec: &str) -> GalerResult<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() || trimmed.len() > 8 {
            return Err(GalerError::InvalidInput(format!(
                "invalid timeframe: {spec}"
            )));
        }
        let unit = trimmed
            .chars()
            .last()
            .ok_or_else(|| GalerError::InvalidInput(format!("invalid timeframe: {spec}")))?;
        let num_str = &trimmed[..trimmed.len().saturating_sub(unit.len_utf8())];
        let count: u32 = if num_str.is_empty() {
            1
        } else {
            num_str
                .parse()
                .map_err(|_| GalerError::InvalidInput(format!("invalid timeframe count: {spec}")))?
        };
        if count == 0 {
            return Err(GalerError::InvalidInput(
                "timeframe count must be > 0".to_owned(),
            ));
        }
        let multiplier: u32 = match unit {
            's' | 'S' => 1,
            'm' => 60,
            'h' | 'H' => 3_600,
            'd' | 'D' => 86_400,
            'w' | 'W' => 604_800,
            'M' => 2_592_000,
            _ => {
                return Err(GalerError::InvalidInput(format!(
                    "unsupported timeframe unit in {spec}"
                )));
            }
        };
        let seconds = count
            .checked_mul(multiplier)
            .ok_or_else(|| GalerError::Overflow(format!("timeframe overflow: {spec}")))?;
        Ok(Self { seconds })
    }

    pub fn label(self) -> String {
        if self.seconds.is_multiple_of(2_592_000) {
            format!("{}M", self.seconds / 2_592_000)
        } else if self.seconds.is_multiple_of(604_800) {
            format!("{}W", self.seconds / 604_800)
        } else if self.seconds.is_multiple_of(86_400) {
            format!("{}D", self.seconds / 86_400)
        } else if self.seconds.is_multiple_of(3_600) {
            format!("{}h", self.seconds / 3_600)
        } else if self.seconds.is_multiple_of(60) {
            format!("{}m", self.seconds / 60)
        } else {
            format!("{}s", self.seconds)
        }
    }
}

impl fmt::Display for Timeframe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

/// Validated OHLCV candlestick bar.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    pub time_ms: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

impl Bar {
    pub fn new(
        time_ms: i64,
        open: f64,
        high: f64,
        low: f64,
        close: f64,
        volume: f64,
    ) -> GalerResult<Self> {
        if !open.is_finite()
            || !high.is_finite()
            || !low.is_finite()
            || !close.is_finite()
            || !volume.is_finite()
        {
            return Err(GalerError::InvalidInput(
                "bar values must be finite".to_owned(),
            ));
        }
        if high < low || volume < 0.0 {
            return Err(GalerError::InvalidInput(
                "bar violates high >= low or volume >= 0".to_owned(),
            ));
        }
        let clamped_high = high.max(open).max(close);
        let clamped_low = low.min(open).min(close);
        Ok(Self {
            time_ms,
            open,
            high: clamped_high,
            low: clamped_low,
            close,
            volume,
        })
    }

    pub fn is_bullish(self) -> bool {
        self.close >= self.open
    }
}

/// Price series rendering style (matching all 11 Vela chart styles + Hollow Candles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PriceStyle {
    #[default]
    Candles,
    HollowCandles,
    Bars,
    Line,
    LineMarkers,
    StepLine,
    Area,
    Baseline,
    Columns,
    HeikinAshi,
    Footprint,
    Tpo,
}

impl PriceStyle {
    pub const ALL: [Self; 12] = [
        Self::Candles,
        Self::HollowCandles,
        Self::Bars,
        Self::Line,
        Self::LineMarkers,
        Self::StepLine,
        Self::Area,
        Self::Baseline,
        Self::Columns,
        Self::HeikinAshi,
        Self::Footprint,
        Self::Tpo,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Candles => "candles",
            Self::HollowCandles => "hollow-candles",
            Self::Bars => "bars",
            Self::Line => "line",
            Self::LineMarkers => "line-markers",
            Self::StepLine => "step-line",
            Self::Area => "area",
            Self::Baseline => "baseline",
            Self::Columns => "columns",
            Self::HeikinAshi => "heikin-ashi",
            Self::Footprint => "footprint",
            Self::Tpo => "tpo",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Candles => "Candles",
            Self::HollowCandles => "Hollow Candles",
            Self::Bars => "Bars",
            Self::Line => "Line",
            Self::LineMarkers => "Line with markers",
            Self::StepLine => "Step line",
            Self::Area => "Area",
            Self::Baseline => "Baseline",
            Self::Columns => "Columns",
            Self::HeikinAshi => "Heikin Ashi",
            Self::Footprint => "Footprint",
            Self::Tpo => "TPO",
        }
    }

    pub fn parse(id: &str) -> GalerResult<Self> {
        match id.trim().to_lowercase().as_str() {
            "candles" | "candle" => Ok(Self::Candles),
            "hollow-candles" | "hollow" => Ok(Self::HollowCandles),
            "bars" | "ohlc" => Ok(Self::Bars),
            "line" => Ok(Self::Line),
            "line-markers" | "line-with-markers" => Ok(Self::LineMarkers),
            "step-line" | "step" => Ok(Self::StepLine),
            "area" => Ok(Self::Area),
            "baseline" => Ok(Self::Baseline),
            "columns" | "histogram" => Ok(Self::Columns),
            "heikin-ashi" | "heikinashi" | "ha" => Ok(Self::HeikinAshi),
            "footprint" => Ok(Self::Footprint),
            "tpo" => Ok(Self::Tpo),
            other => Err(GalerError::InvalidInput(format!(
                "unknown price style: {other}"
            ))),
        }
    }
}

/// Comparison overlay scaling mode matching Vela's Compare dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CompareScaleMode {
    #[default]
    SamePercent,
    NewPriceScale,
    NewPane,
}

/// Order execution type in the Order Panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OrderKind {
    #[default]
    Market,
    Limit,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CrosshairMode {
    Off,
    #[default]
    Active,
    Pinned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SnapMode {
    #[default]
    Off,
    Weak,
    Strong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DrawingMode {
    Measure,
    Eraser,
    Capture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    #[default]
    Chart,
    Chat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TradeDirection {
    Long,
    Short,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TradeStatus {
    Opened,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionMode {
    #[default]
    Paper,
    LiveGated,
}

/// Summary metrics matching the backtest contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BacktestSummary {
    pub net_profit: f64,
    pub gross_profit: f64,
    pub gross_loss: f64,
    pub max_drawdown: f64,
    pub profit_factor: Option<f64>,
    pub wins: u32,
    pub losses: u32,
    pub total_trades: u32,
    pub initial_capital: f64,
}

/// Individual trade record matching the paginated `quant:backtestTrades` contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BacktestTrade {
    pub opened_at_timestamp: i64,
    pub closed_at_timestamp: Option<i64>,
    pub entry_price: f64,
    pub exit_price: Option<f64>,
    pub delta: f64,
    pub direction: TradeDirection,
    pub status: TradeStatus,
    pub mae: Option<f64>,
    pub mfe: Option<f64>,
    pub position_size: f64,
    pub duration_bars: u32,
}

/// Symbol metadata entry for directory search & watchlists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolInfo {
    pub id: InstrumentId,
    pub ticker: String,
    pub name: String,
    pub asset_class: AssetClass,
    pub venue: VenueId,
    pub base_price: f64,
}

/// Live quote snapshot for watchlist, tray popover, and header ticker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuoteTick {
    pub id: InstrumentId,
    pub last: f64,
    pub bid: f64,
    pub ask: f64,
    pub change_pct: f64,
    pub volume_24h: f64,
    pub timestamp_ms: i64,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn timeframe_roundtrip() {
        assert_eq!(Timeframe::parse("15m").unwrap(), Timeframe::M15);
        assert_eq!(Timeframe::parse("4h").unwrap().label(), "4h");
        assert_eq!(Timeframe::parse("1D").unwrap(), Timeframe::D1);
        assert!(Timeframe::parse("0m").is_err());
        assert!(Timeframe::parse("99x").is_err());
    }

    #[test]
    fn instrument_validation() {
        let id = InstrumentId::new("binance:btcusdt").unwrap();
        assert_eq!(id.as_str(), "BINANCE:BTCUSDT");
        assert_eq!(id.exchange_part(), Some("BINANCE"));
        assert_eq!(id.symbol_part(), "BTCUSDT");
        assert!(InstrumentId::new("bad symbol!").is_err());
    }
}
