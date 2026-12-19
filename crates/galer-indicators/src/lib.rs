use galer_series::BarSeries;
use galer_types::Bar;
use serde::{Deserialize, Serialize};

/// Convenience alias for an optional floating-point indicator output series.
pub type ValueSeries = Vec<Option<f64>>;

/// Indicator catalog metadata (matches `/api/library/indicators/query`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndicatorMeta {
    pub slug: String,
    pub name: String,
    pub category: String,
    pub overlay: bool,
    pub description: String,
}

/// Output plot line from evaluating an indicator over a `BarSeries`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndicatorPlot {
    pub name: String,
    pub color_hex: u32,
    pub overlay: bool,
    pub values: ValueSeries,
}

/// Price source selector for parameterized indicators (`Close`, `HL2`, `HLC3`, `OHLC4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PriceSource {
    #[default]
    Close,
    Hl2,
    Hlc3,
    Ohlc4,
}

impl PriceSource {
    pub const ALL: [Self; 4] = [Self::Close, Self::Hl2, Self::Hlc3, Self::Ohlc4];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Close => "Close",
            Self::Hl2 => "HL2",
            Self::Hlc3 => "HLC3",
            Self::Ohlc4 => "OHLC4",
        }
    }

    pub fn extract(self, bar: &Bar) -> f64 {
        match self {
            Self::Close => bar.close,
            Self::Hl2 => 0.5 * (bar.high + bar.low),
            Self::Hlc3 => (bar.high + bar.low + bar.close) / 3.0,
            Self::Ohlc4 => 0.25 * (bar.open + bar.high + bar.low + bar.close),
        }
    }

    pub fn series(self, bars: &[Bar]) -> ValueSeries {
        bars.iter().map(|b| Some(self.extract(b))).collect()
    }
}

/// Editable indicator calculation & styling parameters (backwards-compatible via `#[serde(default)]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IndicatorParams {
    pub period: usize,
    pub fast_period: usize,
    pub slow_period: usize,
    pub signal_period: usize,
    pub std_dev: f64,
    pub source: PriceSource,
    pub color_hex: Option<u32>,
    pub line_width: f32,
}

impl Default for IndicatorParams {
    fn default() -> Self {
        Self {
            period: 14,
            fast_period: 12,
            slow_period: 26,
            signal_period: 9,
            std_dev: 2.0,
            source: PriceSource::Close,
            color_hex: None,
            line_width: 1.5,
        }
    }
}

impl IndicatorParams {
    /// Returns the canonical default parameter set for any built-in indicator `slug`.
    pub fn for_slug(slug: &str) -> Self {
        let mut p = Self::default();
        match slug {
            "ema-9" => {
                p.period = 9;
                p.color_hex = Some(0x0038_BDF8);
            }
            "ema-20" | "ema" => {
                p.period = 20;
                p.color_hex = Some(0x005C_DCF5);
            }
            "ema-50" => {
                p.period = 50;
                p.color_hex = Some(0x00FF_C060);
            }
            "ema-200" => {
                p.period = 200;
                p.color_hex = Some(0x00F4_72B6);
            }
            "sma-20" | "sma" => {
                p.period = 20;
                p.color_hex = Some(0x00B6_D2F9);
            }
            "sma-50" => {
                p.period = 50;
                p.color_hex = Some(0x00FB_BF24);
            }
            "sma-200" => {
                p.period = 200;
                p.color_hex = Some(0x00E8_79F9);
            }
            "wma-20" | "wma" => {
                p.period = 20;
                p.color_hex = Some(0x0081_8CF8);
            }
            "supertrend" => {
                p.period = 10;
                p.std_dev = 3.0;
                p.color_hex = Some(0x0022_AB94);
            }
            "ichimoku" => {
                p.period = 9;
                p.fast_period = 26;
                p.slow_period = 52;
                p.signal_period = 26;
                p.color_hex = Some(0x0038_BDF8);
            }
            "pivots" | "pivot-points" => {
                p.period = 1;
                p.color_hex = Some(0x00F5_9E0B);
            }
            "psar" => {
                p.std_dev = 0.02;
                p.color_hex = Some(0x00FB_923C);
            }
            "bb-20" | "bb" => {
                p.period = 20;
                p.std_dev = 2.0;
                p.color_hex = Some(0x006E_E2F6);
            }
            "kc-20" | "kc" => {
                p.period = 20;
                p.fast_period = 10;
                p.std_dev = 2.0;
                p.color_hex = Some(0x00A7_8BFA);
            }
            "dc-20" | "dc" => {
                p.period = 20;
                p.color_hex = Some(0x002D_D4BF);
            }
            "atr-14" | "atr" => {
                p.period = 14;
                p.color_hex = Some(0x00F5_9E0B);
            }
            "rsi-14" | "rsi" => {
                p.period = 14;
                p.color_hex = Some(0x00B6_D2F9);
            }
            "macd" => {
                p.fast_period = 12;
                p.slow_period = 26;
                p.signal_period = 9;
                p.color_hex = Some(0x0038_BDF8);
            }
            "stoch-rsi" | "stoch" => {
                p.period = 14;
                p.fast_period = 3;
                p.slow_period = 3;
                p.color_hex = Some(0x0038_BDF8);
            }
            "adx-14" | "adx" => {
                p.period = 14;
                p.color_hex = Some(0x00FB_BF24);
            }
            "cci-20" | "cci" => {
                p.period = 20;
                p.color_hex = Some(0x00C0_84FC);
            }
            "vwap" => {
                p.std_dev = 1.0;
                p.source = PriceSource::Hlc3;
                p.color_hex = Some(0x00FF_8A1A);
            }
            "vwap-bands" => {
                p.std_dev = 1.0;
                p.source = PriceSource::Hlc3;
                p.color_hex = Some(0x00FF_8A1A);
            }
            "obv" => {
                p.color_hex = Some(0x0038_BDF8);
            }
            "cvd" => {
                p.color_hex = Some(0x0034_D399);
            }
            "mfi-14" | "mfi" => {
                p.period = 14;
                p.color_hex = Some(0x00A8_55F7);
            }
            "smc-swings" => {
                p.period = 5;
                p.color_hex = Some(0x0022_AB94);
            }
            "smc-fvg" => {
                p.color_hex = Some(0x0034_D399);
            }
            "smc-ob" => {
                p.period = 14;
                p.color_hex = Some(0x0022_AB94);
            }
            _ => {}
        }
        p
    }
}

fn meta(
    slug: &str,
    name: &str,
    category: &str,
    overlay: bool,
    description: &str,
) -> IndicatorMeta {
    IndicatorMeta {
        slug: slug.to_owned(),
        name: name.to_owned(),
        category: category.to_owned(),
        overlay,
        description: description.to_owned(),
    }
}

/// Built-in library catalog (29 TradingView / Vela / LuxAlgo indicators across 6 categories).
pub fn library_catalog() -> Vec<IndicatorMeta> {
    vec![
        // Trend (11)
        meta(
            "ema-9",
            "EMA 9",
            "Trend",
            true,
            "9-period Exponential Moving Average",
        ),
        meta(
            "ema-20",
            "EMA 20",
            "Trend",
            true,
            "20-period Exponential Moving Average",
        ),
        meta(
            "ema-50",
            "EMA 50",
            "Trend",
            true,
            "50-period Exponential Moving Average",
        ),
        meta(
            "ema-200",
            "EMA 200",
            "Trend",
            true,
            "200-period Exponential Moving Average",
        ),
        meta(
            "sma-20",
            "SMA 20",
            "Trend",
            true,
            "20-period Simple Moving Average",
        ),
        meta(
            "sma-50",
            "SMA 50",
            "Trend",
            true,
            "50-period Simple Moving Average",
        ),
        meta(
            "sma-200",
            "SMA 200",
            "Trend",
            true,
            "200-period Simple Moving Average",
        ),
        meta(
            "wma-20",
            "WMA 20",
            "Trend",
            true,
            "20-period Linearly Weighted Moving Average",
        ),
        meta(
            "supertrend",
            "Supertrend (10, 3.0)",
            "Trend",
            true,
            "ATR-based trailing stop trend overlay with bullish and bearish regimes",
        ),
        meta(
            "ichimoku",
            "Ichimoku Cloud (9, 26, 52)",
            "Trend",
            true,
            "Ichimoku Kinko Hyo Tenkan-sen (9), Kijun-sen (26), Senkou Span A/B cloud, and Chikou Span (26)",
        ),
        meta(
            "psar",
            "Parabolic SAR (0.02, 0.2)",
            "Trend",
            true,
            "Wilder Parabolic Stop and Reverse with acceleration factor",
        ),
        // Volatility (4)
        meta(
            "bb-20",
            "Bollinger Bands (20, 2)",
            "Volatility",
            true,
            "20-period Bollinger Bands (Upper, Basis, Lower) with 2 standard deviations",
        ),
        meta(
            "kc-20",
            "Keltner Channels (20, 2.0)",
            "Volatility",
            true,
            "20-period EMA Keltner Channels with 2.0x ATR(10) envelopes",
        ),
        meta(
            "dc-20",
            "Donchian Channels (20)",
            "Volatility",
            true,
            "20-bar Highest High, Midline, and Lowest Low breakout channels",
        ),
        meta(
            "atr-14",
            "ATR 14",
            "Volatility",
            false,
            "14-period Wilder RMA Average True Range volatility oscillator",
        ),
        // Momentum (5)
        meta(
            "rsi-14",
            "RSI 14",
            "Momentum",
            false,
            "14-period Wilder Relative Strength Index",
        ),
        meta(
            "macd",
            "MACD (12, 26, 9)",
            "Momentum",
            false,
            "Moving Average Convergence Divergence line, signal, and histogram",
        ),
        meta(
            "stoch-rsi",
            "Stochastic RSI (14, 14, 3, 3)",
            "Momentum",
            false,
            "Stochastic oscillator applied to RSI with %K and %D smoothing",
        ),
        meta(
            "adx-14",
            "ADX / DMI (14)",
            "Momentum",
            false,
            "14-period Average Directional Index with +DI and -DI directional lines",
        ),
        meta(
            "cci-20",
            "CCI 20",
            "Momentum",
            false,
            "20-period Commodity Channel Index typical-price deviation oscillator",
        ),
        // Liquidity & Volume / Order Flow (4)
        meta(
            "vwap",
            "Session VWAP + Bands",
            "Liquidity",
            true,
            "Volume-Weighted Average Price with +/-1 sigma standard deviation bands",
        ),
        meta(
            "vwap-bands",
            "VWAP ±1σ / ±2σ Bands",
            "Liquidity",
            true,
            "Session Volume-Weighted Average Price with ±1σ and ±2σ standard deviation envelopes",
        ),
        meta(
            "obv",
            "On-Balance Volume (OBV)",
            "Volume",
            false,
            "Cumulative volume flow tracking close-to-close buying and selling pressure",
        ),
        meta(
            "cvd",
            "Cumulative Volume Delta (CVD)",
            "Volume",
            false,
            "Estimated cumulative intrabar delta weighted by close location value",
        ),
        meta(
            "mfi-14",
            "Money Flow Index (14)",
            "Volume",
            false,
            "14-period volume-weighted RSI oscillator bounded between 0 and 100",
        ),
        // Structure / LuxAlgo Smart Money Concepts (3)
        meta(
            "smc-swings",
            "LuxAlgo SMC · Market Structure Swings",
            "Structure",
            true,
            "Confirmed pivot high and pivot low market structure levels",
        ),
        meta(
            "smc-fvg",
            "LuxAlgo SMC · Fair Value Gaps (FVG)",
            "Structure",
            true,
            "Active bullish and bearish 3-candle imbalance consequent encroachment mid-levels",
        ),
        meta(
            "smc-ob",
            "LuxAlgo SMC · Order Blocks (OB)",
            "Structure",
            true,
            "Institutional bullish and bearish origin zones preceding impulse displacement",
        ),
        meta(
            "pivots",
            "Pivot Points Standard",
            "Structure",
            true,
            "Classic floor Pivot Points (P, R1-R3, S1-S3) derived from prior session High/Low/Close",
        ),
    ]
}

fn close_series(bars: &[Bar]) -> ValueSeries {
    bars.iter().map(|b| Some(b.close)).collect()
}

/// Simple Moving Average over an arbitrary optional value series.
pub fn sma_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; values.len()];
    }
    let mut out = Vec::with_capacity(values.len());
    for idx in 0..values.len() {
        if idx + 1 < period {
            out.push(None);
            continue;
        }
        let start = idx + 1 - period;
        let window = values.get(start..=idx);
        let avg = window.and_then(|slice| {
            let mut sum = 0.0_f64;
            for item in slice {
                let v = (*item)?;
                if !v.is_finite() {
                    return None;
                }
                sum += v;
            }
            Some(sum / (period as f64))
        });
        out.push(avg);
    }
    out
}

/// Exponential Moving Average over an arbitrary optional value series (SMA-seeded).
pub fn ema_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; values.len()];
    }
    let k = 2.0 / ((period as f64) + 1.0);
    let mut out = Vec::with_capacity(values.len());
    let mut prev: Option<f64> = None;
    let mut seed_sum = 0.0_f64;
    let mut seed_count = 0_usize;

    for opt in values {
        let Some(v) = opt.filter(|val| val.is_finite()) else {
            out.push(None);
            continue;
        };
        if let Some(p) = prev {
            let next = v * k + p * (1.0 - k);
            prev = Some(next);
            out.push(Some(next));
        } else {
            seed_sum += v;
            seed_count = seed_count.saturating_add(1);
            if seed_count == period {
                let first = seed_sum / (period as f64);
                prev = Some(first);
                out.push(Some(first));
            } else {
                out.push(None);
            }
        }
    }
    out
}

/// Linearly Weighted Moving Average over an arbitrary optional value series.
pub fn wma_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; values.len()];
    }
    let weight_sum = (period as f64) * ((period as f64) + 1.0) * 0.5;
    let mut out = Vec::with_capacity(values.len());
    for idx in 0..values.len() {
        if idx + 1 < period {
            out.push(None);
            continue;
        }
        let start = idx + 1 - period;
        let val = values.get(start..=idx).and_then(|slice| {
            let mut acc = 0.0_f64;
            for (offset, item) in slice.iter().enumerate() {
                let v = (*item)?;
                if !v.is_finite() {
                    return None;
                }
                acc += v * ((offset + 1) as f64);
            }
            Some(acc / weight_sum)
        });
        out.push(val);
    }
    out
}

/// Wilder's Running Moving Average (`ta.rma`) over an arbitrary optional value series.
pub fn rma_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; values.len()];
    }
    let alpha = 1.0 / (period as f64);
    let mut out = Vec::with_capacity(values.len());
    let mut prev: Option<f64> = None;
    let mut seed_sum = 0.0_f64;
    let mut seed_count = 0_usize;

    for opt in values {
        let Some(v) = opt.filter(|val| val.is_finite()) else {
            out.push(None);
            continue;
        };
        if let Some(p) = prev {
            let next = alpha * v + (1.0 - alpha) * p;
            prev = Some(next);
            out.push(Some(next));
        } else {
            seed_sum += v;
            seed_count = seed_count.saturating_add(1);
            if seed_count == period {
                let first = seed_sum / (period as f64);
                prev = Some(first);
                out.push(Some(first));
            } else {
                out.push(None);
            }
        }
    }
    out
}

/// Wilder Relative Strength Index (`ta.rsi`) over an arbitrary optional value series.
pub fn rsi_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 || values.is_empty() {
        return vec![None; values.len()];
    }
    let mut gains = Vec::with_capacity(values.len());
    let mut losses = Vec::with_capacity(values.len());
    gains.push(None);
    losses.push(None);

    for idx in 1..values.len() {
        let cur = values
            .get(idx)
            .and_then(|v| *v)
            .filter(|v| v.is_finite());
        let prev = values
            .get(idx.saturating_sub(1))
            .and_then(|v| *v)
            .filter(|v| v.is_finite());
        if let (Some(c), Some(p)) = (cur, prev) {
            let delta = c - p;
            gains.push(Some(delta.max(0.0)));
            losses.push(Some((-delta).max(0.0)));
        } else {
            gains.push(None);
            losses.push(None);
        }
    }

    let avg_gains = rma_values(&gains, period);
    let avg_losses = rma_values(&losses, period);

    let mut out = Vec::with_capacity(values.len());
    for (g_opt, l_opt) in avg_gains.into_iter().zip(avg_losses) {
        let val = match (g_opt, l_opt) {
            (Some(g), Some(l)) => {
                if l <= 1e-12 {
                    if g <= 1e-12 { Some(50.0) } else { Some(100.0) }
                } else {
                    Some((100.0 - (100.0 / (1.0 + g / l))).clamp(0.0, 100.0))
                }
            }
            _ => None,
        };
        out.push(val);
    }
    out
}

/// Rolling highest value (`ta.highest`) over an arbitrary optional value series.
pub fn highest_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; values.len()];
    }
    let mut out = Vec::with_capacity(values.len());
    for idx in 0..values.len() {
        if idx + 1 < period {
            out.push(None);
            continue;
        }
        let start = idx + 1 - period;
        let max_v = values.get(start..=idx).and_then(|slice| {
            let mut best = f64::NEG_INFINITY;
            for item in slice {
                let v = (*item)?;
                if !v.is_finite() {
                    return None;
                }
                best = best.max(v);
            }
            if best.is_finite() { Some(best) } else { None }
        });
        out.push(max_v);
    }
    out
}

/// Rolling lowest value (`ta.lowest`) over an arbitrary optional value series.
pub fn lowest_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; values.len()];
    }
    let mut out = Vec::with_capacity(values.len());
    for idx in 0..values.len() {
        if idx + 1 < period {
            out.push(None);
            continue;
        }
        let start = idx + 1 - period;
        let min_v = values.get(start..=idx).and_then(|slice| {
            let mut best = f64::INFINITY;
            for item in slice {
                let v = (*item)?;
                if !v.is_finite() {
                    return None;
                }
                best = best.min(v);
            }
            if best.is_finite() { Some(best) } else { None }
        });
        out.push(min_v);
    }
    out
}

/// Rolling population standard deviation (`ta.stdev`) over an arbitrary optional value series.
pub fn stdev_values(values: &[Option<f64>], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; values.len()];
    }
    let means = sma_values(values, period);
    let mut out = Vec::with_capacity(values.len());
    for (idx, mean_opt) in means.iter().enumerate() {
        let Some(mean) = *mean_opt else {
            out.push(None);
            continue;
        };
        let start = idx + 1 - period;
        let sd = values.get(start..=idx).and_then(|slice| {
            let mut var = 0.0_f64;
            for item in slice {
                let v = (*item)?;
                if !v.is_finite() {
                    return None;
                }
                let d = v - mean;
                var += d * d;
            }
            Some((var / (period as f64)).sqrt())
        });
        out.push(sd);
    }
    out
}

/// Bollinger Bands `(basis, upper, lower)` over an arbitrary optional value series.
pub fn bollinger_values(
    values: &[Option<f64>],
    period: usize,
    mult: f64,
) -> (ValueSeries, ValueSeries, ValueSeries) {
    let basis = sma_values(values, period);
    let sd = stdev_values(values, period);
    let mut upper = Vec::with_capacity(values.len());
    let mut lower = Vec::with_capacity(values.len());
    for (b_opt, s_opt) in basis.iter().zip(sd.iter()) {
        match (*b_opt, *s_opt) {
            (Some(b), Some(s)) => {
                upper.push(Some(b + mult * s));
                lower.push(Some(b - mult * s));
            }
            _ => {
                upper.push(None);
                lower.push(None);
            }
        }
    }
    (basis, upper, lower)
}

/// MACD `(macd_line, signal_line, histogram)` over an arbitrary optional value series.
pub fn macd_values(
    values: &[Option<f64>],
    fast: usize,
    slow: usize,
    signal: usize,
) -> (ValueSeries, ValueSeries, ValueSeries) {
    let fast_ema = ema_values(values, fast);
    let slow_ema = ema_values(values, slow);
    let mut macd_line = Vec::with_capacity(values.len());
    for (f_opt, s_opt) in fast_ema.iter().zip(slow_ema.iter()) {
        match (*f_opt, *s_opt) {
            (Some(f), Some(s)) => macd_line.push(Some(f - s)),
            _ => macd_line.push(None),
        }
    }
    let signal_line = ema_values(&macd_line, signal);
    let mut histogram = Vec::with_capacity(values.len());
    for (m_opt, s_opt) in macd_line.iter().zip(signal_line.iter()) {
        match (*m_opt, *s_opt) {
            (Some(m), Some(s)) => histogram.push(Some(m - s)),
            _ => histogram.push(None),
        }
    }
    (macd_line, signal_line, histogram)
}

/// Cumulative Volume-Weighted Average Price over an arbitrary value series and volume slice.
pub fn vwap_values(values: &[Option<f64>], volumes: &[f64]) -> ValueSeries {
    let mut out = Vec::with_capacity(values.len());
    let mut cum_pv = 0.0_f64;
    let mut cum_v = 0.0_f64;
    for (idx, val_opt) in values.iter().enumerate() {
        let Some(p) = val_opt.filter(|v| v.is_finite()) else {
            out.push(None);
            continue;
        };
        let vol = volumes
            .get(idx)
            .copied()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0);
        cum_pv += p * vol;
        cum_v += vol;
        if cum_v > 0.0 {
            out.push(Some(cum_pv / cum_v));
        } else {
            out.push(Some(p));
        }
    }
    out
}

pub fn sma(bars: &[Bar], period: usize) -> ValueSeries {
    let closes = close_series(bars);
    sma_values(&closes, period)
}

pub fn ema(bars: &[Bar], period: usize) -> ValueSeries {
    let closes = close_series(bars);
    ema_values(&closes, period)
}

pub fn wma(bars: &[Bar], period: usize) -> ValueSeries {
    let closes = close_series(bars);
    wma_values(&closes, period)
}

pub fn rsi(bars: &[Bar], period: usize) -> ValueSeries {
    let closes = close_series(bars);
    rsi_values(&closes, period)
}

pub fn vwap(bars: &[Bar]) -> ValueSeries {
    let (v, _, _) = vwap_bands(bars, 1.0);
    v
}

/// Session VWAP with ±1σ and ±2σ volume-weighted standard deviation envelopes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VwapBandsOutput {
    pub vwap: ValueSeries,
    pub upper_1: ValueSeries,
    pub lower_1: ValueSeries,
    pub upper_2: ValueSeries,
    pub lower_2: ValueSeries,
}

/// Computes Session VWAP with ±`sigma1` and ±`sigma2` standard deviation bands (optional UTC daily reset).
pub fn vwap_multi_bands(
    bars: &[Bar],
    source: PriceSource,
    sigma1: f64,
    sigma2: f64,
    reset_daily: bool,
) -> VwapBandsOutput {
    let s1 = if sigma1.is_finite() && sigma1 > 0.0 {
        sigma1
    } else {
        1.0
    };
    let s2 = if sigma2.is_finite() && sigma2 > 0.0 {
        sigma2
    } else {
        s1 * 2.0
    };
    let n = bars.len();
    let mut vwap = Vec::with_capacity(n);
    let mut upper_1 = Vec::with_capacity(n);
    let mut lower_1 = Vec::with_capacity(n);
    let mut upper_2 = Vec::with_capacity(n);
    let mut lower_2 = Vec::with_capacity(n);
    let mut cum_pv = 0.0_f64;
    let mut cum_p2v = 0.0_f64;
    let mut cum_v = 0.0_f64;
    let mut prev_day: Option<i64> = None;

    for b in bars {
        if reset_daily {
            let day = b.time_ms.div_euclid(86_400_000);
            if prev_day.is_some_and(|pd| pd != day) {
                cum_pv = 0.0;
                cum_p2v = 0.0;
                cum_v = 0.0;
            }
            prev_day = Some(day);
        }
        let px = source.extract(b);
        let vol = if b.volume.is_finite() && b.volume > 0.0 {
            b.volume
        } else {
            0.0
        };
        cum_pv += px * vol;
        cum_p2v += px * px * vol;
        cum_v += vol;
        if cum_v > 0.0 {
            let v = cum_pv / cum_v;
            let sd = (cum_p2v / cum_v - v * v).max(0.0).sqrt();
            vwap.push(Some(v));
            upper_1.push(Some(v + s1 * sd));
            lower_1.push(Some(v - s1 * sd));
            upper_2.push(Some(v + s2 * sd));
            lower_2.push(Some(v - s2 * sd));
        } else {
            vwap.push(Some(px));
            upper_1.push(Some(px));
            lower_1.push(Some(px));
            upper_2.push(Some(px));
            lower_2.push(Some(px));
        }
    }

    VwapBandsOutput {
        vwap,
        upper_1,
        lower_1,
        upper_2,
        lower_2,
    }
}

/// Session VWAP with +/- `mult` volume-weighted standard deviation bands `(vwap, upper, lower)`.
pub fn vwap_bands(bars: &[Bar], mult: f64) -> (ValueSeries, ValueSeries, ValueSeries) {
    let mut line = Vec::with_capacity(bars.len());
    let mut upper = Vec::with_capacity(bars.len());
    let mut lower = Vec::with_capacity(bars.len());
    let mut cum_pv = 0.0_f64;
    let mut cum_p2v = 0.0_f64;
    let mut cum_v = 0.0_f64;

    for b in bars {
        let typical = (b.high + b.low + b.close) / 3.0;
        cum_pv += typical * b.volume;
        cum_p2v += typical * typical * b.volume;
        cum_v += b.volume;
        if cum_v > 0.0 {
            let v = cum_pv / cum_v;
            let variance = (cum_p2v / cum_v - v * v).max(0.0);
            let sd = variance.sqrt();
            line.push(Some(v));
            upper.push(Some(v + mult * sd));
            lower.push(Some(v - mult * sd));
        } else {
            line.push(Some(typical));
            upper.push(Some(typical));
            lower.push(Some(typical));
        }
    }
    (line, upper, lower)
}

pub fn bollinger(bars: &[Bar], period: usize, mult: f64) -> (ValueSeries, ValueSeries) {
    let closes = close_series(bars);
    let (_, upper, lower) = bollinger_values(&closes, period, mult);
    (upper, lower)
}

/// True Range series over bars.
pub fn true_range(bars: &[Bar]) -> ValueSeries {
    let mut out = Vec::with_capacity(bars.len());
    for (idx, bar) in bars.iter().enumerate() {
        let hl = bar.high - bar.low;
        if idx == 0 {
            out.push(Some(hl));
        } else if let Some(prev) = bars.get(idx.saturating_sub(1)) {
            let hc = (bar.high - prev.close).abs();
            let lc = (bar.low - prev.close).abs();
            out.push(Some(hl.max(hc).max(lc)));
        } else {
            out.push(Some(hl));
        }
    }
    out
}

/// Average True Range (`ta.atr`) using Wilder RMA smoothing.
pub fn atr(bars: &[Bar], period: usize) -> ValueSeries {
    let tr = true_range(bars);
    rma_values(&tr, period)
}

/// MACD `(macd_line, signal_line, histogram)` over bar closes.
pub fn macd(
    bars: &[Bar],
    fast: usize,
    slow: usize,
    signal: usize,
) -> (ValueSeries, ValueSeries, ValueSeries) {
    let closes = close_series(bars);
    macd_values(&closes, fast, slow, signal)
}

/// Stochastic RSI `(%K, %D)` bounded in `0.0..=100.0`.
pub fn stoch_rsi(
    bars: &[Bar],
    rsi_len: usize,
    stoch_len: usize,
    k_smooth: usize,
    d_smooth: usize,
) -> (ValueSeries, ValueSeries) {
    let r = rsi(bars, rsi_len);
    let hi = highest_values(&r, stoch_len);
    let lo = lowest_values(&r, stoch_len);
    let mut raw_k = Vec::with_capacity(bars.len());
    for ((r_opt, h_opt), l_opt) in r.iter().zip(hi.iter()).zip(lo.iter()) {
        let val = match (*r_opt, *h_opt, *l_opt) {
            (Some(rv), Some(hv), Some(lv)) => {
                let span = hv - lv;
                if span <= 1e-12 {
                    Some(50.0)
                } else {
                    Some((((rv - lv) / span) * 100.0).clamp(0.0, 100.0))
                }
            }
            _ => None,
        };
        raw_k.push(val);
    }
    let k = sma_values(&raw_k, k_smooth);
    let d = sma_values(&k, d_smooth);
    (k, d)
}

/// Supertrend `(supertrend_value, direction)` following Pine Script convention:
/// `direction == Some(-1)` for bullish uptrend, `Some(1)` for bearish downtrend.
pub fn supertrend(bars: &[Bar], atr_period: usize, factor: f64) -> (ValueSeries, Vec<Option<i8>>) {
    let atr_vals = atr(bars, atr_period);
    let mut st_out = Vec::with_capacity(bars.len());
    let mut dir_out = Vec::with_capacity(bars.len());

    let mut prev_final_upper: Option<f64> = None;
    let mut prev_final_lower: Option<f64> = None;
    let mut prev_dir: Option<i8> = None;

    for (idx, bar) in bars.iter().enumerate() {
        let Some(atr_v) = atr_vals.get(idx).and_then(|v| *v) else {
            st_out.push(None);
            dir_out.push(None);
            continue;
        };
        let hl2 = 0.5 * (bar.high + bar.low);
        let basic_upper = hl2 + factor * atr_v;
        let basic_lower = hl2 - factor * atr_v;
        let prev_close = idx
            .checked_sub(1)
            .and_then(|p| bars.get(p))
            .map(|b| b.close);

        let final_upper = match (prev_final_upper, prev_close) {
            (Some(pu), Some(pc)) => {
                if basic_upper < pu || pc > pu {
                    basic_upper
                } else {
                    pu
                }
            }
            _ => basic_upper,
        };

        let final_lower = match (prev_final_lower, prev_close) {
            (Some(pl), Some(pc)) => {
                if basic_lower > pl || pc < pl {
                    basic_lower
                } else {
                    pl
                }
            }
            _ => basic_lower,
        };

        let direction: i8 = match prev_dir {
            None => {
                if bar.close >= hl2 {
                    -1
                } else {
                    1
                }
            }
            Some(1) => {
                if bar.close > final_upper {
                    -1
                } else {
                    1
                }
            }
            Some(_) => {
                if bar.close < final_lower {
                    1
                } else {
                    -1
                }
            }
        };

        let st_val = if direction < 0 {
            final_lower
        } else {
            final_upper
        };

        prev_final_upper = Some(final_upper);
        prev_final_lower = Some(final_lower);
        prev_dir = Some(direction);

        st_out.push(Some(st_val));
        dir_out.push(Some(direction));
    }

    (st_out, dir_out)
}

/// Complete TradingView Ichimoku Kinko Hyo output including Chikou Span (lagging span).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IchimokuOutput {
    pub tenkan_sen: ValueSeries,
    pub kijun_sen: ValueSeries,
    pub senkou_span_a: ValueSeries,
    pub senkou_span_b: ValueSeries,
    pub chikou_span: ValueSeries,
}

/// Computes full TradingView Ichimoku Cloud (`Tenkan-sen`, `Kijun-sen`, displaced `Senkou Span A/B`, and lagging `Chikou Span`).
pub fn ichimoku_full(
    bars: &[Bar],
    tenkan: usize,
    kijun: usize,
    senkou_b: usize,
    displacement: usize,
) -> IchimokuOutput {
    let highs: ValueSeries = bars.iter().map(|b| Some(b.high)).collect();
    let lows: ValueSeries = bars.iter().map(|b| Some(b.low)).collect();

    let mid_for = |len: usize| -> ValueSeries {
        let hi = highest_values(&highs, len.max(1));
        let lo = lowest_values(&lows, len.max(1));
        hi.into_iter()
            .zip(lo)
            .map(|(h, l)| match (h, l) {
                (Some(hv), Some(lv)) => Some(0.5 * (hv + lv)),
                _ => None,
            })
            .collect()
    };

    let tenkan_sen = mid_for(tenkan);
    let kijun_sen = mid_for(kijun);
    let raw_span_b = mid_for(senkou_b);

    let raw_span_a: ValueSeries = tenkan_sen
        .iter()
        .zip(kijun_sen.iter())
        .map(|(t, k)| match (*t, *k) {
            (Some(tv), Some(kv)) => Some(0.5 * (tv + kv)),
            _ => None,
        })
        .collect();

    let disp = displacement;
    let mut senkou_span_a = vec![None; bars.len()];
    let mut senkou_span_b = vec![None; bars.len()];
    for idx in disp..bars.len() {
        let src = idx - disp;
        if let Some(slot) = senkou_span_a.get_mut(idx) {
            *slot = raw_span_a.get(src).and_then(|v| *v);
        }
        if let Some(slot) = senkou_span_b.get_mut(idx) {
            *slot = raw_span_b.get(src).and_then(|v| *v);
        }
    }

    let mut chikou_span = vec![None; bars.len()];
    for idx in 0..bars.len() {
        if let Some(future_bar) = bars.get(idx.saturating_add(disp))
            && let Some(slot) = chikou_span.get_mut(idx)
        {
            *slot = Some(future_bar.close);
        }
    }

    IchimokuOutput {
        tenkan_sen,
        kijun_sen,
        senkou_span_a,
        senkou_span_b,
        chikou_span,
    }
}

/// Ichimoku Cloud `(tenkan_sen, kijun_sen, senkou_span_a, senkou_span_b)`.
pub fn ichimoku(
    bars: &[Bar],
    tenkan: usize,
    kijun: usize,
    senkou_b: usize,
) -> (ValueSeries, ValueSeries, ValueSeries, ValueSeries) {
    let full = ichimoku_full(bars, tenkan, kijun, senkou_b, kijun);
    (
        full.tenkan_sen,
        full.kijun_sen,
        full.senkou_span_a,
        full.senkou_span_b,
    )
}

/// Classic TradingView Pivot Points Standard (`P`, `R1..R3`, `S1..S3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PivotPointsOutput {
    pub p: ValueSeries,
    pub r1: ValueSeries,
    pub r2: ValueSeries,
    pub r3: ValueSeries,
    pub s1: ValueSeries,
    pub s2: ValueSeries,
    pub s3: ValueSeries,
}

/// Computes Standard Floor Pivot Points (`P, R1, R2, R3, S1, S2, S3`) from the prior completed session.
///
/// When `period <= 1`, bars are grouped by UTC day (falling back to fixed intraday chunks if all bars
/// fall on a single UTC day). When `period > 1`, bars are grouped into contiguous `period`-bar sessions.
pub fn pivot_points_standard(bars: &[Bar], period: usize) -> PivotPointsOutput {
    let n = bars.len();
    let mut p = vec![None; n];
    let mut r1 = vec![None; n];
    let mut r2 = vec![None; n];
    let mut r3 = vec![None; n];
    let mut s1 = vec![None; n];
    let mut s2 = vec![None; n];
    let mut s3 = vec![None; n];

    if n < 2 {
        return PivotPointsOutput {
            p,
            r1,
            r2,
            r3,
            s1,
            s2,
            s3,
        };
    }

    let mut use_utc_days = false;
    if period <= 1
        && let Some(first) = bars.first()
    {
        let first_day = first.time_ms.div_euclid(86_400_000);
        use_utc_days = bars
            .iter()
            .any(|b| b.time_ms.div_euclid(86_400_000) != first_day);
    }
    let chunk_len = if period > 1 {
        period.min(n.saturating_sub(1).max(1))
    } else {
        (n / 2).clamp(1, 24)
    };

    let session_key = |idx: usize, bar: &Bar| -> i64 {
        if use_utc_days {
            bar.time_ms.div_euclid(86_400_000)
        } else {
            (idx / chunk_len) as i64
        }
    };

    let mut cur_key: Option<i64> = None;
    let mut cur_hi = f64::NEG_INFINITY;
    let mut cur_lo = f64::INFINITY;
    let mut cur_close = 0.0_f64;
    let mut prev_levels: Option<(f64, f64, f64, f64, f64, f64, f64)> = None;

    for (idx, bar) in bars.iter().enumerate() {
        let key = session_key(idx, bar);
        if cur_key.is_some_and(|ck| ck != key) {
            if cur_hi.is_finite() && cur_lo.is_finite() && cur_close.is_finite() {
                let pp = (cur_hi + cur_lo + cur_close) / 3.0;
                let range = cur_hi - cur_lo;
                let lv_r1 = 2.0 * pp - cur_lo;
                let lv_s1 = 2.0 * pp - cur_hi;
                let lv_r2 = pp + range;
                let lv_s2 = pp - range;
                let lv_r3 = cur_hi + 2.0 * (pp - cur_lo);
                let lv_s3 = cur_lo - 2.0 * (cur_hi - pp);
                prev_levels = Some((pp, lv_r1, lv_r2, lv_r3, lv_s1, lv_s2, lv_s3));
            }
            cur_hi = bar.high;
            cur_lo = bar.low;
            cur_close = bar.close;
            cur_key = Some(key);
        } else {
            if cur_key.is_none() {
                cur_key = Some(key);
                cur_hi = bar.high;
                cur_lo = bar.low;
            } else {
                cur_hi = cur_hi.max(bar.high);
                cur_lo = cur_lo.min(bar.low);
            }
            cur_close = bar.close;
        }

        if let Some((pp, lv_r1, lv_r2, lv_r3, lv_s1, lv_s2, lv_s3)) = prev_levels {
            if let Some(slot) = p.get_mut(idx) {
                *slot = Some(pp);
            }
            if let Some(slot) = r1.get_mut(idx) {
                *slot = Some(lv_r1);
            }
            if let Some(slot) = r2.get_mut(idx) {
                *slot = Some(lv_r2);
            }
            if let Some(slot) = r3.get_mut(idx) {
                *slot = Some(lv_r3);
            }
            if let Some(slot) = s1.get_mut(idx) {
                *slot = Some(lv_s1);
            }
            if let Some(slot) = s2.get_mut(idx) {
                *slot = Some(lv_s2);
            }
            if let Some(slot) = s3.get_mut(idx) {
                *slot = Some(lv_s3);
            }
        }
    }

    PivotPointsOutput {
        p,
        r1,
        r2,
        r3,
        s1,
        s2,
        s3,
    }
}

/// Parabolic SAR using Wilder's acceleration factor (`step`, `max_af`).
pub fn psar(bars: &[Bar], step: f64, max_af: f64) -> ValueSeries {
    if bars.len() < 2 || step <= 0.0 || max_af <= 0.0 {
        return vec![None; bars.len()];
    }
    let mut out = Vec::with_capacity(bars.len());
    out.push(None);

    let (Some(b0), Some(b1)) = (bars.first(), bars.get(1)) else {
        return vec![None; bars.len()];
    };

    let mut uptrend = b1.close >= b0.close;
    let mut sar = if uptrend { b0.low } else { b0.high };
    let mut ep = if uptrend { b1.high } else { b1.low };
    let mut af = step.min(max_af);
    out.push(Some(sar));

    for idx in 2..bars.len() {
        let (Some(cur), Some(prev1), Some(prev2)) = (
            bars.get(idx),
            bars.get(idx.saturating_sub(1)),
            bars.get(idx.saturating_sub(2)),
        ) else {
            out.push(None);
            continue;
        };

        let mut next_sar = sar + af * (ep - sar);
        if uptrend {
            next_sar = next_sar.min(prev1.low).min(prev2.low);
            if cur.low < next_sar {
                uptrend = false;
                sar = ep.max(prev1.high).max(cur.high);
                ep = cur.low;
                af = step.min(max_af);
            } else {
                sar = next_sar;
                if cur.high > ep {
                    ep = cur.high;
                    af = (af + step).min(max_af);
                }
            }
        } else {
            next_sar = next_sar.max(prev1.high).max(prev2.high);
            if cur.high > next_sar {
                uptrend = true;
                sar = ep.min(prev1.low).min(cur.low);
                ep = cur.high;
                af = step.min(max_af);
            } else {
                sar = next_sar;
                if cur.low < ep {
                    ep = cur.low;
                    af = (af + step).min(max_af);
                }
            }
        }
        out.push(Some(sar));
    }

    out
}

/// Keltner Channels `(upper, basis, lower)` = `EMA(ema_period) +/- mult * ATR(atr_period)`.
pub fn keltner(
    bars: &[Bar],
    ema_period: usize,
    atr_period: usize,
    mult: f64,
) -> (ValueSeries, ValueSeries, ValueSeries) {
    let basis = ema(bars, ema_period);
    let atr_vals = atr(bars, atr_period);
    let mut upper = Vec::with_capacity(bars.len());
    let mut lower = Vec::with_capacity(bars.len());
    for (b_opt, a_opt) in basis.iter().zip(atr_vals.iter()) {
        match (*b_opt, *a_opt) {
            (Some(b), Some(a)) => {
                upper.push(Some(b + mult * a));
                lower.push(Some(b - mult * a));
            }
            _ => {
                upper.push(None);
                lower.push(None);
            }
        }
    }
    (upper, basis, lower)
}

/// Donchian Channels `(upper, mid, lower)` over `period` bars.
pub fn donchian(bars: &[Bar], period: usize) -> (ValueSeries, ValueSeries, ValueSeries) {
    let highs: ValueSeries = bars.iter().map(|b| Some(b.high)).collect();
    let lows: ValueSeries = bars.iter().map(|b| Some(b.low)).collect();
    let upper = highest_values(&highs, period);
    let lower = lowest_values(&lows, period);
    let mid = upper
        .iter()
        .zip(lower.iter())
        .map(|(u, l)| match (*u, *l) {
            (Some(uv), Some(lv)) => Some(0.5 * (uv + lv)),
            _ => None,
        })
        .collect();
    (upper, mid, lower)
}

/// Wilder ADX / DMI `(adx, plus_di, minus_di)`.
pub fn adx(bars: &[Bar], period: usize) -> (ValueSeries, ValueSeries, ValueSeries) {
    if period == 0 || bars.is_empty() {
        return (
            vec![None; bars.len()],
            vec![None; bars.len()],
            vec![None; bars.len()],
        );
    }
    let mut tr_s = Vec::with_capacity(bars.len());
    let mut plus_dm_s = Vec::with_capacity(bars.len());
    let mut minus_dm_s = Vec::with_capacity(bars.len());
    tr_s.push(None);
    plus_dm_s.push(None);
    minus_dm_s.push(None);

    for idx in 1..bars.len() {
        let (Some(cur), Some(prev)) = (bars.get(idx), bars.get(idx.saturating_sub(1))) else {
            tr_s.push(None);
            plus_dm_s.push(None);
            minus_dm_s.push(None);
            continue;
        };
        let up_move = cur.high - prev.high;
        let down_move = prev.low - cur.low;
        let plus_dm = if up_move > down_move && up_move > 0.0 {
            up_move
        } else {
            0.0
        };
        let minus_dm = if down_move > up_move && down_move > 0.0 {
            down_move
        } else {
            0.0
        };
        let tr = (cur.high - cur.low)
            .max((cur.high - prev.close).abs())
            .max((cur.low - prev.close).abs());
        tr_s.push(Some(tr));
        plus_dm_s.push(Some(plus_dm));
        minus_dm_s.push(Some(minus_dm));
    }

    let sm_tr = rma_values(&tr_s, period);
    let sm_plus = rma_values(&plus_dm_s, period);
    let sm_minus = rma_values(&minus_dm_s, period);

    let mut plus_di = Vec::with_capacity(bars.len());
    let mut minus_di = Vec::with_capacity(bars.len());
    let mut dx = Vec::with_capacity(bars.len());

    for ((t_opt, p_opt), m_opt) in sm_tr.iter().zip(sm_plus.iter()).zip(sm_minus.iter()) {
        match (*t_opt, *p_opt, *m_opt) {
            (Some(t), Some(p), Some(m)) => {
                let pdi = if t > 1e-12 { 100.0 * p / t } else { 0.0 };
                let mdi = if t > 1e-12 { 100.0 * m / t } else { 0.0 };
                let sum = pdi + mdi;
                let dx_val = if sum > 1e-12 {
                    100.0 * (pdi - mdi).abs() / sum
                } else {
                    0.0
                };
                plus_di.push(Some(pdi));
                minus_di.push(Some(mdi));
                dx.push(Some(dx_val));
            }
            _ => {
                plus_di.push(None);
                minus_di.push(None);
                dx.push(None);
            }
        }
    }

    let adx_line = rma_values(&dx, period);
    (adx_line, plus_di, minus_di)
}

/// Commodity Channel Index (`CCI`) over typical price `(H + L + C) / 3`.
pub fn cci(bars: &[Bar], period: usize) -> ValueSeries {
    if period == 0 {
        return vec![None; bars.len()];
    }
    let tp: ValueSeries = bars
        .iter()
        .map(|b| Some((b.high + b.low + b.close) / 3.0))
        .collect();
    let sma_tp = sma_values(&tp, period);
    let mut out = Vec::with_capacity(bars.len());
    for (idx, mean_opt) in sma_tp.iter().enumerate() {
        let (Some(mean), Some(cur_tp)) = (*mean_opt, tp.get(idx).and_then(|v| *v)) else {
            out.push(None);
            continue;
        };
        let start = idx + 1 - period;
        let md = tp.get(start..=idx).and_then(|slice| {
            let mut sum = 0.0_f64;
            for item in slice {
                sum += ((*item)? - mean).abs();
            }
            Some(sum / (period as f64))
        });
        let val = md.map(|dev| {
            if dev > 1e-12 {
                (cur_tp - mean) / (0.015 * dev)
            } else {
                0.0
            }
        });
        out.push(val);
    }
    out
}

/// On-Balance Volume (OBV).
pub fn obv(bars: &[Bar]) -> ValueSeries {
    let mut out = Vec::with_capacity(bars.len());
    let mut acc = 0.0_f64;
    for (idx, bar) in bars.iter().enumerate() {
        if idx > 0
            && let Some(prev) = bars.get(idx.saturating_sub(1))
        {
            if bar.close > prev.close {
                acc += bar.volume;
            } else if bar.close < prev.close {
                acc -= bar.volume;
            }
        }
        out.push(Some(acc));
    }
    out
}

/// Cumulative Volume Delta (CVD) estimated via `(2*close - high - low)/(high - low) * volume`.
pub fn cvd(bars: &[Bar]) -> ValueSeries {
    let mut out = Vec::with_capacity(bars.len());
    let mut acc = 0.0_f64;
    for bar in bars {
        let range = bar.high - bar.low;
        let delta = if range.abs() > 1e-12 {
            ((2.0 * bar.close - bar.high - bar.low) / range) * bar.volume
        } else {
            0.0
        };
        acc += delta;
        out.push(Some(acc));
    }
    out
}

/// Money Flow Index (MFI) bounded in `0.0..=100.0`.
pub fn mfi(bars: &[Bar], period: usize) -> ValueSeries {
    if period == 0 || bars.is_empty() {
        return vec![None; bars.len()];
    }
    let mut pos_mf = Vec::with_capacity(bars.len());
    let mut neg_mf = Vec::with_capacity(bars.len());
    pos_mf.push(0.0_f64);
    neg_mf.push(0.0_f64);

    for idx in 1..bars.len() {
        let (Some(cur), Some(prev)) = (bars.get(idx), bars.get(idx.saturating_sub(1))) else {
            pos_mf.push(0.0);
            neg_mf.push(0.0);
            continue;
        };
        let cur_tp = (cur.high + cur.low + cur.close) / 3.0;
        let prev_tp = (prev.high + prev.low + prev.close) / 3.0;
        let raw = cur_tp * cur.volume;
        if cur_tp > prev_tp {
            pos_mf.push(raw);
            neg_mf.push(0.0);
        } else if cur_tp < prev_tp {
            pos_mf.push(0.0);
            neg_mf.push(raw);
        } else {
            pos_mf.push(0.0);
            neg_mf.push(0.0);
        }
    }

    let mut out = Vec::with_capacity(bars.len());
    for idx in 0..bars.len() {
        if idx < period {
            out.push(None);
            continue;
        }
        let start = idx + 1 - period;
        let pos_sum: f64 = pos_mf
            .get(start..=idx)
            .map_or(0.0, |s| s.iter().copied().sum());
        let neg_sum: f64 = neg_mf
            .get(start..=idx)
            .map_or(0.0, |s| s.iter().copied().sum());
        let val = if neg_sum <= 1e-12 {
            if pos_sum <= 1e-12 { 50.0 } else { 100.0 }
        } else {
            (100.0 - (100.0 / (1.0 + pos_sum / neg_sum))).clamp(0.0, 100.0)
        };
        out.push(Some(val));
    }
    out
}

/// LuxAlgo SMC Market Structure Swings: confirmed pivot highs and pivot lows (no lookahead).
pub fn smc_swings(bars: &[Bar], pivot_len: usize) -> (ValueSeries, ValueSeries) {
    let p_len = pivot_len.max(1);
    let mut swing_hi = Vec::with_capacity(bars.len());
    let mut swing_lo = Vec::with_capacity(bars.len());
    let mut active_hi: Option<f64> = None;
    let mut active_lo: Option<f64> = None;

    for idx in 0..bars.len() {
        if idx >= p_len.saturating_mul(2) {
            let center = idx - p_len;
            let start = center - p_len;
            if let (Some(c_bar), Some(win)) = (bars.get(center), bars.get(start..=idx)) {
                let is_hi = win.iter().all(|b| c_bar.high >= b.high);
                let is_lo = win.iter().all(|b| c_bar.low <= b.low);
                if is_hi {
                    active_hi = Some(c_bar.high);
                }
                if is_lo {
                    active_lo = Some(c_bar.low);
                }
            }
        }
        // Fallback to rolling range before first confirmed pivot so early bars stay informative.
        let hi_val = active_hi.or_else(|| {
            let start = idx.saturating_sub(p_len.saturating_mul(2));
            bars.get(start..=idx)
                .and_then(|win| win.iter().map(|b| b.high).reduce(f64::max))
        });
        let lo_val = active_lo.or_else(|| {
            let start = idx.saturating_sub(p_len.saturating_mul(2));
            bars.get(start..=idx)
                .and_then(|win| win.iter().map(|b| b.low).reduce(f64::min))
        });
        swing_hi.push(hi_val);
        swing_lo.push(lo_val);
    }

    (swing_hi, swing_lo)
}

/// LuxAlgo SMC Fair Value Gaps `(bullish_fvg_mid, bearish_fvg_mid)`.
/// Tracks active 3-candle imbalances (`bar[i].low > bar[i-2].high` / `bar[i].high < bar[i-2].low`).
pub fn smc_fvg(bars: &[Bar]) -> (ValueSeries, ValueSeries) {
    let mut bull_out = Vec::with_capacity(bars.len());
    let mut bear_out = Vec::with_capacity(bars.len());
    let mut active_bull: Option<(f64, f64)> = None;
    let mut active_bear: Option<(f64, f64)> = None;

    for (idx, bar) in bars.iter().enumerate() {
        if let Some((lo, _)) = active_bull
            && bar.low <= lo
        {
            active_bull = None;
        }
        if let Some((_, hi)) = active_bear
            && bar.high >= hi
        {
            active_bear = None;
        }

        if idx >= 2
            && let Some(prev2) = bars.get(idx - 2)
        {
            if bar.low > prev2.high {
                active_bull = Some((prev2.high, bar.low));
            }
            if bar.high < prev2.low {
                active_bear = Some((bar.high, prev2.low));
            }
        }

        bull_out.push(active_bull.map(|(lo, hi)| 0.5 * (lo + hi)));
        bear_out.push(active_bear.map(|(lo, hi)| 0.5 * (lo + hi)));
    }

    (bull_out, bear_out)
}

/// LuxAlgo SMC Order Blocks `(bullish_ob_mid, bearish_ob_mid)`.
/// Tracks institutional origin candles immediately preceding ATR-qualified impulse displacement.
pub fn smc_ob(bars: &[Bar], atr_period: usize) -> (ValueSeries, ValueSeries) {
    let atr_vals = atr(bars, atr_period.max(1));
    let mut bull_out = Vec::with_capacity(bars.len());
    let mut bear_out = Vec::with_capacity(bars.len());
    let mut active_bull: Option<(f64, f64)> = None;
    let mut active_bear: Option<(f64, f64)> = None;

    for (idx, bar) in bars.iter().enumerate() {
        if let Some((lo, _)) = active_bull
            && bar.close < lo
        {
            active_bull = None;
        }
        if let Some((_, hi)) = active_bear
            && bar.close > hi
        {
            active_bear = None;
        }

        if idx >= 2
            && let Some(a) = atr_vals.get(idx).and_then(|v| *v)
        {
            let body = (bar.close - bar.open).abs();
            let range = bar.high - bar.low;
            let displaced = body >= 0.85 * a || range >= 1.25 * a;
            if displaced {
                let lookback_start = idx.saturating_sub(5);
                if bar.close > bar.open {
                    for back in (lookback_start..idx).rev() {
                        if let Some(cand) = bars.get(back)
                            && cand.close < cand.open
                        {
                            active_bull = Some((cand.low, cand.high));
                            break;
                        }
                    }
                } else if bar.close < bar.open {
                    for back in (lookback_start..idx).rev() {
                        if let Some(cand) = bars.get(back)
                            && cand.close > cand.open
                        {
                            active_bear = Some((cand.low, cand.high));
                            break;
                        }
                    }
                }
            }
        }

        bull_out.push(active_bull.map(|(lo, hi)| 0.5 * (lo + hi)));
        bear_out.push(active_bear.map(|(lo, hi)| 0.5 * (lo + hi)));
    }

    (bull_out, bear_out)
}

fn plot(name: &str, color_hex: u32, overlay: bool, values: ValueSeries) -> IndicatorPlot {
    IndicatorPlot {
        name: name.to_owned(),
        color_hex,
        overlay,
        values,
    }
}

/// Evaluates an indicator slug over a `BarSeries` with default parameters.
pub fn evaluate_slug(series: &BarSeries, slug: &str) -> Vec<IndicatorPlot> {
    let params = IndicatorParams::for_slug(slug);
    evaluate_with_params(series, slug, &params)
}

/// Evaluates an indicator `slug` over `series` honoring user-configured [`IndicatorParams`]
/// (`period`, `fast_period`, `slow_period`, `signal_period`, `std_dev`, `source`, `color_hex`, `line_width`).
pub fn evaluate_with_params(
    series: &BarSeries,
    slug: &str,
    params: &IndicatorParams,
) -> Vec<IndicatorPlot> {
    let bars: Vec<Bar> = series.iter().collect();
    let period = params.period.max(1);
    let fast_p = params.fast_period.max(1);
    let slow_p = params.slow_period.max(1);
    let sig_p = params.signal_period.max(1);
    let mult = if params.std_dev.is_finite() && params.std_dev > 0.0 {
        params.std_dev
    } else {
        2.0
    };
    let src = params.source.series(&bars);
    let primary_color = |default_hex: u32| params.color_hex.unwrap_or(default_hex);

    match slug {
        // Trend
        "ema-9" | "ema-20" | "ema-50" | "ema-200" | "ema" => {
            let def_col = IndicatorParams::for_slug(slug)
                .color_hex
                .unwrap_or(0x005C_DCF5);
            vec![plot(
                &format!("EMA {period}"),
                primary_color(def_col),
                true,
                ema_values(&src, period),
            )]
        }
        "sma-20" | "sma-50" | "sma-200" | "sma" => {
            let def_col = IndicatorParams::for_slug(slug)
                .color_hex
                .unwrap_or(0x00B6_D2F9);
            vec![plot(
                &format!("SMA {period}"),
                primary_color(def_col),
                true,
                sma_values(&src, period),
            )]
        }
        "wma-20" | "wma" => vec![plot(
            &format!("WMA {period}"),
            primary_color(0x0081_8CF8),
            true,
            wma_values(&src, period),
        )],
        "supertrend" => {
            let (st, dir) = supertrend(&bars, period, mult);
            let mut bull = Vec::with_capacity(bars.len());
            let mut bear = Vec::with_capacity(bars.len());
            for (v_opt, d_opt) in st.into_iter().zip(dir) {
                match (v_opt, d_opt) {
                    (Some(v), Some(d)) if d < 0 => {
                        bull.push(Some(v));
                        bear.push(None);
                    }
                    (Some(v), Some(_)) => {
                        bull.push(None);
                        bear.push(Some(v));
                    }
                    _ => {
                        bull.push(None);
                        bear.push(None);
                    }
                }
            }
            vec![
                plot("Supertrend Bull", primary_color(0x0022_AB94), true, bull),
                plot("Supertrend Bear", 0x00F9_5F6B, true, bear),
            ]
        }
        "ichimoku" => {
            let disp = if params.signal_period > 0 {
                params.signal_period
            } else {
                fast_p
            };
            let out = ichimoku_full(&bars, period, fast_p, slow_p, disp);
            vec![
                plot("Tenkan-sen", primary_color(0x0038_BDF8), true, out.tenkan_sen),
                plot("Kijun-sen", 0x00F9_5F6B, true, out.kijun_sen),
                plot("Senkou Span A", 0x0022_AB94, true, out.senkou_span_a),
                plot("Senkou Span B", 0x00F2_3645, true, out.senkou_span_b),
                plot("Chikou Span", 0x00A7_8BFA, true, out.chikou_span),
            ]
        }
        "pivots" | "pivot-points" => {
            let out = pivot_points_standard(&bars, params.period);
            vec![
                plot("Pivot P", primary_color(0x00F5_9E0B), true, out.p),
                plot("Pivot R1", 0x00F2_3645, true, out.r1),
                plot("Pivot R2", 0x00FB_7185, true, out.r2),
                plot("Pivot R3", 0x00E1_1D48, true, out.r3),
                plot("Pivot S1", 0x0022_AB94, true, out.s1),
                plot("Pivot S2", 0x0034_D399, true, out.s2),
                plot("Pivot S3", 0x0010_B981, true, out.s3),
            ]
        }
        "psar" => {
            let step = if params.std_dev.is_finite() && params.std_dev > 0.0 && params.std_dev < 0.5 {
                params.std_dev
            } else {
                0.02
            };
            vec![plot(
                "Parabolic SAR",
                primary_color(0x00FB_923C),
                true,
                psar(&bars, step, 0.2),
            )]
        }

        // Volatility
        "bb-20" | "bb" => {
            let (basis, upper, lower) = bollinger_values(&src, period, mult);
            let band_col = primary_color(0x006E_E2F6);
            vec![
                plot("BB Upper", band_col, true, upper),
                plot("BB Basis", 0x0094_A3B8, true, basis),
                plot("BB Lower", band_col, true, lower),
            ]
        }
        "kc-20" | "kc" => {
            let basis = ema_values(&src, period);
            let atr_vals = atr(&bars, fast_p);
            let mut upper = Vec::with_capacity(bars.len());
            let mut lower = Vec::with_capacity(bars.len());
            for (b_opt, a_opt) in basis.iter().zip(atr_vals.iter()) {
                match (*b_opt, *a_opt) {
                    (Some(b), Some(a)) => {
                        upper.push(Some(b + mult * a));
                        lower.push(Some(b - mult * a));
                    }
                    _ => {
                        upper.push(None);
                        lower.push(None);
                    }
                }
            }
            let band_col = primary_color(0x00A7_8BFA);
            vec![
                plot("KC Upper", band_col, true, upper),
                plot("KC Basis", 0x00C4_B5FD, true, basis),
                plot("KC Lower", band_col, true, lower),
            ]
        }
        "dc-20" | "dc" => {
            let (upper, mid, lower) = donchian(&bars, period);
            let band_col = primary_color(0x002D_D4BF);
            vec![
                plot("DC Upper", band_col, true, upper),
                plot("DC Mid", 0x0094_A3B8, true, mid),
                plot("DC Lower", band_col, true, lower),
            ]
        }
        "atr-14" | "atr" => vec![plot(
            &format!("ATR {period}"),
            primary_color(0x00F5_9E0B),
            false,
            atr(&bars, period),
        )],

        // Momentum
        "rsi-14" | "rsi" => vec![plot(
            &format!("RSI {period}"),
            primary_color(0x00B6_D2F9),
            false,
            rsi_values(&src, period),
        )],
        "macd" => {
            let (line, sig, hist) = macd_values(&src, fast_p, slow_p, sig_p);
            vec![
                plot("MACD", primary_color(0x0038_BDF8), false, line),
                plot("MACD Signal", 0x00FB_923C, false, sig),
                plot("MACD Hist", 0x0022_AB94, false, hist),
            ]
        }
        "stoch-rsi" | "stoch" => {
            let r = rsi_values(&src, period);
            let hi = highest_values(&r, period);
            let lo = lowest_values(&r, period);
            let mut raw_k = Vec::with_capacity(bars.len());
            for ((r_opt, h_opt), l_opt) in r.iter().zip(hi.iter()).zip(lo.iter()) {
                let val = match (*r_opt, *h_opt, *l_opt) {
                    (Some(rv), Some(hv), Some(lv)) => {
                        let span = hv - lv;
                        if span <= 1e-12 {
                            Some(50.0)
                        } else {
                            Some((((rv - lv) / span) * 100.0).clamp(0.0, 100.0))
                        }
                    }
                    _ => None,
                };
                raw_k.push(val);
            }
            let k = sma_values(&raw_k, fast_p);
            let d = sma_values(&k, slow_p);
            vec![
                plot("StochRSI %K", primary_color(0x0038_BDF8), false, k),
                plot("StochRSI %D", 0x00FB_923C, false, d),
            ]
        }
        "adx-14" | "adx" => {
            let (adx_l, plus_di, minus_di) = adx(&bars, period);
            vec![
                plot(&format!("ADX {period}"), primary_color(0x00FB_BF24), false, adx_l),
                plot(&format!("+DI {period}"), 0x0022_AB94, false, plus_di),
                plot(&format!("-DI {period}"), 0x00F9_5F6B, false, minus_di),
            ]
        }
        "cci-20" | "cci" => vec![plot(
            &format!("CCI {period}"),
            primary_color(0x00C0_84FC),
            false,
            cci(&bars, period),
        )],

        // Liquidity & Volume / Order Flow
        "vwap" => {
            let mut line = Vec::with_capacity(bars.len());
            let mut upper = Vec::with_capacity(bars.len());
            let mut lower = Vec::with_capacity(bars.len());
            let mut cum_pv = 0.0_f64;
            let mut cum_p2v = 0.0_f64;
            let mut cum_v = 0.0_f64;
            for b in &bars {
                let px = params.source.extract(b);
                cum_pv += px * b.volume;
                cum_p2v += px * px * b.volume;
                cum_v += b.volume;
                if cum_v > 0.0 {
                    let v = cum_pv / cum_v;
                    let sd = (cum_p2v / cum_v - v * v).max(0.0).sqrt();
                    line.push(Some(v));
                    upper.push(Some(v + mult * sd));
                    lower.push(Some(v - mult * sd));
                } else {
                    line.push(Some(px));
                    upper.push(Some(px));
                    lower.push(Some(px));
                }
            }
            vec![
                plot("VWAP", primary_color(0x00FF_8A1A), true, line),
                plot(&format!("VWAP +{mult:.1}σ"), 0x00FD_BA74, true, upper),
                plot(&format!("VWAP -{mult:.1}σ"), 0x00FD_BA74, true, lower),
            ]
        }
        "vwap-bands" => {
            let s1 = mult;
            let s2 = mult * 2.0;
            let out = vwap_multi_bands(&bars, params.source, s1, s2, true);
            vec![
                plot("VWAP", primary_color(0x00FF_8A1A), true, out.vwap),
                plot(&format!("VWAP +{s1:.1}σ"), 0x0038_BDF8, true, out.upper_1),
                plot(&format!("VWAP -{s1:.1}σ"), 0x0038_BDF8, true, out.lower_1),
                plot(&format!("VWAP +{s2:.1}σ"), 0x00A7_8BFA, true, out.upper_2),
                plot(&format!("VWAP -{s2:.1}σ"), 0x00A7_8BFA, true, out.lower_2),
            ]
        }
        "obv" => vec![plot("OBV", primary_color(0x0038_BDF8), false, obv(&bars))],
        "cvd" => vec![plot("CVD", primary_color(0x0034_D399), false, cvd(&bars))],
        "mfi-14" | "mfi" => vec![plot(
            &format!("MFI {period}"),
            primary_color(0x00A8_55F7),
            false,
            mfi(&bars, period),
        )],

        // Structure / LuxAlgo SMC
        "smc-swings" => {
            let (hi, lo) = smc_swings(&bars, period);
            vec![
                plot("Swing High", primary_color(0x0022_AB94), true, hi),
                plot("Swing Low", 0x00F9_5F6B, true, lo),
            ]
        }
        "smc-fvg" => {
            let (bull, bear) = smc_fvg(&bars);
            vec![
                plot("Bullish FVG", primary_color(0x0034_D399), true, bull),
                plot("Bearish FVG", 0x00FB_7185, true, bear),
            ]
        }
        "smc-ob" => {
            let (bull, bear) = smc_ob(&bars, period);
            vec![
                plot("Bullish OB", primary_color(0x0022_AB94), true, bull),
                plot("Bearish OB", 0x00F9_5F6B, true, bear),
            ]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use galer_types::{InstrumentId, Timeframe};

    fn synthetic_market_series(count: usize) -> BarSeries {
        let mut s = BarSeries::new(InstrumentId::new("BINANCE:BTCUSDT").unwrap(), Timeframe::M15);
        let mut prev_close = 100.0_f64;
        for i in 0..count {
            let t = (i as i64) * 900_000;
            // Strong multi-cycle waves with occasional impulse candles & gaps so
            // Supertrend flips, FVGs, Order Blocks, and all 200-bar MAs populate richly.
            let wave1 = ((i as f64) * 0.11).sin() * 14.0;
            let wave2 = ((i as f64) * 0.37).cos() * 4.5;
            let impulse = match i % 23 {
                5 => 4.2,
                6 => 3.8,
                15 => -4.5,
                16 => -3.9,
                _ => 0.0,
            };
            let close = (100.0 + (i as f64) * 0.12 + wave1 + wave2 + impulse).max(10.0);
            let open = if i % 23 == 6 || i % 23 == 16 {
                // Create clean directional gap impulse bars
                prev_close + (close - prev_close) * 0.25
            } else {
                prev_close
            };
            let high = open.max(close) + 0.6;
            let low = (open.min(close) - 0.6).max(1.0);
            let volume = 500.0 + ((i % 17) as f64) * 75.0 + (close - open).abs() * 120.0;
            s.push(Bar::new(t, open, high, low, close, volume).unwrap())
                .unwrap();
            prev_close = close;
        }
        s
    }

    #[test]
    fn computes_ema_and_rsi_cleanly() {
        let mut s = BarSeries::new(InstrumentId::new("BINANCE:BTCUSDT").unwrap(), Timeframe::M15);
        for i in 0..80_i64 {
            let c = 100.0 + (i as f64) * 0.5 + ((i as f64) * 0.4).sin() * 3.0;
            s.push(Bar::new(i * 60_000, c - 0.5, c + 1.0, c - 1.0, c, 10.0).unwrap())
                .unwrap();
        }
        let ema_plots = evaluate_slug(&s, "ema-20");
        assert_eq!(ema_plots.len(), 1);
        assert!(ema_plots.first().unwrap().values.last().unwrap().is_some());

        let rsi_plots = evaluate_slug(&s, "rsi-14");
        let last_rsi = rsi_plots.first().unwrap().values.last().unwrap().unwrap();
        assert!((0.0..=100.0).contains(&last_rsi));
    }

    #[test]
    fn all_catalog_indicators_produce_valid_finite_values() {
        let catalog = library_catalog();
        assert!(
            catalog.len() >= 26,
            "expected at least 26 indicators in catalog, found {}",
            catalog.len()
        );
        assert_eq!(catalog.len(), 29);

        let series = synthetic_market_series(260);
        for meta in &catalog {
            let plots = evaluate_slug(&series, &meta.slug);
            assert!(
                !plots.is_empty(),
                "indicator {} returned no plots",
                meta.slug
            );
            let mut total_some = 0_usize;
            for p in &plots {
                assert_eq!(
                    p.values.len(),
                    260,
                    "plot {} in {} had mismatched length",
                    p.name,
                    meta.slug
                );
                assert_eq!(
                    p.overlay, meta.overlay,
                    "plot {} overlay mismatch in {}",
                    p.name, meta.slug
                );
                for v in p.values.iter().flatten() {
                    assert!(
                        v.is_finite(),
                        "non-finite value in {} ({})",
                        meta.slug,
                        p.name
                    );
                    total_some += 1;
                }
            }
            assert!(
                total_some > 0,
                "indicator {} produced zero non-None values",
                meta.slug
            );
        }
    }

    #[test]
    fn bounded_oscillators_and_channels_respect_invariants() {
        let series = synthetic_market_series(260);
        let bars: Vec<Bar> = series.iter().collect();

        // Stoch RSI bounded 0..=100
        let (sk, sd) = stoch_rsi(&bars, 14, 14, 3, 3);
        assert!(sk.iter().flatten().count() > 200);
        for v in sk.iter().flatten().chain(sd.iter().flatten()) {
            assert!((0.0..=100.0).contains(v), "stoch rsi out of bounds: {v}");
        }

        // MFI bounded 0..=100
        let mfi_vals = mfi(&bars, 14);
        assert!(mfi_vals.iter().flatten().count() > 200);
        for v in mfi_vals.iter().flatten() {
            assert!((0.0..=100.0).contains(v), "mfi out of bounds: {v}");
        }

        // ADX / +DI / -DI non-negative and <= 100
        let (adx_l, pdi, mdi) = adx(&bars, 14);
        assert!(adx_l.iter().flatten().count() > 200);
        for v in adx_l
            .iter()
            .flatten()
            .chain(pdi.iter().flatten())
            .chain(mdi.iter().flatten())
        {
            assert!((0.0..=100.0001).contains(v), "adx/di out of bounds: {v}");
        }

        // Keltner & Donchian upper >= mid >= lower
        let (ku, kb, kl) = keltner(&bars, 20, 10, 2.0);
        for ((u, b), l) in ku.iter().zip(kb.iter()).zip(kl.iter()) {
            if let (Some(uv), Some(bv), Some(lv)) = (*u, *b, *l) {
                assert!(uv >= bv && bv >= lv);
            }
        }
        let (du, dm, dl) = donchian(&bars, 20);
        for ((u, m), l) in du.iter().zip(dm.iter()).zip(dl.iter()) {
            if let (Some(uv), Some(mv), Some(lv)) = (*u, *m, *l) {
                assert!(uv >= mv && mv >= lv);
            }
        }

        // Supertrend switches between bullish (-1) and bearish (1) on oscillating series
        let (_, dirs) = supertrend(&bars, 10, 3.0);
        assert!(dirs.contains(&Some(-1)));
        assert!(dirs.contains(&Some(1)));

        // SMC FVG & OB both detect bullish and bearish zones
        let (bfvg, rfvg) = smc_fvg(&bars);
        assert!(bfvg.iter().flatten().count() > 0);
        assert!(rfvg.iter().flatten().count() > 0);

        let (bob, rob) = smc_ob(&bars, 14);
        assert!(bob.iter().flatten().count() > 0);
        assert!(rob.iter().flatten().count() > 0);
    }

    #[test]
    fn value_slice_math_primitives_are_accurate() {
        let data = vec![Some(10.0), Some(20.0), Some(30.0), Some(40.0), Some(50.0)];

        let s = sma_values(&data, 3);
        assert_eq!(s.first().copied(), Some(None));
        assert_eq!(s.get(1).copied(), Some(None));
        assert!((s.get(2).and_then(|v| *v).unwrap() - 20.0).abs() < 1e-9);
        assert!((s.get(4).and_then(|v| *v).unwrap() - 40.0).abs() < 1e-9);

        // WMA(3) on [10, 20, 30] = (1*10 + 2*20 + 3*30) / 6 = 140 / 6
        let w = wma_values(&data, 3);
        assert!((w.get(2).and_then(|v| *v).unwrap() - (140.0 / 6.0)).abs() < 1e-9);

        // Highest / Lowest(3)
        let hi = highest_values(&data, 3);
        let lo = lowest_values(&data, 3);
        assert_eq!(hi.get(2).copied(), Some(Some(30.0)));
        assert_eq!(lo.get(2).copied(), Some(Some(10.0)));
        assert_eq!(hi.get(4).copied(), Some(Some(50.0)));
        assert_eq!(lo.get(4).copied(), Some(Some(30.0)));

        // RMA(3) seeds with SMA(3) = 20.0, then (20*2 + 40)/3 = 80/3
        let r = rma_values(&data, 3);
        assert!((r.get(2).and_then(|v| *v).unwrap() - 20.0).abs() < 1e-9);
        assert!((r.get(3).and_then(|v| *v).unwrap() - (80.0 / 3.0)).abs() < 1e-9);

        // Bollinger basis matches SMA
        let (basis, upper, lower) = bollinger_values(&data, 3, 2.0);
        assert!((basis.get(2).and_then(|v| *v).unwrap() - 20.0).abs() < 1e-9);
        assert!(upper.get(2).and_then(|v| *v).unwrap() > 20.0);
        assert!(lower.get(2).and_then(|v| *v).unwrap() < 20.0);

        // VWAP values
        let vols = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        let vw = vwap_values(&data, &vols);
        // bar 1: (10*1 + 20*2) / 3 = 50/3
        assert!((vw.get(1).and_then(|v| *v).unwrap() - (50.0 / 3.0)).abs() < 1e-9);
    }

    #[test]
    fn parameterized_indicators_respect_period_source_std_dev_and_color() {
        let series = synthetic_market_series(120);

        // Custom EMA period + HL2 source + color override
        let custom_ema = IndicatorParams {
            period: 13,
            source: PriceSource::Hl2,
            color_hex: Some(0x00AA_BBCC),
            line_width: 2.25,
            ..IndicatorParams::for_slug("ema-20")
        };
        let ema_default = evaluate_slug(&series, "ema-20");
        let ema_custom = evaluate_with_params(&series, "ema-20", &custom_ema);
        assert_eq!(ema_custom.len(), 1);
        assert_eq!(ema_custom.first().unwrap().name, "EMA 13");
        assert_eq!(ema_custom.first().unwrap().color_hex, 0x00AA_BBCC);
        assert_ne!(
            ema_default.first().unwrap().values.last(),
            ema_custom.first().unwrap().values.last()
        );

        // Custom Bollinger Bands width (3.0σ vs 2.0σ)
        let bb_wide = IndicatorParams {
            period: 15,
            std_dev: 3.0,
            ..IndicatorParams::for_slug("bb-20")
        };
        let bb_def = evaluate_slug(&series, "bb-20");
        let bb_custom = evaluate_with_params(&series, "bb-20", &bb_wide);
        assert_eq!(bb_custom.len(), 3);
        let def_spread = bb_def.first().unwrap().values.last().unwrap().unwrap()
            - bb_def.get(2).unwrap().values.last().unwrap().unwrap();
        let wide_spread = bb_custom.first().unwrap().values.last().unwrap().unwrap()
            - bb_custom.get(2).unwrap().values.last().unwrap().unwrap();
        assert!(wide_spread > def_spread * 1.15);

        // Custom MACD fast/slow/signal periods
        let macd_fast = IndicatorParams {
            fast_period: 5,
            slow_period: 13,
            signal_period: 4,
            ..IndicatorParams::for_slug("macd")
        };
        let m_def = evaluate_slug(&series, "macd");
        let m_fast = evaluate_with_params(&series, "macd", &macd_fast);
        assert_eq!(m_fast.len(), 3);
        assert_ne!(
            m_def.first().unwrap().values.last(),
            m_fast.first().unwrap().values.last()
        );

        // Custom RSI period + HLC3 source
        let rsi_7 = IndicatorParams {
            period: 7,
            source: PriceSource::Hlc3,
            ..IndicatorParams::for_slug("rsi-14")
        };
        let r_custom = evaluate_with_params(&series, "rsi-14", &rsi_7);
        assert_eq!(r_custom.first().unwrap().name, "RSI 7");
        assert!(r_custom.first().unwrap().values.get(7).unwrap().is_some());
    }

    #[test]
    fn ichimoku_chikou_pivots_and_vwap_bands_respect_invariants() {
        let series = synthetic_market_series(260);
        let bars: Vec<Bar> = series.iter().collect();

        // Ichimoku full includes Chikou Span shifted back by 26 bars
        let ichi = evaluate_slug(&series, "ichimoku");
        assert_eq!(ichi.len(), 5);
        assert_eq!(ichi.get(4).unwrap().name, "Chikou Span");
        assert_eq!(
            ichi.get(4).unwrap().values.first().copied().flatten(),
            bars.get(26).map(|b| b.close)
        );
        assert!(ichi.get(4).unwrap().values.last().copied().flatten().is_none());

        // Pivot Points Standard strictly ordered R3 >= R2 >= R1 >= P >= S1 >= S2 >= S3
        let piv = pivot_points_standard(&bars, 1);
        let mut checked = 0_usize;
        for i in 0..bars.len() {
            if let (
                Some(p),
                Some(r1),
                Some(r2),
                Some(r3),
                Some(s1),
                Some(s2),
                Some(s3),
            ) = (
                piv.p.get(i).and_then(|v| *v),
                piv.r1.get(i).and_then(|v| *v),
                piv.r2.get(i).and_then(|v| *v),
                piv.r3.get(i).and_then(|v| *v),
                piv.s1.get(i).and_then(|v| *v),
                piv.s2.get(i).and_then(|v| *v),
                piv.s3.get(i).and_then(|v| *v),
            ) {
                assert!(r3 >= r2 && r2 >= r1 && r1 >= p && p >= s1 && s1 >= s2 && s2 >= s3);
                checked += 1;
            }
        }
        assert!(checked > 100);
        assert_eq!(evaluate_slug(&series, "pivots").len(), 7);

        // VWAP ±1σ/±2σ Bands strictly ordered +2σ >= +1σ >= VWAP >= -1σ >= -2σ
        let vb = evaluate_slug(&series, "vwap-bands");
        assert_eq!(vb.len(), 5);
        for i in 0..bars.len() {
            let v = vb.first().unwrap().values.get(i).and_then(|x| *x).unwrap();
            let u1 = vb.get(1).unwrap().values.get(i).and_then(|x| *x).unwrap();
            let l1 = vb.get(2).unwrap().values.get(i).and_then(|x| *x).unwrap();
            let u2 = vb.get(3).unwrap().values.get(i).and_then(|x| *x).unwrap();
            let l2 = vb.get(4).unwrap().values.get(i).and_then(|x| *x).unwrap();
            assert!(u2 >= u1 - 1e-9 && u1 >= v - 1e-9 && v >= l1 - 1e-9 && l1 >= l2 - 1e-9);
        }
    }
}
