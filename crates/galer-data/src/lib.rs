pub mod markets;
pub mod stream;
pub mod ticker_hub;
pub mod updater;
pub mod yahoo_ws;
pub use markets::{
    LiveEconomicEvent, LiveFundamentals, LiveMacroSnapshot, LiveMultiQuote, LiveNewsItem,
    LiveSymbolMatch, MacroQuotePoint, WebFetchResult, WebSearchHit,
    classify_instrument_asset_class, extract_readable_text_from_html, fetch_live_economic_calendar,
    fetch_live_fundamentals, fetch_live_macro_snapshot, fetch_live_market_news,
    fetch_live_multi_market_quotes, search_live_symbols, search_live_symbols_filtered,
    web_fetch_url, web_search_live,
};
pub use stream::{
    CoalescedStreamBatch, LiveStreamEvent, LiveStreamHandle, LiveStreamQuote, LiveStreamStats,
    LocalBookState, MarketSession, StreamEvent, StreamVenue, TradeBatchSummary,
    coinbase_product_id, is_binance_perp_instrument, parse_bybit_stream_message,
    parse_coinbase_stream_message, parse_kraken_v2_stream_message, parse_okx_stream_message,
    start_live_ws_stream, start_multi_venue_ws_stream, start_venue_ws_stream,
};
pub use ticker_hub::{
    LiveTickerQuote, MarketTickerHub, TickerHubStats, parse_binance_mini_ticker_arr,
    yahoo_pricing_to_ticker_quotes,
};
pub use updater::{
    AvailableRelease, DEFAULT_RELEASE_REPO, Sha256Hasher, UpdateStatus, check_github_release,
    default_updates_dir, download_and_verify_update, is_version_newer, launch_macos_update,
    launch_update_installer, launch_windows_installer, parse_github_release_json,
    parse_github_release_json_for_target, parse_sha256sums, sha256_file_hex, sha256_hex,
};
pub use yahoo_ws::{
    YAHOO_WS_URLS, YahooPricingData, YahooWsHandle, decode_base64, decode_yahoo_pricing_protobuf,
    decode_yahoo_ws_message, from_yahoo_ws_ticker, start_yahoo_ws, to_yahoo_ws_ticker,
};

use galer_liquidity::{LiquidityAggregator, PriceLevel, VenueBook};
use galer_series::BarSeries;
use galer_types::{
    AssetClass, Bar, GalerError, GalerResult, InstrumentId, QuoteTick, SymbolInfo, Timeframe,
    VenueId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Single live public trade tick streamed or fetched from an exchange venue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveTradeTick {
    pub id: String,
    pub price: f64,
    pub quantity: f64,
    pub is_buyer_maker: bool,
    pub timestamp_ms: i64,
    pub venue: String,
}

/// Aggregated live market data snapshot across klines, multi-venue L2 books, trades, and NBBO quote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveVenueFeedSnapshot {
    pub instrument: InstrumentId,
    pub timeframe: Timeframe,
    pub series: Option<BarSeries>,
    pub books: Vec<VenueBook>,
    pub trades: Vec<LiveTradeTick>,
    pub quote: Option<QuoteTick>,
    pub source_label: String,
    pub live: bool,
}

/// Built-in symbol directory covering Crypto, Stocks, Forex, ETFs, and Commodities.
pub fn default_symbol_directory() -> GalerResult<Vec<SymbolInfo>> {
    let raw = [
        // Core 11 seeded entries (order & identifiers preserved for backwards compatibility)
        ("BINANCE:BTCUSDT", "BTCUSDT", "Bitcoin / Tether", AssetClass::Crypto, "binance", 94_850.0),
        ("BINANCE:ETHUSDT", "ETHUSDT", "Ethereum / Tether", AssetClass::Crypto, "binance", 3_420.0),
        ("BINANCE:SOLUSDT", "SOLUSDT", "Solana / Tether", AssetClass::Crypto, "binance", 218.5),
        ("NASDAQ:NVDA", "NVDA", "NVIDIA Corporation", AssetClass::Stocks, "nasdaq", 142.8),
        ("NASDAQ:AAPL", "AAPL", "Apple Inc.", AssetClass::Stocks, "nasdaq", 248.3),
        ("NASDAQ:MSFT", "MSFT", "Microsoft Corporation", AssetClass::Stocks, "nasdaq", 446.1),
        ("NYSE:SPY", "SPY", "SPDR S&P 500 ETF Trust", AssetClass::Etfs, "nyse", 604.5),
        ("NASDAQ:QQQ", "QQQ", "Invesco QQQ Trust", AssetClass::Etfs, "nasdaq", 528.2),
        ("FX:EURUSD", "EURUSD", "Euro / US Dollar", AssetClass::Forex, "lmax", 1.0542),
        ("FX:USDJPY", "USDJPY", "US Dollar / Japanese Yen", AssetClass::Forex, "lmax", 153.45),
        ("COMMODITY:XAUUSD", "XAUUSD", "Gold Spot / USD", AssetClass::Commodities, "cme", 2_665.0),
        // Expanded Vela multi-venue Crypto & majors
        ("COINBASE:BTCUSD", "BTCUSD", "Bitcoin / US Dollar", AssetClass::Crypto, "coinbase", 94_880.0),
        ("OKX:BTCUSDT", "BTCUSDT", "Bitcoin / Tether (OKX)", AssetClass::Crypto, "okx", 94_840.0),
        ("KRAKEN:BTCUSD", "BTCUSD", "Bitcoin / US Dollar (Kraken)", AssetClass::Crypto, "kraken", 94_865.0),
        ("BYBIT:BTCUSDT", "BTCUSDT", "Bitcoin / Tether (Bybit)", AssetClass::Crypto, "bybit", 94_855.0),
        ("BINANCE:XRPUSDT", "XRPUSDT", "XRP / Tether", AssetClass::Crypto, "binance", 2.42),
        ("BINANCE:BNBUSDT", "BNBUSDT", "BNB / Tether", AssetClass::Crypto, "binance", 718.5),
        ("BINANCE:DOGEUSDT", "DOGEUSDT", "Dogecoin / Tether", AssetClass::Crypto, "binance", 0.395),
        ("BINANCE:PEPEUSDT", "PEPEUSDT", "Pepe / Tether", AssetClass::Crypto, "binance", 0.0225),
        ("BINANCE:AVAXUSDT", "AVAXUSDT", "Avalanche / Tether", AssetClass::Crypto, "binance", 48.2),
        // Expanded US Stocks
        ("NASDAQ:TSLA", "TSLA", "Tesla, Inc.", AssetClass::Stocks, "nasdaq", 436.2),
        ("NASDAQ:META", "META", "Meta Platforms, Inc.", AssetClass::Stocks, "nasdaq", 619.8),
        ("NASDAQ:AMZN", "AMZN", "Amazon.com, Inc.", AssetClass::Stocks, "nasdaq", 227.4),
        // Expanded ETFs, Forex, and Commodities
        ("NYSE:IWM", "IWM", "iShares Russell 2000 ETF", AssetClass::Etfs, "nyse", 234.6),
        ("FX:GBPUSD", "GBPUSD", "British Pound / US Dollar", AssetClass::Forex, "lmax", 1.2685),
        ("COMMODITY:USOIL", "USOIL", "WTI Crude Oil / USD", AssetClass::Commodities, "cme", 70.45),
        ("COMMODITY:XAGUSD", "XAGUSD", "Silver Spot / USD", AssetClass::Commodities, "cme", 30.85),
    ];
    let mut out = Vec::with_capacity(raw.len());
    for (id, ticker, name, class, venue, base_price) in raw {
        out.push(SymbolInfo {
            id: InstrumentId::new(id)?,
            ticker: ticker.to_owned(),
            name: name.to_owned(),
            asset_class: class,
            venue: VenueId::new(venue)?,
            base_price,
        });
    }
    Ok(out)
}

/// Searches the built-in symbol directory by ticker, exchange, or description.
pub fn search_symbols(query: &str, class_filter: Option<AssetClass>) -> GalerResult<Vec<SymbolInfo>> {
    let q = query.trim().to_lowercase();
    let dir = default_symbol_directory()?;
    Ok(dir
        .into_iter()
        .filter(|s| class_filter.is_none_or(|c| c == s.asset_class))
        .filter(|s| {
            q.is_empty()
                || s.id.as_str().to_lowercase().contains(&q)
                || s.ticker.to_lowercase().contains(&q)
                || s.name.to_lowercase().contains(&q)
        })
        .collect())
}

fn base_price_for(instrument: &InstrumentId) -> f64 {
    if let Ok(dir) = default_symbol_directory()
        && let Some(found) = dir.iter().find(|s| s.id == *instrument) {
            return found.base_price;
        }
    let mut hash = 2_166_136_261_u64;
    for b in instrument.as_str().bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(16_777_619);
    }
    50.0 + ((hash % 950) as f64)
}

/// Deterministic, realistic multi-regime OHLCV generator for offline & test parity.
pub fn generate_deterministic_series(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    bar_count: usize,
    end_time_ms: i64,
) -> GalerResult<BarSeries> {
    let count = bar_count.clamp(10, 5_000);
    let step_ms = i64::from(timeframe.seconds).saturating_mul(1_000);
    // Align candle open times to exact timeframe boundaries (:00, :15, :30, :45, 00:00)
    // matching real exchanges and TradingView Lightweight Charts time-scale marks.
    let aligned_end_ms = end_time_ms - end_time_ms.rem_euclid(step_ms.max(1));
    let start_ms = aligned_end_ms.saturating_sub(step_ms.saturating_mul(count.saturating_sub(1) as i64));

    let base = base_price_for(instrument);
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    for b in instrument.as_str().bytes() {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(u64::from(b));
    }
    seed ^= u64::from(timeframe.seconds);

    let mut next_unit = || -> f64 {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let bits = (seed >> 11) as f64;
        bits / ((1_u64 << 53) as f64)
    };

    let vol_scale = (f64::from(timeframe.seconds) / 900.0).sqrt().clamp(0.25, 4.0);
    let mut price = base * 0.94;
    let mut series = BarSeries::new(instrument.clone(), timeframe);

    for i in 0..count {
        let t = start_ms.saturating_add(step_ms.saturating_mul(i as i64));
        let regime_wave = ((i as f64) * 0.055).sin() * 0.0022 * vol_scale;
        let noise = (next_unit() - 0.485) * 0.0085 * vol_scale;
        let open = price;
        let close = (open * (1.0 + regime_wave + noise)).max(base * 0.15);
        let wick_up = open.max(close) * (next_unit() * 0.004 * vol_scale);
        let wick_dn = open.min(close) * (next_unit() * 0.004 * vol_scale);
        let high = open.max(close) + wick_up;
        let low = (open.min(close) - wick_dn).max(base * 0.05);
        let volume = (120.0 + next_unit() * 1_450.0) * (1.0 + (close - open).abs() / open * 80.0);
        series.push(Bar::new(t, open, high, low, close, volume)?)?;
        price = close;
    }
    Ok(series)
}

/// Seeds realistic multi-venue L2 orderbooks across 4 global crypto liquidity venues.
/// TradFi instruments (stocks, ETFs, FX, commodities) are skipped so fake crypto L2 depth
/// is never injected onto equity/FX/commodity symbols.
pub fn seed_multi_venue_liquidity(
    aggregator: &mut LiquidityAggregator,
    instrument: &InstrumentId,
    mid_price: f64,
    timestamp_ms: i64,
) -> GalerResult<()> {
    if !is_crypto_instrument(instrument) {
        return Ok(());
    }
    let (_, quote) = crypto_base_quote(instrument);
    let venues = [
        ("binance", 2.0_f64, 10.0_f64, 11_u32, -0.00012_f64, 1.35_f64),
        ("coinbase", 40.0_f64, 60.0_f64, 18_u32, 0.00008_f64, 0.95_f64),
        ("kraken", 16.0_f64, 26.0_f64, 24_u32, 0.00018_f64, 0.75_f64),
        ("okx", 2.0_f64, 8.0_f64, 15_u32, -0.00005_f64, 1.15_f64),
    ];

    for (v_name, maker_bps, taker_bps, latency_ms, skew, depth_mult) in venues {
        let venue = VenueId::new(v_name)?;
        let v_mid = mid_price * (1.0 + skew);
        let mut bids = Vec::with_capacity(12);
        let mut asks = Vec::with_capacity(12);
        for level in 1..=12_u32 {
            let step = f64::from(level) * 0.00025;
            let bid_px = v_mid * (1.0 - step);
            let ask_px = v_mid * (1.0 + step);
            let qty = (0.45 + f64::from(level) * 0.35)
                * depth_mult
                * (50_000.0 / mid_price.max(1.0)).clamp(0.1, 500.0);
            bids.push(PriceLevel::new(bid_px, qty)?);
            asks.push(PriceLevel::new(ask_px, qty * 0.96)?);
        }
        aggregator.upsert_book(
            VenueBook::new(
                venue,
                instrument.clone(),
                bids,
                asks,
                taker_bps,
                latency_ms,
                timestamp_ms,
            )?
            .with_maker_taker_fees(maker_bps, taker_bps)
            .with_quote_currency(quote.clone()),
        );
    }
    Ok(())
}

/// Builds a watchlist quote snapshot from a series.
pub fn quote_from_series(series: &BarSeries) -> Option<QuoteTick> {
    let last = series.last()?;
    let first = series.get(0)?;
    let change_pct = if first.open > 0.0 {
        ((last.close - first.open) / first.open) * 100.0
    } else {
        0.0
    };
    let spread = last.close * 0.0002;
    let vol_24h: f64 = series.iter().map(|b| b.volume).sum();
    Some(QuoteTick {
        id: series.instrument.clone(),
        last: last.close,
        bid: last.close - spread * 0.5,
        ask: last.close + spread * 0.5,
        change_pct,
        volume_24h: vol_24h,
        timestamp_ms: last.time_ms,
    })
}

pub(crate) fn http_agent(timeout_secs: u64) -> ureq::Agent {
    let connect_dur = Duration::from_secs(timeout_secs.clamp(1, 3));
    let read_dur = Duration::from_secs(timeout_secs.max(1));
    ureq::AgentBuilder::new()
        .timeout_connect(connect_dur)
        .timeout_read(read_dur)
        .user_agent("Mozilla/5.0 (compatible; GALER/0.1.6)")
        .build()
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn elapsed_ms_u32(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX)
}

pub(crate) fn json_f64(val: &Value) -> Option<f64> {
    if let Some(n) = val.as_f64() {
        return n.is_finite().then_some(n);
    }
    val.as_str()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite())
}

pub(crate) fn json_i64(val: &Value) -> Option<i64> {
    if let Some(n) = val.as_i64() {
        return Some(n);
    }
    if let Some(n) = val.as_u64() {
        return i64::try_from(n).ok();
    }
    val.as_str().and_then(|s| s.trim().parse::<i64>().ok())
}

pub(crate) fn percent_encode_query_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().saturating_mul(2));
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            let hi = byte >> 4;
            let lo = byte & 0x0F;
            let to_hex = |n: u8| -> char {
                if n < 10 {
                    char::from(b'0' + n)
                } else {
                    char::from(b'A' + (n - 10))
                }
            };
            out.push(to_hex(hi));
            out.push(to_hex(lo));
        }
    }
    out
}

/// Returns `true` when `instrument` is a cryptocurrency pair (as opposed to TradFi equities,
/// ETFs, indices, FX, commodities, or bonds).
pub fn is_crypto_instrument(instrument: &InstrumentId) -> bool {
    let exchange = instrument.exchange_part().unwrap_or("");
    let symbol = instrument.symbol_part();

    if matches!(
        exchange,
        "BINANCE"
            | "BINANCE_PERP"
            | "BINANCE-PERP"
            | "BINANCEF"
            | "BINANCE_FUTURES"
            | "BINANCE.US"
            | "COINBASE"
            | "OKX"
            | "KRAKEN"
            | "BYBIT"
            | "HYPERLIQUID"
    ) {
        return true;
    }

    if matches!(
        exchange,
        "FX" | "FOREX"
            | "LMAX"
            | "OANDA"
            | "COMMODITY"
            | "COMMODITIES"
            | "CME"
            | "COMEX"
            | "NYMEX"
            | "CBOT"
            | "NASDAQ"
            | "NYSE"
            | "AMEX"
            | "ARCA"
            | "BATS"
            | "EDGX"
            | "IDX"
            | "TSE"
            | "LSE"
            | "TSX"
            | "HKEX"
            | "XETR"
            | "ASX"
            | "NSE"
            | "INDEX"
            | "INDICES"
            | "SP"
            | "TVC"
            | "BOND"
            | "BONDS"
            | "RATES"
            | "TREASURY"
            | "US"
            | "ECONOMICS"
            | "FRED"
    ) {
        return false;
    }

    if symbol == "CRYPTO" {
        return true;
    }
    if is_asset_class_tag(symbol) {
        return false;
    }
    if matches!(
        symbol,
        "EURUSD"
            | "GBPUSD"
            | "USDJPY"
            | "AUDUSD"
            | "USDCAD"
            | "USDCHF"
            | "NZDUSD"
            | "EURJPY"
            | "GBPJPY"
            | "USDIDR"
            | "EURGBP"
            | "XAUUSD"
            | "XAGUSD"
            | "WTI"
            | "USOIL"
            | "BRENT"
            | "UKOIL"
            | "NATGAS"
            | "COPPER"
            | "SPX"
            | "NDX"
            | "DJI"
            | "VIX"
            | "DXY"
            | "RUT"
            | "FTSE"
            | "N225"
            | "HSI"
            | "US10Y"
            | "US30Y"
            | "US02Y"
            | "US13W"
    ) {
        return false;
    }

    symbol.ends_with("USDT")
        || symbol.ends_with("USDT.P")
        || symbol.ends_with("USD")
        || symbol.ends_with("USDC")
        || symbol.ends_with("PERP")
}

/// Extracts `(base, quote)` for a crypto instrument while strictly preserving fiat `"USD"`,
/// `"USDT"`, and `"USDC"` as distinct quote currencies.
pub(crate) fn crypto_base_quote(instrument: &InstrumentId) -> (String, String) {
    let raw_sym = if is_asset_class_tag(instrument.symbol_part()) {
        instrument.exchange_part().unwrap_or("BTCUSDT")
    } else {
        instrument.symbol_part()
    };
    let upper = raw_sym.trim().to_uppercase();
    let without_dot_p = upper.strip_suffix(".P").unwrap_or(&upper);
    let cleaned = without_dot_p.replace(['-', '/', '_'], "");
    let cleaned = cleaned.strip_suffix("PERP").unwrap_or(&cleaned).to_owned();

    let (raw_base, quote) = if let Some(base) = cleaned.strip_suffix("USDT")
        && !base.is_empty()
    {
        (base.to_owned(), "USDT".to_owned())
    } else if let Some(base) = cleaned.strip_suffix("USDC")
        && !base.is_empty()
    {
        (base.to_owned(), "USDC".to_owned())
    } else if let Some(base) = cleaned.strip_suffix("BUSD")
        && !base.is_empty()
    {
        (base.to_owned(), "USDT".to_owned())
    } else if let Some(base) = cleaned.strip_suffix("USD")
        && !base.is_empty()
    {
        (base.to_owned(), "USD".to_owned())
    } else if cleaned.is_empty() {
        ("BTC".to_owned(), "USDT".to_owned())
    } else {
        (cleaned, "USDT".to_owned())
    };

    let base = if raw_base == "XBT" {
        "BTC".to_owned()
    } else {
        raw_base
    };
    (base, quote)
}

/// Maps a crypto instrument to Coinbase Exchange's product ID while strictly preserving its
/// exact quote currency (`BTC-USD` for fiat USD, `BTC-USDT` for USDT, `BTC-USDC` for USDC).
pub fn normalize_coinbase_product_id(instrument: &InstrumentId) -> String {
    let (base, quote) = crypto_base_quote(instrument);
    format!("{base}-{quote}")
}

/// Returns the canonical quote currency for a crypto instrument (`"USDT"`, `"USDC"`, or `"USD"`).
pub fn instrument_quote_currency(instrument: &InstrumentId) -> String {
    crypto_base_quote(instrument).1
}

/// Maps a crypto instrument to a Binance spot symbol (Binance global lists `USDT`/`USDC`,
/// so fiat `USD` symbols fall back to `USDT` only for kline/24h ticker proxy endpoints, NEVER
/// for mixing fiat `USD` and `USDT` L2 order books).
pub(crate) fn normalize_binance_symbol(instrument: &InstrumentId) -> String {
    let (base, quote) = crypto_base_quote(instrument);
    let binance_quote = if quote == "USD" { "USDT" } else { quote.as_str() };
    format!("{base}{binance_quote}")
}

pub(crate) fn normalize_okx_inst_id(instrument: &InstrumentId) -> String {
    let (base, quote) = crypto_base_quote(instrument);
    let okx_quote = if quote == "USD" { "USDT" } else { quote.as_str() };
    format!("{base}-{okx_quote}")
}

/// Maps a crypto instrument to Kraken's exact pair preserving the quote currency (`XBTUSDT` for
/// USDT-quoted instruments, `XBTUSDC` for USDC, and `XBTUSD` strictly for fiat USD instruments).
fn normalize_kraken_pair(instrument: &InstrumentId) -> String {
    let (base, quote) = crypto_base_quote(instrument);
    let kraken_base = match base.as_str() {
        "BTC" | "XBT" => "XBT",
        "DOGE" | "XDG" => "XDG",
        other => other,
    };
    format!("{kraken_base}{quote}")
}

fn kraken_result_quote_currency(pair_key: &str) -> Option<&'static str> {
    let upper = pair_key.trim().to_ascii_uppercase();
    if upper.ends_with("USDT") {
        Some("USDT")
    } else if upper.ends_with("USDC") {
        Some("USDC")
    } else if upper.ends_with("ZUSD") || upper.ends_with("USD") {
        Some("USD")
    } else {
        None
    }
}

/// Maps any GALER [`InstrumentId`] across Stocks, ETFs, Indices, Forex, Commodities, Bonds,
/// and international tickers (e.g. `BBRI.JK`, `7203.T`, `BRK.B`) to its Yahoo Finance symbol.
pub fn normalize_yahoo_symbol(instrument: &InstrumentId) -> String {
    let exchange = instrument.exchange_part().unwrap_or("");
    let raw_ticker = if is_asset_class_tag(instrument.symbol_part()) {
        exchange
    } else {
        instrument.symbol_part()
    };
    let ticker = raw_ticker.trim().to_uppercase();
    let fx_clean = ticker.replace(['/', '-'], "");

    if matches!(exchange, "FX" | "FOREX" | "LMAX" | "OANDA")
        && fx_clean.len() == 6
        && fx_clean.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return format!("{fx_clean}=X");
    }

    match ticker.as_str() {
        // Major Indices
        "SPX" | "GSPC" | "SP500" | "US500" => "^GSPC".to_owned(),
        "NDX" | "NAS100" | "US100" => "^NDX".to_owned(),
        "IXIC" | "COMP" => "^IXIC".to_owned(),
        "DJI" | "US30" | "DJIA" => "^DJI".to_owned(),
        "VIX" => "^VIX".to_owned(),
        "DXY" | "USDX" => "DX-Y.NYB".to_owned(),
        "RUT" | "US2000" => "^RUT".to_owned(),
        "FTSE" | "UK100" => "^FTSE".to_owned(),
        "N225" | "NI225" | "JP225" => "^N225".to_owned(),
        "HSI" | "HK50" => "^HSI".to_owned(),
        "DAX" | "GDAXI" | "DE40" => "^GDAXI".to_owned(),
        "CAC40" | "FCHI" => "^FCHI".to_owned(),
        "STOXX50E" | "EU50" => "^STOXX50E".to_owned(),
        "JKSE" | "IHSG" => "^JKSE".to_owned(),
        "KS11" | "KOSPI" => "^KS11".to_owned(),
        "AXJO" | "ASX200" => "^AXJO".to_owned(),
        "SENSEX" | "BSESN" => "^BSESN".to_owned(),
        "NIFTY" | "NSEI" => "^NSEI".to_owned(),
        // US Treasury Yields / Bonds
        "US10Y" | "TNX" => "^TNX".to_owned(),
        "US30Y" | "TYX" => "^TYX".to_owned(),
        "US05Y" | "US5Y" | "FVX" => "^FVX".to_owned(),
        "US13W" | "US3M" | "IRX" => "^IRX".to_owned(),
        "US02Y" | "US2Y" | "2YY" => "2YY=F".to_owned(),
        // Forex Majors & Crosses
        "EURUSD" | "GBPUSD" | "USDJPY" | "AUDUSD" | "USDCAD" | "USDCHF" | "NZDUSD"
        | "EURJPY" | "GBPJPY" | "USDIDR" | "EURGBP" | "AUDJPY" | "EURCHF" | "USDCNH"
        | "USDCNY" | "USDSGD" | "USDHKD" | "USDKRW" | "USDINR" | "USDMXN" | "USDBRL"
        | "USDTRY" | "USDZAR" => format!("{ticker}=X"),
        // Commodities
        "XAUUSD" | "GOLD" | "GC" => "GC=F".to_owned(),
        "XAGUSD" | "SILVER" | "SI" => "SI=F".to_owned(),
        "WTI" | "USOIL" | "CL" | "CRUDE" => "CL=F".to_owned(),
        "BRENT" | "UKOIL" | "BZ" => "BZ=F".to_owned(),
        "NATGAS" | "NG" => "NG=F".to_owned(),
        "COPPER" | "HG" | "XCUUSD" => "HG=F".to_owned(),
        "PLATINUM" | "XPTUSD" | "PL" => "PL=F".to_owned(),
        "PALLADIUM" | "XPDUSD" | "PA" => "PA=F".to_owned(),
        "CORN" | "ZC" => "ZC=F".to_owned(),
        "WHEAT" | "ZW" => "ZW=F".to_owned(),
        "SOYBEAN" | "ZS" => "ZS=F".to_owned(),
        "COFFEE" | "KC" => "KC=F".to_owned(),
        _ => {
            if matches!(exchange, "INDEX" | "INDICES") && !ticker.starts_with('^') {
                return format!("^{ticker}");
            }
            // Convert US share-class dot suffixes (e.g. BRK.B -> BRK-B, BF.A -> BF-A)
            // while preserving international exchange suffixes (e.g. BBRI.JK, 7203.T, VOD.L).
            if let Some((lhs, rhs)) = ticker.split_once('.')
                && matches!(rhs, "A" | "B" | "C")
                && lhs.bytes().all(|b| b.is_ascii_alphabetic())
                && matches!(exchange, "" | "NYSE" | "NASDAQ" | "AMEX" | "ARCA" | "BATS" | "EDGX")
            {
                return format!("{lhs}-{rhs}");
            }
            ticker
        }
    }
}

fn is_native_crypto_timeframe(timeframe: Timeframe) -> bool {
    matches!(
        timeframe.seconds,
        60 | 180
            | 300
            | 900
            | 1_800
            | 3_600
            | 7_200
            | 14_400
            | 21_600
            | 43_200
            | 86_400
            | 604_800
            | 2_592_000
    )
}

fn is_native_yahoo_timeframe(timeframe: Timeframe) -> bool {
    matches!(
        timeframe.seconds,
        60 | 300 | 900 | 1_800 | 3_600 | 86_400 | 604_800 | 2_592_000
    )
}

/// Selects the largest exact divisor base interval (`1W`, `1D`, `1h`, `15m`, `5m`, `1m`) required
/// to fetch and accurately resample `target` OHLCV bars. Native exchange intervals return
/// `(target, 1)` so zero unnecessary resampling occurs.
pub fn select_base_timeframe(target: Timeframe) -> (Timeframe, u32) {
    if is_native_crypto_timeframe(target) {
        return (target, 1);
    }
    const DIVISORS: [Timeframe; 6] = [
        Timeframe::W1,
        Timeframe::D1,
        Timeframe::H1,
        Timeframe::M15,
        Timeframe::M5,
        Timeframe::M1,
    ];
    for base in DIVISORS {
        if target.seconds > base.seconds && target.seconds.is_multiple_of(base.seconds) {
            return (base, target.seconds / base.seconds);
        }
    }
    (Timeframe::M1, 1)
}

fn select_yahoo_base_timeframe(target: Timeframe) -> (Timeframe, u32) {
    if is_native_yahoo_timeframe(target) {
        return (target, 1);
    }
    const DIVISORS: [Timeframe; 6] = [
        Timeframe::W1,
        Timeframe::D1,
        Timeframe::H1,
        Timeframe::M15,
        Timeframe::M5,
        Timeframe::M1,
    ];
    for base in DIVISORS {
        if target.seconds > base.seconds && target.seconds.is_multiple_of(base.seconds) {
            return (base, target.seconds / base.seconds);
        }
    }
    (Timeframe::M1, 1)
}

/// Resamples a finer OHLCV [`BarSeries`] into exact UTC-aligned candles for `target_timeframe`
/// (`open` = first open, `high` = max high, `low` = min low, `close` = last close, `volume` = sum).
pub fn resample_bar_series(
    series: &BarSeries,
    target_timeframe: Timeframe,
) -> GalerResult<BarSeries> {
    if series.timeframe == target_timeframe {
        return Ok(series.clone());
    }
    if series.is_empty() || target_timeframe.seconds <= series.timeframe.seconds {
        return BarSeries::from_bars(
            series.instrument.clone(),
            target_timeframe,
            series.iter().collect(),
        );
    }

    let bucket_ms = i64::from(target_timeframe.seconds)
        .saturating_mul(1_000)
        .max(1_000);
    let mut resampled: Vec<Bar> = Vec::new();
    let mut current: Option<(i64, f64, f64, f64, f64, f64)> = None;

    for bar in series.iter() {
        let bucket_start = bar.time_ms - bar.time_ms.rem_euclid(bucket_ms);
        match current {
            Some((cur_ts, open, high, low, _close, vol)) if cur_ts == bucket_start => {
                current = Some((
                    cur_ts,
                    open,
                    high.max(bar.high),
                    low.min(bar.low),
                    bar.close,
                    vol + bar.volume,
                ));
            }
            Some((cur_ts, open, high, low, close, vol)) => {
                resampled.push(Bar::new(cur_ts, open, high, low, close, vol)?);
                current = Some((
                    bucket_start,
                    bar.open,
                    bar.high,
                    bar.low,
                    bar.close,
                    bar.volume,
                ));
            }
            None => {
                current = Some((
                    bucket_start,
                    bar.open,
                    bar.high,
                    bar.low,
                    bar.close,
                    bar.volume,
                ));
            }
        }
    }
    if let Some((cur_ts, open, high, low, close, vol)) = current {
        resampled.push(Bar::new(cur_ts, open, high, low, close, vol)?);
    }

    BarSeries::from_bars(series.instrument.clone(), target_timeframe, resampled)
}

fn trim_series_tail(series: BarSeries, max_bars: usize) -> GalerResult<BarSeries> {
    let keep = max_bars.max(1);
    if series.len() <= keep {
        return Ok(series);
    }
    let skip = series.len().saturating_sub(keep);
    let trimmed: Vec<Bar> = series.iter().skip(skip).collect();
    BarSeries::from_bars(series.instrument.clone(), series.timeframe, trimmed)
}

pub(crate) fn binance_interval(timeframe: Timeframe) -> &'static str {
    let (base, _) = select_base_timeframe(timeframe);
    match base.seconds {
        0..=60 => "1m",
        180 => "3m",
        300 => "5m",
        900 => "15m",
        1_800 => "30m",
        3_600 => "1h",
        7_200 => "2h",
        14_400 => "4h",
        21_600 => "6h",
        43_200 => "12h",
        86_400 => "1d",
        604_800 => "1w",
        2_592_000 => "1M",
        _ => "1m",
    }
}

fn okx_interval(timeframe: Timeframe) -> &'static str {
    let (base, _) = select_base_timeframe(timeframe);
    match base.seconds {
        0..=60 => "1m",
        180 => "3m",
        300 => "5m",
        900 => "15m",
        1_800 => "30m",
        3_600 => "1H",
        7_200 => "2H",
        14_400 => "4H",
        21_600 => "6H",
        43_200 => "12H",
        86_400 => "1D",
        604_800 => "1W",
        2_592_000 => "1M",
        _ => "1m",
    }
}

fn bybit_interval(timeframe: Timeframe) -> &'static str {
    let (base, _) = select_base_timeframe(timeframe);
    match base.seconds {
        0..=60 => "1",
        180 => "3",
        300 => "5",
        900 => "15",
        1_800 => "30",
        3_600 => "60",
        7_200 => "120",
        14_400 => "240",
        21_600 => "360",
        43_200 => "720",
        86_400 => "D",
        604_800 => "W",
        2_592_000 => "M",
        _ => "1",
    }
}

fn yahoo_interval_and_range(base_tf: Timeframe, factor: u32) -> (&'static str, &'static str) {
    match base_tf.seconds {
        0..=60 => ("1m", if factor > 1 { "7d" } else { "5d" }),
        61..=300 => ("5m", if factor > 1 { "60d" } else { "1mo" }),
        301..=900 => ("15m", if factor > 1 { "60d" } else { "1mo" }),
        901..=1_800 => ("30m", "60d"),
        1_801..=3_600 => ("1h", if factor > 1 { "6mo" } else { "3mo" }),
        3_601..=86_400 => ("1d", if factor > 1 { "2y" } else { "1y" }),
        86_401..=604_800 => ("1wk", "5y"),
        _ => ("1mo", "10y"),
    }
}

fn parse_ohlcv_rows(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    rows: &[Value],
    reverse: bool,
    provider: &str,
) -> GalerResult<BarSeries> {
    let mut bars = Vec::with_capacity(rows.len());
    let iter: Box<dyn Iterator<Item = &Value>> = if reverse {
        Box::new(rows.iter().rev())
    } else {
        Box::new(rows.iter())
    };
    for row_val in iter {
        let Some(row) = row_val.as_array() else {
            continue;
        };
        let time_ms = row
            .first()
            .and_then(json_i64)
            .ok_or_else(|| GalerError::Network(format!("{provider}: missing kline timestamp")))?;
        let parse_field = |idx: usize| -> GalerResult<f64> {
            row.get(idx).and_then(json_f64).ok_or_else(|| {
                GalerError::Network(format!("{provider}: invalid kline field {idx}"))
            })
        };
        let open = parse_field(1)?;
        let high = parse_field(2)?;
        let low = parse_field(3)?;
        let close = parse_field(4)?;
        let volume = parse_field(5)?.max(0.0);
        let safe_high = high.max(low).max(open).max(close);
        let safe_low = low.min(high).min(open).min(close);
        bars.push(Bar::new(time_ms, open, safe_high, safe_low, close, volume)?);
    }
    if bars.is_empty() {
        return Err(GalerError::Network(format!(
            "{provider}: empty klines response"
        )));
    }
    bars.sort_by_key(|b| b.time_ms);
    BarSeries::from_bars(instrument.clone(), timeframe, bars)
}

fn parse_binance_klines_json(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    payload: &Value,
) -> GalerResult<BarSeries> {
    let rows = payload
        .as_array()
        .ok_or_else(|| GalerError::Network("binance klines payload is not an array".to_owned()))?;
    parse_ohlcv_rows(instrument, timeframe, rows, false, "binance")
}

fn parse_okx_candles_json(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    payload: &Value,
) -> GalerResult<BarSeries> {
    if let Some(code) = payload.get("code").and_then(Value::as_str)
        && code != "0"
    {
        let msg = payload
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("okx error");
        return Err(GalerError::Network(format!(
            "okx candles error {code}: {msg}"
        )));
    }
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("okx candles missing data array".to_owned()))?;
    parse_ohlcv_rows(instrument, timeframe, rows, true, "okx")
}

fn parse_bybit_klines_json(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    payload: &Value,
) -> GalerResult<BarSeries> {
    if let Some(ret_code) = payload.get("retCode").and_then(json_i64)
        && ret_code != 0
    {
        let msg = payload
            .get("retMsg")
            .and_then(Value::as_str)
            .unwrap_or("bybit error");
        return Err(GalerError::Network(format!(
            "bybit klines error {ret_code}: {msg}"
        )));
    }
    let rows = payload
        .get("result")
        .and_then(|r| r.get("list"))
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("bybit klines missing result.list array".to_owned()))?;
    parse_ohlcv_rows(instrument, timeframe, rows, true, "bybit")
}

fn parse_yahoo_chart_json(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    payload: &Value,
    max_bars: usize,
) -> GalerResult<BarSeries> {
    let result = payload
        .get("chart")
        .and_then(|c| c.get("result"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| GalerError::Network("yahoo chart missing chart.result[0]".to_owned()))?;

    let timestamps = result
        .get("timestamp")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("yahoo chart missing timestamp array".to_owned()))?;

    let quote = result
        .get("indicators")
        .and_then(|i| i.get("quote"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| {
            GalerError::Network("yahoo chart missing indicators.quote[0]".to_owned())
        })?;

    let opens = quote
        .get("open")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("yahoo chart missing open array".to_owned()))?;
    let highs = quote
        .get("high")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("yahoo chart missing high array".to_owned()))?;
    let lows = quote
        .get("low")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("yahoo chart missing low array".to_owned()))?;
    let closes = quote
        .get("close")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("yahoo chart missing close array".to_owned()))?;
    let volumes = quote.get("volume").and_then(Value::as_array);

    let mut bars = Vec::with_capacity(timestamps.len());
    for (idx, ts_val) in timestamps.iter().enumerate() {
        let Some(ts_sec) = json_i64(ts_val) else {
            continue;
        };
        let Some(open) = opens.get(idx).and_then(json_f64) else {
            continue;
        };
        let Some(high) = highs.get(idx).and_then(json_f64) else {
            continue;
        };
        let Some(low) = lows.get(idx).and_then(json_f64) else {
            continue;
        };
        let Some(close) = closes.get(idx).and_then(json_f64) else {
            continue;
        };
        if open <= 0.0 || high <= 0.0 || low <= 0.0 || close <= 0.0 {
            continue;
        }
        let volume = volumes
            .and_then(|arr| arr.get(idx))
            .and_then(json_f64)
            .unwrap_or(0.0)
            .max(0.0);
        let safe_high = high.max(low).max(open).max(close);
        let safe_low = low.min(high).min(open).min(close);
        let time_ms = ts_sec.saturating_mul(1_000);
        if let Ok(bar) = Bar::new(time_ms, open, safe_high, safe_low, close, volume) {
            bars.push(bar);
        }
    }

    if bars.is_empty() {
        return Err(GalerError::Network(
            "yahoo chart produced zero valid bars".to_owned(),
        ));
    }

    bars.sort_by_key(|b| b.time_ms);
    let keep = max_bars.max(1);
    let skip = bars.len().saturating_sub(keep);
    let trimmed: Vec<Bar> = bars.into_iter().skip(skip).collect();
    BarSeries::from_bars(instrument.clone(), timeframe, trimmed)
}

/// Official Binance public market-data REST hosts ordered for global reachability.
/// `data-api.binance.vision` is Binance's official unblocked market-data mirror serving identical
/// real-time spot klines, depth, aggTrades, and 24h tickers globally.
pub(crate) const BINANCE_SPOT_API_HOSTS: [&str; 3] = [
    "https://data-api.binance.vision",
    "https://api.binance.com",
    "https://api-gcp.binance.com",
];
static PREFERRED_BINANCE_SPOT_API_HOST: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn get_json_with_agent(agent: &ureq::Agent, url: &str, label: &str) -> GalerResult<Value> {
    let resp = agent
        .get(url)
        .set("Accept", "application/json")
        .call()
        .map_err(|e| GalerError::Network(format!("{label} request failed: {e}")))?;
    resp.into_json::<Value>()
        .map_err(|e| GalerError::Network(format!("{label} json parse failed: {e}")))
}

/// Fetches a Binance Spot public REST JSON endpoint (`path_and_query`, e.g. `"/api/v3/klines?..."`)
/// using sticky failover across [`BINANCE_SPOT_API_HOSTS`] so blocked/geo-filtered regions reach
/// `data-api.binance.vision` immediately without stalling on dead hosts.
pub(crate) fn get_binance_spot_json_with_agent(
    agent: &ureq::Agent,
    path_and_query: &str,
    label: &str,
) -> GalerResult<Value> {
    use std::sync::atomic::Ordering;

    let count = BINANCE_SPOT_API_HOSTS.len();
    let start = PREFERRED_BINANCE_SPOT_API_HOST.load(Ordering::Relaxed) % count;
    let mut last_err = GalerError::Network(format!("{label}: no Binance spot hosts configured"));

    for offset in 0..count {
        let idx = (start + offset) % count;
        let Some(host) = BINANCE_SPOT_API_HOSTS.get(idx).copied() else {
            continue;
        };
        let url = format!("{host}{path_and_query}");
        match get_json_with_agent(agent, &url, label) {
            Ok(val) => {
                PREFERRED_BINANCE_SPOT_API_HOST.store(idx, Ordering::Relaxed);
                return Ok(val);
            }
            Err(err) => {
                last_err = err;
            }
        }
    }

    Err(last_err)
}

fn select_coinbase_base_timeframe(target: Timeframe) -> (Timeframe, u32) {
    const NATIVE: [Timeframe; 6] = [
        Timeframe::D1,
        Timeframe { seconds: 21_600 },
        Timeframe::H1,
        Timeframe::M15,
        Timeframe::M5,
        Timeframe::M1,
    ];
    for base in NATIVE {
        if target.seconds == base.seconds {
            return (base, 1);
        }
    }
    for base in NATIVE {
        if target.seconds > base.seconds && target.seconds.is_multiple_of(base.seconds) {
            return (base, target.seconds / base.seconds);
        }
    }
    (Timeframe::M1, 1)
}

/// Parses Coinbase Exchange REST candles (`[[time_sec, low, high, open, close, volume], ...]`,
/// returned newest-first) into an ascending [`BarSeries`].
fn parse_coinbase_candles_json(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    payload: &Value,
) -> GalerResult<BarSeries> {
    let rows = payload
        .as_array()
        .ok_or_else(|| GalerError::Network("coinbase candles payload is not an array".to_owned()))?;
    let mut bars = Vec::with_capacity(rows.len());
    for row_val in rows.iter().rev() {
        let Some(row) = row_val.as_array() else {
            continue;
        };
        let Some(ts_sec) = row.first().and_then(json_i64) else {
            continue;
        };
        let Some(low) = row.get(1).and_then(json_f64) else {
            continue;
        };
        let Some(high) = row.get(2).and_then(json_f64) else {
            continue;
        };
        let Some(open) = row.get(3).and_then(json_f64) else {
            continue;
        };
        let Some(close) = row.get(4).and_then(json_f64) else {
            continue;
        };
        let volume = row.get(5).and_then(json_f64).unwrap_or(0.0).max(0.0);
        if open <= 0.0 || high <= 0.0 || low <= 0.0 || close <= 0.0 {
            continue;
        }
        let safe_high = high.max(low).max(open).max(close);
        let safe_low = low.min(high).min(open).min(close);
        bars.push(Bar::new(
            ts_sec.saturating_mul(1_000),
            open,
            safe_high,
            safe_low,
            close,
            volume,
        )?);
    }
    if bars.is_empty() {
        return Err(GalerError::Network(
            "coinbase candles produced zero valid bars".to_owned(),
        ));
    }
    bars.sort_by_key(|b| b.time_ms);
    BarSeries::from_bars(instrument.clone(), timeframe, bars)
}

fn fetch_coinbase_klines_with_agent(
    agent: &ureq::Agent,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    let product_id = normalize_coinbase_product_id(instrument);
    let (base_tf, factor) = select_coinbase_base_timeframe(timeframe);
    let gran = base_tf.seconds;
    let target_limit = limit.clamp(10, 300);
    let url = format!(
        "https://api.exchange.coinbase.com/products/{product_id}/candles?granularity={gran}"
    );
    let payload = get_json_with_agent(agent, &url, "coinbase candles")?;
    let base_series = parse_coinbase_candles_json(instrument, base_tf, &payload)?;
    if factor > 1 {
        let resampled = resample_bar_series(&base_series, timeframe)?;
        trim_series_tail(resampled, target_limit)
    } else {
        trim_series_tail(base_series, target_limit)
    }
}

fn fetch_binance_fapi_klines_with_agent(
    agent: &ureq::Agent,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    let symbol = normalize_binance_symbol(instrument);
    let (base_tf, factor) = select_base_timeframe(timeframe);
    let interval = binance_interval(base_tf);
    let target_limit = limit.clamp(10, 1_000);
    let fetch_limit = if factor > 1 {
        target_limit
            .saturating_mul(factor as usize)
            .saturating_add(factor as usize)
            .clamp(10, 1_000)
    } else {
        target_limit
    };
    let url = format!(
        "https://fapi.binance.com/fapi/v1/klines?symbol={symbol}&interval={interval}&limit={fetch_limit}"
    );
    let payload = get_json_with_agent(agent, &url, "binance fapi klines")?;
    let base_series = parse_binance_klines_json(instrument, base_tf, &payload)?;
    if factor > 1 {
        let resampled = resample_bar_series(&base_series, timeframe)?;
        trim_series_tail(resampled, target_limit)
    } else {
        Ok(base_series)
    }
}

fn fetch_binance_klines_with_agent(
    agent: &ureq::Agent,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    let symbol = normalize_binance_symbol(instrument);
    let (base_tf, factor) = select_base_timeframe(timeframe);
    let interval = binance_interval(base_tf);
    let target_limit = limit.clamp(10, 1_000);
    let fetch_limit = if factor > 1 {
        target_limit
            .saturating_mul(factor as usize)
            .saturating_add(factor as usize)
            .clamp(10, 1_000)
    } else {
        target_limit
    };
    let path = format!(
        "/api/v3/klines?symbol={symbol}&interval={interval}&limit={fetch_limit}"
    );
    let payload = get_binance_spot_json_with_agent(agent, &path, "binance klines")?;
    let base_series = parse_binance_klines_json(instrument, base_tf, &payload)?;
    if factor > 1 {
        let resampled = resample_bar_series(&base_series, timeframe)?;
        trim_series_tail(resampled, target_limit)
    } else {
        Ok(base_series)
    }
}

fn fetch_okx_klines_with_agent(
    agent: &ureq::Agent,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    let inst_id = normalize_okx_inst_id(instrument);
    let (base_tf, factor) = select_base_timeframe(timeframe);
    let bar = okx_interval(base_tf);
    let target_limit = limit.clamp(10, 300);
    let fetch_limit = if factor > 1 {
        target_limit
            .saturating_mul(factor as usize)
            .saturating_add(factor as usize)
            .clamp(10, 300)
    } else {
        target_limit
    };
    let url = format!(
        "https://www.okx.com/api/v5/market/candles?instId={inst_id}&bar={bar}&limit={fetch_limit}"
    );
    let payload = get_json_with_agent(agent, &url, "okx candles")?;
    let base_series = parse_okx_candles_json(instrument, base_tf, &payload)?;
    if factor > 1 {
        let resampled = resample_bar_series(&base_series, timeframe)?;
        trim_series_tail(resampled, target_limit)
    } else {
        Ok(base_series)
    }
}

fn fetch_bybit_klines_with_agent(
    agent: &ureq::Agent,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    let symbol = normalize_binance_symbol(instrument);
    let (base_tf, factor) = select_base_timeframe(timeframe);
    let interval = bybit_interval(base_tf);
    let target_limit = limit.clamp(10, 1_000);
    let fetch_limit = if factor > 1 {
        target_limit
            .saturating_mul(factor as usize)
            .saturating_add(factor as usize)
            .clamp(10, 1_000)
    } else {
        target_limit
    };
    let url = format!(
        "https://api.bybit.com/v5/market/kline?category=spot&symbol={symbol}&interval={interval}&limit={fetch_limit}"
    );
    let payload = get_json_with_agent(agent, &url, "bybit klines")?;
    let base_series = parse_bybit_klines_json(instrument, base_tf, &payload)?;
    if factor > 1 {
        let resampled = resample_bar_series(&base_series, timeframe)?;
        trim_series_tail(resampled, target_limit)
    } else {
        Ok(base_series)
    }
}

fn fetch_yahoo_klines_with_agent(
    agent: &ureq::Agent,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    let yf_sym = normalize_yahoo_symbol(instrument);
    let encoded_sym = percent_encode_query_value(&yf_sym);
    let (base_tf, factor) = select_yahoo_base_timeframe(timeframe);
    let (yf_iv, yf_range) = yahoo_interval_and_range(base_tf, factor);
    let url1 = format!(
        "https://query1.finance.yahoo.com/v8/finance/chart/{encoded_sym}?interval={yf_iv}&range={yf_range}&includePrePost=true"
    );
    let payload = get_json_with_agent(agent, &url1, "yahoo finance chart").or_else(|_| {
        let url2 = format!(
            "https://query2.finance.yahoo.com/v8/finance/chart/{encoded_sym}?interval={yf_iv}&range={yf_range}&includePrePost=true"
        );
        get_json_with_agent(agent, &url2, "yahoo finance chart fallback")
    })?;
    let target_limit = limit.clamp(10, 1_000);
    let parse_limit = if factor > 1 {
        target_limit
            .saturating_mul(factor as usize)
            .saturating_add(factor as usize)
            .clamp(10, 5_000)
    } else {
        target_limit
    };
    let base_series = parse_yahoo_chart_json(instrument, base_tf, &payload, parse_limit)?;
    if factor > 1 {
        let resampled = resample_bar_series(&base_series, timeframe)?;
        trim_series_tail(resampled, target_limit)
    } else {
        Ok(base_series)
    }
}

fn fetch_live_klines_with_source(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<(BarSeries, &'static str)> {
    let agent = http_agent(5);
    if is_crypto_instrument(instrument) {
        if is_binance_perp_instrument(instrument)
            && let Ok(series) =
                fetch_binance_fapi_klines_with_agent(&agent, instrument, timeframe, limit)
        {
            return Ok((series, "Binance Futures"));
        }
        if instrument.exchange_part() == Some("COINBASE")
            && let Ok(series) =
                fetch_coinbase_klines_with_agent(&agent, instrument, timeframe, limit)
        {
            return Ok((series, "Coinbase"));
        }
        let binance_err = match fetch_binance_klines_with_agent(&agent, instrument, timeframe, limit)
        {
            Ok(series) => return Ok((series, "Binance")),
            Err(e) => e,
        };
        let okx_err = match fetch_okx_klines_with_agent(&agent, instrument, timeframe, limit) {
            Ok(series) => return Ok((series, "OKX")),
            Err(e) => e,
        };
        let bybit_err = match fetch_bybit_klines_with_agent(&agent, instrument, timeframe, limit) {
            Ok(series) => return Ok((series, "Bybit")),
            Err(e) => e,
        };
        let cb_err = match fetch_coinbase_klines_with_agent(&agent, instrument, timeframe, limit) {
            Ok(series) => return Ok((series, "Coinbase")),
            Err(e) => e,
        };
        match fetch_yahoo_klines_with_agent(&agent, instrument, timeframe, limit) {
            Ok(series) => Ok((series, "Yahoo Finance")),
            Err(yf_err) => Err(GalerError::Network(format!(
                "all crypto kline venues failed for {instrument}: binance=({binance_err}), okx=({okx_err}), bybit=({bybit_err}), coinbase=({cb_err}), yahoo=({yf_err})"
            ))),
        }
    } else {
        let series = fetch_yahoo_klines_with_agent(&agent, instrument, timeframe, limit)?;
        Ok((series, "Yahoo Finance"))
    }
}

/// Optional live public market-data fetcher (Binance public klines API — no auth required).
pub fn fetch_binance_public_klines(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    let agent = http_agent(5);
    fetch_binance_klines_with_agent(&agent, instrument, timeframe, limit.clamp(20, 500))
}

/// Real live public exchange klines fetcher with automatic multi-venue fallback.
///
/// Crypto instruments try Binance -> OKX -> Bybit; equities, ETFs, FX, and commodities
/// fetch from Yahoo Finance's public v8 chart endpoint.
pub fn fetch_live_klines(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> GalerResult<BarSeries> {
    fetch_live_klines_with_source(instrument, timeframe, limit).map(|(series, _)| series)
}

fn filter_and_resample_older_bars(
    base_series: &BarSeries,
    target_timeframe: Timeframe,
    before_ms: i64,
    limit: usize,
) -> GalerResult<Vec<Bar>> {
    let resampled = if base_series.timeframe != target_timeframe {
        resample_bar_series(base_series, target_timeframe)?
    } else {
        base_series.clone()
    };
    let mut older: Vec<Bar> = resampled
        .iter()
        .filter(|b| b.time_ms < before_ms)
        .collect();
    older.sort_by_key(|b| b.time_ms);
    let keep = limit.clamp(1, 1_000);
    if older.len() > keep {
        let skip = older.len().saturating_sub(keep);
        older.drain(0..skip);
    }
    Ok(older)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

pub(crate) fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Converts a UTC civil date `(year, month, day)` to days since Unix epoch (`1970-01-01`).
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Formats UTC epoch milliseconds as ISO-8601 `"YYYY-MM-DDTHH:MM:SSZ"`.
pub(crate) fn format_iso_utc_from_ms(ts_ms: i64) -> String {
    let total_secs = ts_ms.div_euclid(1_000);
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Parses an ISO UTC date/datetime string (`"YYYY-MM-DD"`, `"YYYY-MM-DD HH:MM"`,
/// `"YYYY-MM-DD HH:MM:SS"`, `"YYYY-MM-DDTHH:MM(:SS)(Z)"`) or numeric epoch milliseconds
/// into UTC epoch milliseconds.
pub fn parse_iso_timestamp_ms(input: &str) -> GalerResult<i64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(GalerError::InvalidInput(
            "date/timestamp cannot be empty".to_owned(),
        ));
    }
    // Pure integer epoch timestamp (ms, or 10-digit seconds)
    if let Ok(raw_num) = trimmed.parse::<i64>() {
        return Ok(raw_num);
    }

    let cleaned = trimmed
        .strip_suffix('Z')
        .or_else(|| trimmed.strip_suffix('z'))
        .unwrap_or(trimmed);

    let (date_part, time_part) = if let Some((d, t)) = cleaned.split_once('T') {
        (d.trim(), Some(t.trim()))
    } else if let Some((d, t)) = cleaned.split_once('t') {
        (d.trim(), Some(t.trim()))
    } else if let Some((d, t)) = cleaned.split_once(' ') {
        (d.trim(), Some(t.trim()))
    } else {
        (cleaned, None)
    };

    let mut d_parts = date_part.split('-');
    let year_str = d_parts
        .next()
        .ok_or_else(|| GalerError::InvalidInput(format!("invalid date: {input}")))?;
    let month_str = d_parts
        .next()
        .ok_or_else(|| GalerError::InvalidInput(format!("invalid date: {input}")))?;
    let day_str = d_parts
        .next()
        .ok_or_else(|| GalerError::InvalidInput(format!("invalid date: {input}")))?;
    if d_parts.next().is_some() {
        return Err(GalerError::InvalidInput(format!("invalid date: {input}")));
    }

    let year = year_str
        .parse::<i64>()
        .map_err(|_| GalerError::InvalidInput(format!("invalid year in date: {input}")))?;
    let month = month_str
        .parse::<u32>()
        .map_err(|_| GalerError::InvalidInput(format!("invalid month in date: {input}")))?;
    let day = day_str
        .parse::<u32>()
        .map_err(|_| GalerError::InvalidInput(format!("invalid day in date: {input}")))?;

    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return Err(GalerError::InvalidInput(format!(
            "date out of range: {input}"
        )));
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return Err(GalerError::InvalidInput(format!(
            "day out of range for {year:04}-{month:02}: {input}"
        )));
    }

    let (hour, minute, second) = if let Some(tp) = time_part
        && !tp.is_empty()
    {
        let mut t_parts = tp.split(':');
        let h_str = t_parts
            .next()
            .ok_or_else(|| GalerError::InvalidInput(format!("invalid time: {input}")))?;
        let m_str = t_parts
            .next()
            .ok_or_else(|| GalerError::InvalidInput(format!("invalid time: {input}")))?;
        let s_str = t_parts.next();
        if t_parts.next().is_some() {
            return Err(GalerError::InvalidInput(format!("invalid time: {input}")));
        }
        let h = h_str
            .parse::<u32>()
            .map_err(|_| GalerError::InvalidInput(format!("invalid hour: {input}")))?;
        let m = m_str
            .parse::<u32>()
            .map_err(|_| GalerError::InvalidInput(format!("invalid minute: {input}")))?;
        let s = match s_str {
            Some(raw_s) => {
                let sec_int = raw_s.split('.').next().unwrap_or(raw_s);
                sec_int
                    .parse::<u32>()
                    .map_err(|_| GalerError::InvalidInput(format!("invalid second: {input}")))?
            }
            None => 0,
        };
        if h > 23 || m > 59 || s > 59 {
            return Err(GalerError::InvalidInput(format!(
                "time out of range: {input}"
            )));
        }
        (h, m, s)
    } else {
        (0, 0, 0)
    };

    let days = days_from_civil(year, month, day);
    let secs = days
        .saturating_mul(86_400)
        .saturating_add(i64::from(hour) * 3_600)
        .saturating_add(i64::from(minute) * 60)
        .saturating_add(i64::from(second));
    Ok(secs.saturating_mul(1_000))
}

fn select_bars_around_target(
    base_series: &BarSeries,
    target_timeframe: Timeframe,
    target_ms: i64,
    limit: usize,
) -> GalerResult<Vec<Bar>> {
    let resampled = if base_series.timeframe != target_timeframe {
        resample_bar_series(base_series, target_timeframe)?
    } else {
        base_series.clone()
    };
    let mut bars: Vec<Bar> = resampled.iter().collect();
    bars.sort_by_key(|b| b.time_ms);
    bars.dedup_by_key(|b| b.time_ms);
    let keep = limit.clamp(1, 1_000);
    if bars.len() <= keep {
        return Ok(bars);
    }
    let nearest_idx = bars
        .iter()
        .enumerate()
        .min_by_key(|(_, b)| b.time_ms.abs_diff(target_ms))
        .map_or(0, |(idx, _)| idx);
    let half = keep / 2;
    let max_start = bars.len().saturating_sub(keep);
    let start = nearest_idx.saturating_sub(half).min(max_start);
    let end = start.saturating_add(keep).min(bars.len());
    Ok(bars.get(start..end).unwrap_or(&bars).to_vec())
}

fn fetch_coinbase_older_candles_with_agent(
    agent: &ureq::Agent,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    before_ms: i64,
    limit: usize,
) -> GalerResult<Vec<Bar>> {
    let product_id = normalize_coinbase_product_id(instrument);
    let (base_tf, factor) = select_coinbase_base_timeframe(timeframe);
    let gran = base_tf.seconds;
    let max_base_bars = limit
        .saturating_mul(factor.max(1) as usize)
        .saturating_add(factor.max(1) as usize)
        .clamp(10, 290) as i64;
    let end_ms = before_ms.saturating_sub(1_000).max(1_000);
    let span_ms = i64::from(gran)
        .saturating_mul(1_000)
        .saturating_mul(max_base_bars);
    let start_ms = end_ms.saturating_sub(span_ms).max(0);
    let iso_start = format_iso_utc_from_ms(start_ms);
    let iso_end = format_iso_utc_from_ms(end_ms);
    let url = format!(
        "https://api.exchange.coinbase.com/products/{product_id}/candles?granularity={gran}&start={iso_start}&end={iso_end}"
    );
    let payload = get_json_with_agent(agent, &url, "coinbase older candles")?;
    let base_series = parse_coinbase_candles_json(instrument, base_tf, &payload)?;
    filter_and_resample_older_bars(&base_series, timeframe, before_ms, limit)
}

/// Fetches historical OHLCV candles centered around `target_ms` for TradingView Go-To Date
/// navigation (`chart:goTo`), supporting custom timeframe resampling and multi-venue crypto/TradFi
/// fallback.
pub fn fetch_candles_around(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    target_ms: i64,
    limit: usize,
) -> GalerResult<Vec<Bar>> {
    if target_ms <= 0 {
        return Err(GalerError::InvalidInput(
            "target_ms must be a positive epoch millisecond timestamp".to_owned(),
        ));
    }
    let agent = http_agent(5);
    let target_limit = limit.clamp(10, 500);
    let step_ms = i64::from(timeframe.seconds).saturating_mul(1_000).max(1_000);
    let half_bars = (target_limit / 2).max(5) as i64;
    let now = now_ms();
    let window_start_ms = target_ms
        .saturating_sub(step_ms.saturating_mul(half_bars))
        .max(0);
    let raw_end_ms = target_ms.saturating_add(step_ms.saturating_mul(half_bars));
    let window_end_ms = if now > 0 && raw_end_ms > now {
        now.max(window_start_ms.saturating_add(step_ms))
    } else {
        raw_end_ms.max(window_start_ms.saturating_add(step_ms))
    };

    if is_crypto_instrument(instrument) {
        let (base_tf, factor) = select_base_timeframe(timeframe);
        let fetch_limit = if factor > 1 {
            target_limit
                .saturating_mul(factor as usize)
                .saturating_add(factor as usize)
                .clamp(10, 1_000)
        } else {
            target_limit
        };
        let binance_sym = normalize_binance_symbol(instrument);
        let binance_iv = binance_interval(base_tf);
        if is_binance_perp_instrument(instrument) {
            let fapi_url = format!(
                "https://fapi.binance.com/fapi/v1/klines?symbol={binance_sym}&interval={binance_iv}&startTime={window_start_ms}&endTime={window_end_ms}&limit={fetch_limit}"
            );
            if let Ok(bars) = get_json_with_agent(&agent, &fapi_url, "binance fapi around klines")
                .and_then(|v| parse_binance_klines_json(instrument, base_tf, &v))
                .and_then(|s| select_bars_around_target(&s, timeframe, target_ms, target_limit))
                && !bars.is_empty()
            {
                return Ok(bars);
            }
        }
        let binance_path = format!(
            "/api/v3/klines?symbol={binance_sym}&interval={binance_iv}&startTime={window_start_ms}&endTime={window_end_ms}&limit={fetch_limit}"
        );
        let binance_err = match get_binance_spot_json_with_agent(&agent, &binance_path, "binance around klines")
            .and_then(|v| parse_binance_klines_json(instrument, base_tf, &v))
            .and_then(|s| select_bars_around_target(&s, timeframe, target_ms, target_limit))
        {
            Ok(bars) if !bars.is_empty() => return Ok(bars),
            Ok(_) => GalerError::Network("binance returned zero candles around target".to_owned()),
            Err(e) => e,
        };

        // Fallback to endTime-only Binance query in case startTime predated listing date
        let binance_end_path = format!(
            "/api/v3/klines?symbol={binance_sym}&interval={binance_iv}&endTime={window_end_ms}&limit={fetch_limit}"
        );
        if let Ok(bars) = get_binance_spot_json_with_agent(&agent, &binance_end_path, "binance around fallback")
            .and_then(|v| parse_binance_klines_json(instrument, base_tf, &v))
            .and_then(|s| select_bars_around_target(&s, timeframe, target_ms, target_limit))
            && !bars.is_empty()
        {
            return Ok(bars);
        }

        let okx_inst = normalize_okx_inst_id(instrument);
        let okx_iv = okx_interval(base_tf);
        let okx_limit = fetch_limit.min(300);
        let okx_after = window_end_ms.saturating_add(1);
        let okx_url = format!(
            "https://www.okx.com/api/v5/market/history-candles?instId={okx_inst}&bar={okx_iv}&after={okx_after}&limit={okx_limit}"
        );
        let okx_err = match get_json_with_agent(&agent, &okx_url, "okx around candles")
            .and_then(|v| parse_okx_candles_json(instrument, base_tf, &v))
            .and_then(|s| select_bars_around_target(&s, timeframe, target_ms, target_limit))
        {
            Ok(bars) if !bars.is_empty() => return Ok(bars),
            Ok(_) => GalerError::Network("okx returned zero candles around target".to_owned()),
            Err(e) => e,
        };

        let bybit_iv = bybit_interval(base_tf);
        let bybit_url = format!(
            "https://api.bybit.com/v5/market/kline?category=spot&symbol={binance_sym}&interval={bybit_iv}&start={window_start_ms}&end={window_end_ms}&limit={fetch_limit}"
        );
        match get_json_with_agent(&agent, &bybit_url, "bybit around klines")
            .and_then(|v| parse_bybit_klines_json(instrument, base_tf, &v))
            .and_then(|s| select_bars_around_target(&s, timeframe, target_ms, target_limit))
        {
            Ok(bars) if !bars.is_empty() => Ok(bars),
            Ok(_) => Err(GalerError::Network(format!(
                "no candles available around {target_ms} for {instrument}"
            ))),
            Err(bybit_err) => Err(GalerError::Network(format!(
                "around klines failed for {instrument}: binance=({binance_err}), okx=({okx_err}), bybit=({bybit_err})"
            ))),
        }
    } else {
        let yf_sym = normalize_yahoo_symbol(instrument);
        let encoded_sym = percent_encode_query_value(&yf_sym);
        let (base_tf, factor) = select_yahoo_base_timeframe(timeframe);
        let (yf_iv, _) = yahoo_interval_and_range(base_tf, factor);
        let target_sec = (target_ms / 1_000).max(60);
        // Half-span includes 2.5x weekend/holiday margin, bounded to Yahoo retention windows
        let desired_half_secs = i64::from(timeframe.seconds)
            .saturating_mul(half_bars)
            .saturating_mul(5)
            / 2;
        let max_half_secs: i64 = match base_tf.seconds {
            0..=60 => 3 * 86_400,
            61..=1_800 => 28 * 86_400,
            1_801..=3_600 => 350 * 86_400,
            _ => 1_825 * 86_400,
        };
        let half_secs =
            desired_half_secs.clamp(i64::from(timeframe.seconds).max(3_600), max_half_secs);
        let period1 = target_sec.saturating_sub(half_secs).max(0);
        let now_sec = (now / 1_000).max(period1.saturating_add(60));
        let period2 = target_sec
            .saturating_add(half_secs)
            .min(now_sec)
            .max(period1.saturating_add(60));
        let url1 = format!(
            "https://query1.finance.yahoo.com/v8/finance/chart/{encoded_sym}?interval={yf_iv}&period1={period1}&period2={period2}&includePrePost=true"
        );
        let payload = get_json_with_agent(&agent, &url1, "yahoo finance around chart").or_else(
            |_| {
                let url2 = format!(
                    "https://query2.finance.yahoo.com/v8/finance/chart/{encoded_sym}?interval={yf_iv}&period1={period1}&period2={period2}&includePrePost=true"
                );
                get_json_with_agent(&agent, &url2, "yahoo finance around chart fallback")
            },
        )?;
        let parse_limit = target_limit
            .saturating_mul(factor.max(1) as usize)
            .saturating_add(factor.max(1) as usize)
            .clamp(10, 5_000);
        let base_series = parse_yahoo_chart_json(instrument, base_tf, &payload, parse_limit)?;
        select_bars_around_target(&base_series, timeframe, target_ms, target_limit)
    }
}

/// Fetches historical OHLCV candles strictly older than `before_ms` for seamless chart left-pan
/// pagination past the initial 240-bar window. Supports custom timeframe resampling (`22m`, `3h`, `2D`).
pub fn fetch_older_candles(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    before_ms: i64,
    limit: usize,
) -> GalerResult<Vec<Bar>> {
    if before_ms <= 0 {
        return Err(GalerError::InvalidInput(
            "before_ms must be a positive epoch millisecond timestamp".to_owned(),
        ));
    }
    let agent = http_agent(5);
    let target_limit = limit.clamp(10, 500);
    let end_ms = before_ms.saturating_sub(1);

    if is_crypto_instrument(instrument) {
        if instrument.exchange_part() == Some("COINBASE")
            && let Ok(bars) = fetch_coinbase_older_candles_with_agent(
                &agent,
                instrument,
                timeframe,
                before_ms,
                target_limit,
            )
            && !bars.is_empty()
        {
            return Ok(bars);
        }
        let (base_tf, factor) = select_base_timeframe(timeframe);
        let fetch_limit = if factor > 1 {
            target_limit
                .saturating_mul(factor as usize)
                .saturating_add(factor as usize)
                .clamp(10, 1_000)
        } else {
            target_limit
        };
        let binance_sym = normalize_binance_symbol(instrument);
        let binance_iv = binance_interval(base_tf);
        if is_binance_perp_instrument(instrument) {
            let fapi_url = format!(
                "https://fapi.binance.com/fapi/v1/klines?symbol={binance_sym}&interval={binance_iv}&endTime={end_ms}&limit={fetch_limit}"
            );
            if let Ok(bars) = get_json_with_agent(&agent, &fapi_url, "binance fapi older klines")
                .and_then(|v| parse_binance_klines_json(instrument, base_tf, &v))
                .and_then(|s| filter_and_resample_older_bars(&s, timeframe, before_ms, target_limit))
                && !bars.is_empty()
            {
                return Ok(bars);
            }
        }
        let binance_path = format!(
            "/api/v3/klines?symbol={binance_sym}&interval={binance_iv}&endTime={end_ms}&limit={fetch_limit}"
        );
        let binance_err = match get_binance_spot_json_with_agent(&agent, &binance_path, "binance older klines")
            .and_then(|v| parse_binance_klines_json(instrument, base_tf, &v))
            .and_then(|s| filter_and_resample_older_bars(&s, timeframe, before_ms, target_limit))
        {
            Ok(bars) if !bars.is_empty() => return Ok(bars),
            Ok(_) => GalerError::Network("binance returned zero older bars".to_owned()),
            Err(e) => e,
        };

        let okx_inst = normalize_okx_inst_id(instrument);
        let okx_iv = okx_interval(base_tf);
        let okx_limit = fetch_limit.min(300);
        let okx_url = format!(
            "https://www.okx.com/api/v5/market/history-candles?instId={okx_inst}&bar={okx_iv}&after={before_ms}&limit={okx_limit}"
        );
        let okx_err = match get_json_with_agent(&agent, &okx_url, "okx older candles")
            .and_then(|v| parse_okx_candles_json(instrument, base_tf, &v))
            .and_then(|s| filter_and_resample_older_bars(&s, timeframe, before_ms, target_limit))
        {
            Ok(bars) if !bars.is_empty() => return Ok(bars),
            Ok(_) => GalerError::Network("okx returned zero older bars".to_owned()),
            Err(e) => e,
        };

        let bybit_iv = bybit_interval(base_tf);
        let bybit_url = format!(
            "https://api.bybit.com/v5/market/kline?category=spot&symbol={binance_sym}&interval={bybit_iv}&end={end_ms}&limit={fetch_limit}"
        );
        let bybit_err = match get_json_with_agent(&agent, &bybit_url, "bybit older klines")
            .and_then(|v| parse_bybit_klines_json(instrument, base_tf, &v))
            .and_then(|s| filter_and_resample_older_bars(&s, timeframe, before_ms, target_limit))
        {
            Ok(bars) if !bars.is_empty() => return Ok(bars),
            Ok(_) => GalerError::Network("bybit returned zero older bars".to_owned()),
            Err(e) => e,
        };

        match fetch_coinbase_older_candles_with_agent(
            &agent,
            instrument,
            timeframe,
            before_ms,
            target_limit,
        ) {
            Ok(bars) if !bars.is_empty() => Ok(bars),
            Ok(_) => Err(GalerError::Network(format!(
                "no older bars available before {before_ms} for {instrument}"
            ))),
            Err(cb_err) => Err(GalerError::Network(format!(
                "older klines failed for {instrument}: binance=({binance_err}), okx=({okx_err}), bybit=({bybit_err}), coinbase=({cb_err})"
            ))),
        }
    } else {
        let yf_sym = normalize_yahoo_symbol(instrument);
        let encoded_sym = percent_encode_query_value(&yf_sym);
        let (base_tf, factor) = select_yahoo_base_timeframe(timeframe);
        let (yf_iv, _) = yahoo_interval_and_range(base_tf, factor);
        let period2 = (end_ms / 1_000).max(60);
        // Span covers target bars with 2.5x weekend/holiday margin, bounded to Yahoo retention windows
        let desired_span_secs = i64::from(timeframe.seconds)
            .saturating_mul(target_limit as i64)
            .saturating_mul(5)
            / 2;
        let max_span_secs: i64 = match base_tf.seconds {
            0..=60 => 6 * 86_400,
            61..=1_800 => 55 * 86_400,
            1_801..=3_600 => 700 * 86_400,
            _ => 3_650 * 86_400,
        };
        let span_secs = desired_span_secs.clamp(i64::from(timeframe.seconds).max(3_600), max_span_secs);
        let period1 = period2.saturating_sub(span_secs).max(0);
        let url1 = format!(
            "https://query1.finance.yahoo.com/v8/finance/chart/{encoded_sym}?interval={yf_iv}&period1={period1}&period2={period2}&includePrePost=true"
        );
        let payload = get_json_with_agent(&agent, &url1, "yahoo finance older chart").or_else(
            |_| {
                let url2 = format!(
                    "https://query2.finance.yahoo.com/v8/finance/chart/{encoded_sym}?interval={yf_iv}&period1={period1}&period2={period2}&includePrePost=true"
                );
                get_json_with_agent(&agent, &url2, "yahoo finance older chart fallback")
            },
        )?;
        let parse_limit = target_limit
            .saturating_mul(factor.max(1) as usize)
            .saturating_add(factor.max(1) as usize)
            .clamp(10, 5_000);
        let base_series = parse_yahoo_chart_json(instrument, base_tf, &payload, parse_limit)?;
        filter_and_resample_older_bars(&base_series, timeframe, before_ms, target_limit)
    }
}

/// Live crypto perpetual futures telemetry (funding rate, Open Interest, long/short ratio).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CryptoDerivativesSnapshot {
    pub symbol: String,
    pub funding_rate: f64,
    pub annualized_funding_pct: f64,
    pub next_funding_time_ms: Option<i64>,
    pub mark_price: f64,
    pub index_price: f64,
    pub open_interest: f64,
    pub open_interest_usd: f64,
    pub long_short_ratio: f64,
    pub long_account_pct: f64,
    pub short_account_pct: f64,
    pub source: String,
    pub live: bool,
    pub fetched_at_ms: i64,
}

/// Live Crypto Fear & Greed Index snapshot (`0..=100`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FearAndGreedSnapshot {
    pub value: u8,
    pub classification: String,
    pub previous_value: Option<u8>,
    pub timestamp_ms: i64,
    pub source: String,
    pub live: bool,
}

type DerivativesCache = Mutex<BTreeMap<String, (Instant, CryptoDerivativesSnapshot)>>;
static DERIVATIVES_CACHE: OnceLock<DerivativesCache> = OnceLock::new();
const DERIVATIVES_CACHE_TTL: Duration = Duration::from_secs(60);

type FearGreedCache = Mutex<Option<(Instant, FearAndGreedSnapshot)>>;
static FEAR_GREED_CACHE: OnceLock<FearGreedCache> = OnceLock::new();
const FEAR_GREED_CACHE_TTL: Duration = Duration::from_secs(300);

fn parse_binance_derivatives_json(
    symbol: &str,
    premium: Option<&Value>,
    oi: Option<&Value>,
    ls_ratio: Option<&Value>,
    fetched_at_ms: i64,
) -> Option<CryptoDerivativesSnapshot> {
    let prem = premium?;
    let funding_rate = prem.get("lastFundingRate").and_then(json_f64)?;
    let mark_price = prem.get("markPrice").and_then(json_f64).unwrap_or(0.0);
    let index_price = prem.get("indexPrice").and_then(json_f64).unwrap_or(mark_price);
    let next_funding_time_ms = prem.get("nextFundingTime").and_then(json_i64);
    let open_interest = oi
        .and_then(|v| v.get("openInterest"))
        .and_then(json_f64)
        .unwrap_or(0.0)
        .max(0.0);
    let open_interest_usd = open_interest * mark_price.max(0.0);

    let ls_row = ls_ratio
        .and_then(Value::as_array)
        .and_then(|arr| arr.last());
    let long_short_ratio = ls_row
        .and_then(|r| r.get("longShortRatio"))
        .and_then(json_f64)
        .unwrap_or(1.0);
    let long_account_pct = ls_row
        .and_then(|r| r.get("longAccount"))
        .and_then(json_f64)
        .map_or(50.0, |v| (v * 100.0).clamp(0.0, 100.0));
    let short_account_pct = ls_row
        .and_then(|r| r.get("shortAccount"))
        .and_then(json_f64)
        .map_or((100.0 - long_account_pct).clamp(0.0, 100.0), |v| {
            (v * 100.0).clamp(0.0, 100.0)
        });

    // Perpetual funding settles 3x/day (every 8h) -> 1095 settlements/year.
    let annualized_funding_pct = funding_rate * 3.0 * 365.0 * 100.0;
    Some(CryptoDerivativesSnapshot {
        symbol: symbol.to_owned(),
        funding_rate,
        annualized_funding_pct,
        next_funding_time_ms,
        mark_price,
        index_price,
        open_interest,
        open_interest_usd,
        long_short_ratio,
        long_account_pct,
        short_account_pct,
        source: "Binance Futures".to_owned(),
        live: true,
        fetched_at_ms,
    })
}

fn parse_okx_derivatives_json(
    symbol: &str,
    funding_payload: &Value,
    oi_payload: Option<&Value>,
    fetched_at_ms: i64,
) -> Option<CryptoDerivativesSnapshot> {
    let row = funding_payload
        .get("data")
        .and_then(Value::as_array)
        .and_then(|a| a.first())?;
    let funding_rate = row.get("fundingRate").and_then(json_f64)?;
    let next_funding_time_ms = row.get("nextFundingTime").and_then(json_i64);
    let oi_row = oi_payload
        .and_then(|v| v.get("data"))
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    let open_interest = oi_row
        .and_then(|r| r.get("oiCcy").or_else(|| r.get("oi")))
        .and_then(json_f64)
        .unwrap_or(0.0)
        .max(0.0);
    let annualized_funding_pct = funding_rate * 3.0 * 365.0 * 100.0;
    Some(CryptoDerivativesSnapshot {
        symbol: symbol.to_owned(),
        funding_rate,
        annualized_funding_pct,
        next_funding_time_ms,
        mark_price: 0.0,
        index_price: 0.0,
        open_interest,
        open_interest_usd: 0.0,
        long_short_ratio: 1.0,
        long_account_pct: 50.0,
        short_account_pct: 50.0,
        source: "OKX Perpetual Swap".to_owned(),
        live: true,
        fetched_at_ms,
    })
}

fn parse_fear_and_greed_json(payload: &Value) -> GalerResult<FearAndGreedSnapshot> {
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| GalerError::Network("fear & greed payload missing data array".to_owned()))?;
    let latest = rows
        .first()
        .ok_or_else(|| GalerError::Network("fear & greed empty data".to_owned()))?;
    let raw_val = latest
        .get("value")
        .and_then(json_i64)
        .ok_or_else(|| GalerError::Network("fear & greed missing numeric value".to_owned()))?;
    let value = u8::try_from(raw_val.clamp(0, 100)).unwrap_or(50);
    let classification = latest
        .get("value_classification")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Neutral")
        .to_owned();
    let timestamp_ms = latest
        .get("timestamp")
        .and_then(json_i64)
        .map_or_else(now_ms, |sec| sec.saturating_mul(1_000));
    let previous_value = rows
        .get(1)
        .and_then(|r| r.get("value"))
        .and_then(json_i64)
        .map(|v| u8::try_from(v.clamp(0, 100)).unwrap_or(50));
    Ok(FearAndGreedSnapshot {
        value,
        classification,
        previous_value,
        timestamp_ms,
        source: "Alternative.me".to_owned(),
        live: true,
    })
}

/// Fetches live perpetual futures funding rate, Open Interest, and long/short ratio with a 60s
/// in-memory cache and honest offline fallback (`live: false`).
pub fn fetch_crypto_derivatives(symbol: &str) -> CryptoDerivativesSnapshot {
    let ts = now_ms();
    let Ok(inst) = InstrumentId::new(symbol) else {
        return CryptoDerivativesSnapshot {
            symbol: symbol.trim().to_ascii_uppercase(),
            funding_rate: 0.0,
            annualized_funding_pct: 0.0,
            next_funding_time_ms: None,
            mark_price: 0.0,
            index_price: 0.0,
            open_interest: 0.0,
            open_interest_usd: 0.0,
            long_short_ratio: 1.0,
            long_account_pct: 50.0,
            short_account_pct: 50.0,
            source: "Offline Fallback".to_owned(),
            live: false,
            fetched_at_ms: ts,
        };
    };
    let (base, _) = crypto_base_quote(&inst);
    let perp_sym = format!("{base}USDT");

    let cache = DERIVATIVES_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((cached_at, snap)) = guard.get(&perp_sym)
        && cached_at.elapsed() < DERIVATIVES_CACHE_TTL
    {
        return snap.clone();
    }

    let mut result: Option<CryptoDerivativesSnapshot> = None;

    if is_crypto_instrument(&inst) {
        let mut prem_val: Option<Value> = None;
        let mut oi_val: Option<Value> = None;
        let mut ls_val: Option<Value> = None;
        std::thread::scope(|scope| {
            let h_prem = scope.spawn(|| {
                let agent = http_agent(3);
                let url = format!(
                    "https://fapi.binance.com/fapi/v1/premiumIndex?symbol={perp_sym}"
                );
                get_json_with_agent(&agent, &url, "binance fapi premiumIndex").ok()
            });
            let h_oi = scope.spawn(|| {
                let agent = http_agent(3);
                let url = format!(
                    "https://fapi.binance.com/fapi/v1/openInterest?symbol={perp_sym}"
                );
                get_json_with_agent(&agent, &url, "binance fapi openInterest").ok()
            });
            let h_ls = scope.spawn(|| {
                let agent = http_agent(3);
                let url = format!(
                    "https://fapi.binance.com/futures/data/globalLongShortAccountRatio?symbol={perp_sym}&period=1h&limit=1"
                );
                get_json_with_agent(&agent, &url, "binance fapi longShortRatio").ok()
            });
            if let Ok(v) = h_prem.join() {
                prem_val = v;
            }
            if let Ok(v) = h_oi.join() {
                oi_val = v;
            }
            if let Ok(v) = h_ls.join() {
                ls_val = v;
            }
        });
        result = parse_binance_derivatives_json(
            &perp_sym,
            prem_val.as_ref(),
            oi_val.as_ref(),
            ls_val.as_ref(),
            ts,
        );

        if result.is_none() {
            let agent = http_agent(3);
            let okx_swap = format!("{base}-USDT-SWAP");
            let funding_url = format!(
                "https://www.okx.com/api/v5/public/funding-rate?instId={okx_swap}"
            );
            let oi_url = format!(
                "https://www.okx.com/api/v5/public/open-interest?instType=SWAP&instId={okx_swap}"
            );
            if let Ok(f_val) = get_json_with_agent(&agent, &funding_url, "okx funding-rate") {
                let o_val = get_json_with_agent(&agent, &oi_url, "okx open-interest").ok();
                result = parse_okx_derivatives_json(&perp_sym, &f_val, o_val.as_ref(), ts);
            }
        }
    }

    let snap = result.unwrap_or(CryptoDerivativesSnapshot {
        symbol: perp_sym.clone(),
        funding_rate: 0.0,
        annualized_funding_pct: 0.0,
        next_funding_time_ms: None,
        mark_price: 0.0,
        index_price: 0.0,
        open_interest: 0.0,
        open_interest_usd: 0.0,
        long_short_ratio: 1.0,
        long_account_pct: 50.0,
        short_account_pct: 50.0,
        source: "Offline Fallback".to_owned(),
        live: false,
        fetched_at_ms: ts,
    });

    if snap.live
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(perp_sym, (Instant::now(), snap.clone()));
    }
    snap
}

/// Fetches the live Crypto Fear & Greed Index (`0..=100`) with a 5-minute TTL cache and honest
/// offline fallback (`live: false`).
pub fn fetch_fear_and_greed() -> FearAndGreedSnapshot {
    let cache = FEAR_GREED_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((cached_at, snap)) = guard.as_ref()
        && cached_at.elapsed() < FEAR_GREED_CACHE_TTL
    {
        return snap.clone();
    }

    let agent = http_agent(4);
    let url = "https://api.alternative.me/fng/?limit=2";
    if let Ok(payload) = get_json_with_agent(&agent, url, "alternative.me fear and greed")
        && let Ok(snap) = parse_fear_and_greed_json(&payload)
    {
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((Instant::now(), snap.clone()));
        }
        return snap;
    }

    FearAndGreedSnapshot {
        value: 50,
        classification: "Neutral (Offline)".to_owned(),
        previous_value: None,
        timestamp_ms: now_ms(),
        source: "Offline Fallback".to_owned(),
        live: false,
    }
}

pub(crate) fn parse_price_levels_array(rows: &[Value]) -> Vec<PriceLevel> {
    let mut levels = Vec::with_capacity(rows.len());
    for row_val in rows {
        let Some(row) = row_val.as_array() else {
            continue;
        };
        let Some(price) = row.first().and_then(json_f64) else {
            continue;
        };
        let Some(qty) = row.get(1).and_then(json_f64) else {
            continue;
        };
        if price > 0.0
            && qty > 0.0
            && let Ok(lvl) = PriceLevel::new(price, qty)
        {
            levels.push(lvl);
        }
    }
    levels
}

fn parse_binance_book_json(
    instrument: &InstrumentId,
    payload: &Value,
    latency_ms: u32,
    timestamp_ms: i64,
) -> GalerResult<VenueBook> {
    let bids_raw = payload
        .get("bids")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("binance depth missing bids".to_owned()))?;
    let asks_raw = payload
        .get("asks")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("binance depth missing asks".to_owned()))?;
    let bids = parse_price_levels_array(bids_raw);
    let asks = parse_price_levels_array(asks_raw);
    if bids.is_empty() || asks.is_empty() {
        return Err(GalerError::Network("binance depth returned empty book".to_owned()));
    }
    let (_, raw_quote) = crypto_base_quote(instrument);
    let book_quote = if raw_quote == "USDC" { "USDC" } else { "USDT" };
    let taker_bps = if stream::is_binance_perp_instrument(instrument) {
        5.0
    } else {
        10.0
    };
    Ok(VenueBook::new(
        VenueId::new("binance")?,
        instrument.clone(),
        bids,
        asks,
        taker_bps,
        latency_ms,
        timestamp_ms,
    )?
    .with_maker_taker_fees(2.0, taker_bps)
    .with_quote_currency(book_quote))
}

fn parse_okx_book_json(
    instrument: &InstrumentId,
    payload: &Value,
    latency_ms: u32,
    fallback_ts_ms: i64,
) -> GalerResult<VenueBook> {
    if let Some(code) = payload.get("code").and_then(Value::as_str)
        && code != "0"
    {
        return Err(GalerError::Network(format!("okx book error code {code}")));
    }
    let entry = payload
        .get("data")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| GalerError::Network("okx book missing data[0]".to_owned()))?;
    let bids_raw = entry
        .get("bids")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("okx book missing bids".to_owned()))?;
    let asks_raw = entry
        .get("asks")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("okx book missing asks".to_owned()))?;
    let bids = parse_price_levels_array(bids_raw);
    let asks = parse_price_levels_array(asks_raw);
    if bids.is_empty() || asks.is_empty() {
        return Err(GalerError::Network("okx book returned empty levels".to_owned()));
    }
    let ts = entry.get("ts").and_then(json_i64).unwrap_or(fallback_ts_ms);
    let (_, raw_quote) = crypto_base_quote(instrument);
    let book_quote = if raw_quote == "USDC" { "USDC" } else { "USDT" };
    Ok(VenueBook::new(
        VenueId::new("okx")?,
        instrument.clone(),
        bids,
        asks,
        8.0,
        latency_ms,
        ts,
    )?
    .with_maker_taker_fees(2.0, 8.0)
    .with_quote_currency(book_quote))
}

fn parse_bybit_book_json(
    instrument: &InstrumentId,
    payload: &Value,
    latency_ms: u32,
    fallback_ts_ms: i64,
) -> GalerResult<VenueBook> {
    if let Some(ret_code) = payload.get("retCode").and_then(json_i64)
        && ret_code != 0
    {
        return Err(GalerError::Network(format!(
            "bybit orderbook error code {ret_code}"
        )));
    }
    let result = payload
        .get("result")
        .ok_or_else(|| GalerError::Network("bybit orderbook missing result".to_owned()))?;
    let bids_raw = result
        .get("b")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("bybit orderbook missing bids".to_owned()))?;
    let asks_raw = result
        .get("a")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("bybit orderbook missing asks".to_owned()))?;
    let bids = parse_price_levels_array(bids_raw);
    let asks = parse_price_levels_array(asks_raw);
    if bids.is_empty() || asks.is_empty() {
        return Err(GalerError::Network(
            "bybit orderbook returned empty levels".to_owned(),
        ));
    }
    let ts = result
        .get("ts")
        .and_then(json_i64)
        .or_else(|| payload.get("time").and_then(json_i64))
        .unwrap_or(fallback_ts_ms);
    let (_, raw_quote) = crypto_base_quote(instrument);
    let book_quote = if raw_quote == "USDC" { "USDC" } else { "USDT" };
    Ok(VenueBook::new(
        VenueId::new("bybit")?,
        instrument.clone(),
        bids,
        asks,
        10.0,
        latency_ms,
        ts,
    )?
    .with_maker_taker_fees(2.0, 10.0)
    .with_quote_currency(book_quote))
}

fn parse_kraken_book_json(
    instrument: &InstrumentId,
    payload: &Value,
    latency_ms: u32,
    fallback_ts_ms: i64,
) -> GalerResult<VenueBook> {
    if let Some(errors) = payload.get("error").and_then(Value::as_array)
        && !errors.is_empty()
    {
        return Err(GalerError::Network(format!(
            "kraken depth returned errors: {errors:?}"
        )));
    }
    let (pair_key, book_obj) = payload
        .get("result")
        .and_then(Value::as_object)
        .and_then(|map| map.iter().next())
        .ok_or_else(|| GalerError::Network("kraken depth missing result book".to_owned()))?;
    let (_, expected_quote) = crypto_base_quote(instrument);
    let returned_quote = kraken_result_quote_currency(pair_key).unwrap_or(expected_quote.as_str());
    if !returned_quote.eq_ignore_ascii_case(&expected_quote) {
        return Err(GalerError::Network(format!(
            "kraken depth quote mismatch for {instrument}: expected {expected_quote}, got {pair_key} ({returned_quote})"
        )));
    }
    let bids_raw = book_obj
        .get("bids")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("kraken depth missing bids".to_owned()))?;
    let asks_raw = book_obj
        .get("asks")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("kraken depth missing asks".to_owned()))?;
    let bids = parse_price_levels_array(bids_raw);
    let asks = parse_price_levels_array(asks_raw);
    if bids.is_empty() || asks.is_empty() {
        return Err(GalerError::Network(
            "kraken depth returned empty levels".to_owned(),
        ));
    }
    let max_level_ts_ms = bids_raw
        .iter()
        .chain(asks_raw.iter())
        .filter_map(|row| row.as_array().and_then(|a| a.get(2)).and_then(json_i64))
        .max()
        .map_or(fallback_ts_ms, |sec| sec.saturating_mul(1_000));
    Ok(VenueBook::new(
        VenueId::new("kraken")?,
        instrument.clone(),
        bids,
        asks,
        26.0,
        latency_ms,
        max_level_ts_ms,
    )?
    .with_maker_taker_fees(16.0, 26.0)
    .with_quote_currency(returned_quote))
}

fn parse_coinbase_book_json(
    instrument: &InstrumentId,
    payload: &Value,
    max_levels: usize,
    latency_ms: u32,
    timestamp_ms: i64,
) -> GalerResult<VenueBook> {
    let bids_raw = payload
        .get("bids")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("coinbase book missing bids".to_owned()))?;
    let asks_raw = payload
        .get("asks")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("coinbase book missing asks".to_owned()))?;
    let cap = max_levels.clamp(1, 100);
    let bids_slice = bids_raw.get(..cap.min(bids_raw.len())).unwrap_or(bids_raw);
    let asks_slice = asks_raw.get(..cap.min(asks_raw.len())).unwrap_or(asks_raw);
    let bids = parse_price_levels_array(bids_slice);
    let asks = parse_price_levels_array(asks_slice);
    if bids.is_empty() || asks.is_empty() {
        return Err(GalerError::Network(
            "coinbase book returned empty levels".to_owned(),
        ));
    }
    let (_, exact_quote) = crypto_base_quote(instrument);
    Ok(VenueBook::new(
        VenueId::new("coinbase")?,
        instrument.clone(),
        bids,
        asks,
        60.0,
        latency_ms,
        timestamp_ms,
    )?
    .with_maker_taker_fees(40.0, 60.0)
    .with_quote_currency(exact_quote))
}

/// Fetches real live multi-venue L2 order books in parallel across Binance, OKX, Bybit, Kraken,
/// and Coinbase Exchange while keeping fiat `USD`, `USDT`, and `USDC` quote currencies strictly
/// separated so USD and USDT books never cross under one instrument.
pub fn fetch_live_multi_venue_books(
    instrument: &InstrumentId,
    levels: usize,
) -> GalerResult<Vec<VenueBook>> {
    if !is_crypto_instrument(instrument) {
        return Err(GalerError::Network(format!(
            "live multi-venue L2 order books are only supported for crypto instruments: {instrument}"
        )));
    }
    let lvl = levels.clamp(5, 100);
    let (_, quote) = crypto_base_quote(instrument);
    let include_stablecoin_venues = quote == "USDT" || quote == "USDC";
    let binance_sym = normalize_binance_symbol(instrument);
    let okx_inst = normalize_okx_inst_id(instrument);
    let kraken_pair = normalize_kraken_pair(instrument);
    let coinbase_product = normalize_coinbase_product_id(instrument);

    let mut books = Vec::with_capacity(5);
    std::thread::scope(|scope| {
        let h_binance = include_stablecoin_venues.then(|| {
            scope.spawn(|| {
                let started = Instant::now();
                let agent = http_agent(4);
                let path = format!("/api/v3/depth?symbol={binance_sym}&limit={lvl}");
                let payload = get_binance_spot_json_with_agent(&agent, &path, "binance depth")?;
                parse_binance_book_json(instrument, &payload, elapsed_ms_u32(started), now_ms())
            })
        });
        let h_okx = include_stablecoin_venues.then(|| {
            scope.spawn(|| {
                let started = Instant::now();
                let agent = http_agent(4);
                let url = format!(
                    "https://www.okx.com/api/v5/market/books?instId={okx_inst}&sz={lvl}"
                );
                let payload = get_json_with_agent(&agent, &url, "okx books")?;
                parse_okx_book_json(instrument, &payload, elapsed_ms_u32(started), now_ms())
            })
        });
        let h_bybit = include_stablecoin_venues.then(|| {
            scope.spawn(|| {
                let started = Instant::now();
                let agent = http_agent(4);
                let url = format!(
                    "https://api.bybit.com/v5/market/orderbook?category=spot&symbol={binance_sym}&limit={lvl}"
                );
                let payload = get_json_with_agent(&agent, &url, "bybit orderbook")?;
                parse_bybit_book_json(instrument, &payload, elapsed_ms_u32(started), now_ms())
            })
        });
        let h_kraken = Some(scope.spawn(|| {
            let started = Instant::now();
            let agent = http_agent(4);
            let url = format!(
                "https://api.kraken.com/0/public/Depth?pair={kraken_pair}&count={lvl}"
            );
            let payload = get_json_with_agent(&agent, &url, "kraken depth")?;
            parse_kraken_book_json(instrument, &payload, elapsed_ms_u32(started), now_ms())
        }));
        let h_coinbase = Some(scope.spawn(|| {
            let started = Instant::now();
            let agent = http_agent(4);
            let url = format!(
                "https://api.exchange.coinbase.com/products/{coinbase_product}/book?level=2"
            );
            let payload = get_json_with_agent(&agent, &url, "coinbase book")?;
            parse_coinbase_book_json(instrument, &payload, lvl, elapsed_ms_u32(started), now_ms())
        }));

        for handle in [h_binance, h_okx, h_bybit, h_kraken, h_coinbase]
            .into_iter()
            .flatten()
        {
            if let Ok(Ok(book)) = handle.join() {
                books.push(book);
            }
        }
    });

    if books.is_empty() {
        return Err(GalerError::Network(format!(
            "no live L2 order books available for {instrument}"
        )));
    }
    Ok(books)
}

/// Fetches real live secondary-venue L2 books (OKX, Bybit, Kraken, Coinbase Exchange) matching
/// the instrument's exact quote currency without re-fetching Binance when Binance is streaming
/// over WebSocket.
pub fn fetch_live_secondary_venue_books(
    instrument: &InstrumentId,
    levels: usize,
) -> Vec<VenueBook> {
    if !is_crypto_instrument(instrument) {
        return Vec::new();
    }
    let lvl = levels.clamp(5, 50);
    let (_, quote) = crypto_base_quote(instrument);
    let include_stablecoin_venues = quote == "USDT" || quote == "USDC";
    let binance_sym = normalize_binance_symbol(instrument);
    let okx_inst = normalize_okx_inst_id(instrument);
    let kraken_pair = normalize_kraken_pair(instrument);
    let coinbase_product = normalize_coinbase_product_id(instrument);

    let mut books = Vec::with_capacity(4);
    std::thread::scope(|scope| {
        let h_okx = include_stablecoin_venues.then(|| {
            scope.spawn(|| {
                let started = Instant::now();
                let agent = http_agent(3);
                let url = format!(
                    "https://www.okx.com/api/v5/market/books?instId={okx_inst}&sz={lvl}"
                );
                let payload = get_json_with_agent(&agent, &url, "okx books")?;
                parse_okx_book_json(instrument, &payload, elapsed_ms_u32(started), now_ms())
            })
        });
        let h_bybit = include_stablecoin_venues.then(|| {
            scope.spawn(|| {
                let started = Instant::now();
                let agent = http_agent(3);
                let url = format!(
                    "https://api.bybit.com/v5/market/orderbook?category=spot&symbol={binance_sym}&limit={lvl}"
                );
                let payload = get_json_with_agent(&agent, &url, "bybit orderbook")?;
                parse_bybit_book_json(instrument, &payload, elapsed_ms_u32(started), now_ms())
            })
        });
        let h_kraken = Some(scope.spawn(|| {
            let started = Instant::now();
            let agent = http_agent(3);
            let url = format!(
                "https://api.kraken.com/0/public/Depth?pair={kraken_pair}&count={lvl}"
            );
            let payload = get_json_with_agent(&agent, &url, "kraken depth")?;
            parse_kraken_book_json(instrument, &payload, elapsed_ms_u32(started), now_ms())
        }));
        let h_coinbase = Some(scope.spawn(|| {
            let started = Instant::now();
            let agent = http_agent(3);
            let url = format!(
                "https://api.exchange.coinbase.com/products/{coinbase_product}/book?level=2"
            );
            let payload = get_json_with_agent(&agent, &url, "coinbase book")?;
            parse_coinbase_book_json(instrument, &payload, lvl, elapsed_ms_u32(started), now_ms())
        }));

        for handle in [h_okx, h_bybit, h_kraken, h_coinbase].into_iter().flatten() {
            if let Ok(Ok(book)) = handle.join() {
                books.push(book);
            }
        }
    });
    books
}

fn parse_binance_agg_trades_json(payload: &Value) -> GalerResult<Vec<LiveTradeTick>> {
    let rows = payload
        .as_array()
        .ok_or_else(|| GalerError::Network("binance aggTrades payload is not an array".to_owned()))?;
    let mut trades = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(id_val) = row.get("a") else {
            continue;
        };
        let id = if let Some(n) = id_val.as_i64() {
            n.to_string()
        } else if let Some(n) = id_val.as_u64() {
            n.to_string()
        } else if let Some(s) = id_val.as_str() {
            s.to_owned()
        } else {
            continue;
        };
        let Some(price) = row.get("p").and_then(json_f64).filter(|p| *p > 0.0) else {
            continue;
        };
        let Some(quantity) = row.get("q").and_then(json_f64).filter(|q| *q >= 0.0) else {
            continue;
        };
        let is_buyer_maker = row.get("m").and_then(Value::as_bool).unwrap_or(false);
        let Some(timestamp_ms) = row.get("T").and_then(json_i64) else {
            continue;
        };
        trades.push(LiveTradeTick {
            id,
            price,
            quantity,
            is_buyer_maker,
            timestamp_ms,
            venue: "binance".to_owned(),
        });
    }
    if trades.is_empty() {
        return Err(GalerError::Network(
            "binance aggTrades produced zero valid ticks".to_owned(),
        ));
    }
    Ok(trades)
}

fn parse_okx_trades_json(payload: &Value) -> GalerResult<Vec<LiveTradeTick>> {
    if let Some(code) = payload.get("code").and_then(Value::as_str)
        && code != "0"
    {
        return Err(GalerError::Network(format!(
            "okx trades error code {code}"
        )));
    }
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("okx trades missing data array".to_owned()))?;
    let mut trades = Vec::with_capacity(rows.len());
    for row in rows.iter().rev() {
        let Some(id) = row.get("tradeId").and_then(Value::as_str) else {
            continue;
        };
        let Some(price) = row.get("px").and_then(json_f64).filter(|p| *p > 0.0) else {
            continue;
        };
        let Some(quantity) = row.get("sz").and_then(json_f64).filter(|q| *q >= 0.0) else {
            continue;
        };
        let side = row.get("side").and_then(Value::as_str).unwrap_or("buy");
        let is_buyer_maker = side.eq_ignore_ascii_case("sell");
        let Some(timestamp_ms) = row.get("ts").and_then(json_i64) else {
            continue;
        };
        trades.push(LiveTradeTick {
            id: id.to_owned(),
            price,
            quantity,
            is_buyer_maker,
            timestamp_ms,
            venue: "okx".to_owned(),
        });
    }
    if trades.is_empty() {
        return Err(GalerError::Network(
            "okx trades produced zero valid ticks".to_owned(),
        ));
    }
    Ok(trades)
}

/// Fetches real live public aggregated trades from Binance with automatic OKX fallback.
pub fn fetch_live_agg_trades(
    instrument: &InstrumentId,
    limit: usize,
) -> GalerResult<Vec<LiveTradeTick>> {
    if !is_crypto_instrument(instrument) {
        return Err(GalerError::Network(format!(
            "live trades tape is only supported for crypto instruments: {instrument}"
        )));
    }
    let clamped = limit.clamp(1, 500);
    let agent = http_agent(4);
    let binance_sym = normalize_binance_symbol(instrument);
    let binance_path = format!(
        "/api/v3/aggTrades?symbol={binance_sym}&limit={clamped}"
    );
    let binance_err = match get_binance_spot_json_with_agent(&agent, &binance_path, "binance aggTrades")
        .and_then(|v| parse_binance_agg_trades_json(&v))
    {
        Ok(trades) => return Ok(trades),
        Err(e) => e,
    };

    let okx_inst = normalize_okx_inst_id(instrument);
    let okx_url = format!(
        "https://www.okx.com/api/v5/market/trades?instId={okx_inst}&limit={clamped}"
    );
    match get_json_with_agent(&agent, &okx_url, "okx trades")
        .and_then(|v| parse_okx_trades_json(&v))
    {
        Ok(trades) => Ok(trades),
        Err(okx_err) => Err(GalerError::Network(format!(
            "live trades failed for {instrument}: binance=({binance_err}), okx=({okx_err})"
        ))),
    }
}

fn parse_binance_24h_tickers_json(
    instruments: &[InstrumentId],
    payload: &Value,
) -> GalerResult<Vec<QuoteTick>> {
    let entries: Vec<&Value> = if let Some(arr) = payload.as_array() {
        arr.iter().collect()
    } else if payload.is_object() && payload.get("symbol").is_some() {
        vec![payload]
    } else {
        return Err(GalerError::Network(
            "binance 24hr ticker payload is not an array or ticker object".to_owned(),
        ));
    };

    let mut by_symbol: BTreeMap<String, (f64, f64, f64, f64, f64, i64)> = BTreeMap::new();
    for item in entries {
        let Some(sym) = item.get("symbol").and_then(Value::as_str) else {
            continue;
        };
        let Some(last) = item.get("lastPrice").and_then(json_f64).filter(|p| *p > 0.0) else {
            continue;
        };
        let raw_bid = item.get("bidPrice").and_then(json_f64).unwrap_or(0.0);
        let raw_ask = item.get("askPrice").and_then(json_f64).unwrap_or(0.0);
        let bid = if raw_bid > 0.0 {
            raw_bid
        } else {
            last * 0.9999
        };
        let ask = if raw_ask > 0.0 {
            raw_ask
        } else {
            last * 1.0001
        };
        let change_pct = item
            .get("priceChangePercent")
            .and_then(json_f64)
            .unwrap_or(0.0);
        let quote_volume = item
            .get("quoteVolume")
            .and_then(json_f64)
            .unwrap_or(0.0)
            .max(0.0);
        let close_time = item
            .get("closeTime")
            .and_then(json_i64)
            .unwrap_or_else(now_ms);
        by_symbol.insert(
            sym.to_uppercase(),
            (last, bid, ask, change_pct, quote_volume, close_time),
        );
    }

    let mut quotes = Vec::new();
    for inst in instruments {
        if !is_crypto_instrument(inst) {
            continue;
        }
        let key = normalize_binance_symbol(inst);
        if let Some(&(last, bid, ask, change_pct, volume_24h, timestamp_ms)) = by_symbol.get(&key) {
            quotes.push(QuoteTick {
                id: inst.clone(),
                last,
                bid,
                ask,
                change_pct,
                volume_24h,
                timestamp_ms,
            });
        }
    }
    Ok(quotes)
}

fn parse_okx_24h_tickers_json(
    instruments: &[InstrumentId],
    payload: &Value,
) -> GalerResult<Vec<QuoteTick>> {
    if let Some(code) = payload.get("code").and_then(Value::as_str)
        && code != "0"
    {
        return Err(GalerError::Network(format!(
            "okx tickers error code {code}"
        )));
    }
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| GalerError::Network("okx tickers missing data array".to_owned()))?;

    let mut by_inst: BTreeMap<String, (f64, f64, f64, f64, f64, i64)> = BTreeMap::new();
    for item in rows {
        let Some(inst_id) = item.get("instId").and_then(Value::as_str) else {
            continue;
        };
        let Some(last) = item.get("last").and_then(json_f64).filter(|p| *p > 0.0) else {
            continue;
        };
        let raw_bid = item.get("bidPx").and_then(json_f64).unwrap_or(0.0);
        let raw_ask = item.get("askPx").and_then(json_f64).unwrap_or(0.0);
        let bid = if raw_bid > 0.0 {
            raw_bid
        } else {
            last * 0.9999
        };
        let ask = if raw_ask > 0.0 {
            raw_ask
        } else {
            last * 1.0001
        };
        let open_24h = item.get("open24h").and_then(json_f64).unwrap_or(0.0);
        let change_pct = if open_24h > 0.0 {
            ((last - open_24h) / open_24h) * 100.0
        } else {
            0.0
        };
        let volume_24h = item
            .get("volCcy24h")
            .and_then(json_f64)
            .unwrap_or(0.0)
            .max(0.0);
        let ts = item.get("ts").and_then(json_i64).unwrap_or_else(now_ms);
        by_inst.insert(
            inst_id.to_uppercase(),
            (last, bid, ask, change_pct, volume_24h, ts),
        );
    }

    let mut quotes = Vec::new();
    for inst in instruments {
        if !is_crypto_instrument(inst) {
            continue;
        }
        let key = normalize_okx_inst_id(inst);
        if let Some(&(last, bid, ask, change_pct, volume_24h, timestamp_ms)) = by_inst.get(&key) {
            quotes.push(QuoteTick {
                id: inst.clone(),
                last,
                bid,
                ask,
                change_pct,
                volume_24h,
                timestamp_ms,
            });
        }
    }
    Ok(quotes)
}

/// Fetches real live batch 24h crypto ticker quotes in a single Binance REST call (with OKX fallback).
pub fn fetch_live_24h_quotes(instruments: &[InstrumentId]) -> Vec<QuoteTick> {
    let mut seen = BTreeSet::new();
    let mut unique_symbols = Vec::new();
    for inst in instruments {
        if is_crypto_instrument(inst) {
            let sym = normalize_binance_symbol(inst);
            if seen.insert(sym.clone()) {
                unique_symbols.push(sym);
            }
        }
    }
    if unique_symbols.is_empty() {
        return Vec::new();
    }

    let agent = http_agent(5);
    let mut out = Vec::new();
    for chunk in unique_symbols.chunks(100) {
        let Ok(json_array) = serde_json::to_string(chunk) else {
            continue;
        };
        let encoded = percent_encode_query_value(&json_array);
        let path = format!("/api/v3/ticker/24hr?symbols={encoded}");
        if let Ok(payload) = get_binance_spot_json_with_agent(&agent, &path, "binance 24hr ticker")
            && let Ok(mut batch) = parse_binance_24h_tickers_json(instruments, &payload)
        {
            out.append(&mut batch);
        }
    }
    if !out.is_empty() {
        return out;
    }

    let okx_url = "https://www.okx.com/api/v5/market/tickers?instType=SPOT";
    if let Ok(payload) = get_json_with_agent(&agent, okx_url, "okx spot tickers")
        && let Ok(quotes) = parse_okx_24h_tickers_json(instruments, &payload)
    {
        return quotes;
    }

    Vec::new()
}

fn venue_display_name(venue_id: &str) -> String {
    match venue_id.to_lowercase().as_str() {
        "binance" => "Binance".to_owned(),
        "okx" => "OKX".to_owned(),
        "bybit" => "Bybit".to_owned(),
        "kraken" => "Kraken".to_owned(),
        "coinbase" => "Coinbase".to_owned(),
        "hyperliquid" => "Hyperliquid".to_owned(),
        other => other.to_uppercase(),
    }
}

fn format_source_label(kline_source: Option<&str>, books: &[VenueBook]) -> String {
    if kline_source.is_none() && books.is_empty() {
        return "Offline Deterministic".to_owned();
    }
    let mut names: Vec<String> = Vec::new();
    for book in books {
        let label = venue_display_name(book.venue.as_str());
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&label)) {
            names.push(label);
        }
    }
    if let Some(src) = kline_source
        && !names.iter().any(|n| n.eq_ignore_ascii_case(src))
    {
        if books.is_empty() {
            names.insert(0, src.to_owned());
        } else {
            names.push(src.to_owned());
        }
    }
    if names.is_empty() {
        "Offline Deterministic".to_owned()
    } else {
        format!("Live · {}", names.join(" + "))
    }
}

/// Orchestrated parallel live market-data snapshot combining klines, multi-venue L2 books,
/// public trades tape, and an NBBO-adjusted live quote tick.
pub fn fetch_live_instrument_snapshot(
    instrument: &InstrumentId,
    timeframe: Timeframe,
    limit: usize,
) -> LiveVenueFeedSnapshot {
    let mut kline_result: Option<(BarSeries, &'static str)> = None;
    let mut books: Vec<VenueBook> = Vec::new();
    let mut trades: Vec<LiveTradeTick> = Vec::new();

    std::thread::scope(|scope| {
        let h_klines = scope.spawn(|| fetch_live_klines_with_source(instrument, timeframe, limit));
        let h_books = scope.spawn(|| fetch_live_multi_venue_books(instrument, 20));
        let h_trades = scope.spawn(|| fetch_live_agg_trades(instrument, 50));

        if let Ok(Ok(res)) = h_klines.join() {
            kline_result = Some(res);
        }
        if let Ok(Ok(live_books)) = h_books.join() {
            books = live_books;
        }
        if let Ok(Ok(live_trades)) = h_trades.join() {
            trades = live_trades;
        }
    });

    let (series, kline_source) = match kline_result {
        Some((s, src)) => (Some(s), Some(src)),
        None => (None, None),
    };

    let nbbo = if books.is_empty() {
        None
    } else {
        let mut agg = LiquidityAggregator::new();
        for book in &books {
            agg.upsert_book(book.clone());
        }
        agg.nbbo(instrument).ok()
    };

    let mut quote = series.as_ref().and_then(quote_from_series);
    if let Some(nbbo_snap) = nbbo {
        if let Some(ref mut q) = quote {
            q.bid = nbbo_snap.best_bid;
            q.ask = nbbo_snap.best_ask;
        } else {
            let last = trades
                .last()
                .map_or(nbbo_snap.mid_price, |tick| tick.price);
            let ts = books
                .iter()
                .map(|b| b.timestamp_ms)
                .max()
                .unwrap_or_else(now_ms);
            quote = Some(QuoteTick {
                id: instrument.clone(),
                last,
                bid: nbbo_snap.best_bid,
                ask: nbbo_snap.best_ask,
                change_pct: 0.0,
                volume_24h: 0.0,
                timestamp_ms: ts,
            });
        }
    }

    let live = series.is_some() || !books.is_empty();
    let source_label = format_source_label(kline_source, &books);

    LiveVenueFeedSnapshot {
        instrument: instrument.clone(),
        timeframe,
        series,
        books,
        trades,
        quote,
        source_label,
        live,
    }
}

type BinancePairCache = Mutex<Option<(Instant, Vec<(String, f64)>)>>;
static BINANCE_PAIR_CACHE: OnceLock<BinancePairCache> = OnceLock::new();
const BINANCE_PAIR_CACHE_TTL: Duration = Duration::from_secs(300);

fn binance_quote_split(symbol: &str) -> Option<(&str, &str, &'static str)> {
    if let Some(base) = symbol.strip_suffix("USDT")
        && !base.is_empty()
    {
        return Some((base, "USDT", "Tether"));
    }
    if let Some(base) = symbol.strip_suffix("USDC")
        && !base.is_empty()
    {
        return Some((base, "USDC", "USD Coin"));
    }
    if let Some(base) = symbol.strip_suffix("BTC")
        && !base.is_empty()
    {
        return Some((base, "BTC", "Bitcoin"));
    }
    None
}

fn parse_binance_ticker_prices(payload: &Value) -> Vec<(String, f64)> {
    let Some(rows) = payload.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(sym) = row.get("symbol").and_then(Value::as_str) else {
            continue;
        };
        let Some(price) = row.get("price").and_then(json_f64).filter(|p| *p > 0.0) else {
            continue;
        };
        let clean_sym = sym.trim().to_uppercase();
        if !clean_sym.is_empty() {
            out.push((clean_sym, price));
        }
    }
    out
}

fn match_binance_pairs(
    pairs: &[(String, f64)],
    query: &str,
    max_results: usize,
) -> Vec<SymbolInfo> {
    let q_upper = query.trim().to_uppercase();
    let clean_q = q_upper
        .rsplit_once(':')
        .map_or(q_upper.as_str(), |(_, rhs)| rhs)
        .replace(['/', '-', '_', ' '], "");
    if clean_q.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let mut ranked: Vec<(u8, usize, &str, &str, &'static str, f64)> = Vec::new();
    for (sym, price) in pairs {
        let Some((base, quote, quote_name)) = binance_quote_split(sym) else {
            continue;
        };
        if !sym.contains(&clean_q) {
            continue;
        }
        let rank = if sym == &clean_q || (base == clean_q && quote == "USDT") {
            0
        } else if base == clean_q && quote == "USDC" {
            1
        } else if base == clean_q && quote == "BTC" {
            2
        } else if base.starts_with(&clean_q) && quote == "USDT" {
            3
        } else if base.starts_with(&clean_q) {
            4
        } else if quote == "USDT" {
            5
        } else {
            6
        };
        ranked.push((rank, sym.len(), sym.as_str(), base, quote_name, *price));
    }

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(b.2)));
    ranked.truncate(max_results);

    let dir = default_symbol_directory().unwrap_or_default();
    let mut out = Vec::with_capacity(ranked.len());
    for (_, _, sym, base, quote_name, price) in ranked {
        let Ok(id) = InstrumentId::new(format!("BINANCE:{sym}")) else {
            continue;
        };
        let Ok(venue) = VenueId::new("binance") else {
            continue;
        };
        let name = dir
            .iter()
            .find(|d| d.id == id)
            .map_or_else(|| format!("{base} / {quote_name}"), |d| d.name.clone());
        out.push(SymbolInfo {
            id,
            ticker: sym.to_owned(),
            name,
            asset_class: AssetClass::Crypto,
            venue,
            base_price: price,
        });
    }
    out
}

fn fetch_or_refresh_binance_pairs() -> Vec<(String, f64)> {
    let cache = BINANCE_PAIR_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((fetched_at, ref pairs)) = *guard
            && fetched_at.elapsed() < BINANCE_PAIR_CACHE_TTL
            && !pairs.is_empty()
        {
            return pairs.clone();
        }
    }

    let agent = http_agent(3);
    if let Ok(payload) =
        get_binance_spot_json_with_agent(&agent, "/api/v3/ticker/price", "binance ticker price")
    {
        let parsed = parse_binance_ticker_prices(&payload);
        if !parsed.is_empty() {
            let mut guard = cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some((Instant::now(), parsed.clone()));
            return parsed;
        }
    }

    let guard = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .as_ref()
        .map(|(_, pairs)| pairs.clone())
        .unwrap_or_default()
}

fn sanitize_exchange_code(raw: &str) -> String {
    let upper = raw.trim().to_uppercase();
    match upper.as_str() {
        "NMS" | "NGM" | "NCM" | "NASDAQ" => "NASDAQ".to_owned(),
        "NYQ" | "NYSE" => "NYSE".to_owned(),
        _ => {
            let cleaned: String = upper
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(16)
                .collect();
            if cleaned.is_empty() {
                "GLOBAL".to_owned()
            } else {
                cleaned
            }
        }
    }
}

fn parse_yahoo_search_quotes(payload: &Value) -> Vec<SymbolInfo> {
    let Some(quotes) = payload.get("quotes").and_then(Value::as_array) else {
        return Vec::new();
    };
    let dir = default_symbol_directory().unwrap_or_default();
    let mut out = Vec::with_capacity(quotes.len());
    let mut seen = BTreeSet::new();

    for item in quotes {
        let Some(raw_sym) = item
            .get("symbol")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(quote_type) = item.get("quoteType").and_then(Value::as_str) else {
            continue;
        };
        let raw_exchange = item.get("exchange").and_then(Value::as_str).unwrap_or("");
        let display_name = item
            .get("longname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("shortname")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });

        let mapped: Option<(String, String, AssetClass, String)> =
            match quote_type.trim().to_uppercase().as_str() {
                "EQUITY" => {
                    let ex = sanitize_exchange_code(raw_exchange);
                    let sym: String = raw_sym
                        .to_uppercase()
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                        .collect();
                    if sym.is_empty() {
                        None
                    } else {
                        let venue = ex.to_lowercase();
                        Some((format!("{ex}:{sym}"), sym, AssetClass::Stocks, venue))
                    }
                }
                "ETF" => {
                    let ex = sanitize_exchange_code(raw_exchange);
                    let sym: String = raw_sym
                        .to_uppercase()
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                        .collect();
                    if sym.is_empty() {
                        None
                    } else {
                        let venue = ex.to_lowercase();
                        Some((format!("{ex}:{sym}"), sym, AssetClass::Etfs, venue))
                    }
                }
                "CRYPTOCURRENCY" => {
                    let upper = raw_sym.to_uppercase();
                    if let Some(base) = upper
                        .strip_suffix("-USD")
                        .or_else(|| upper.strip_suffix("-USDT"))
                    {
                        let clean_base: String = base
                            .chars()
                            .filter(char::is_ascii_alphanumeric)
                            .collect();
                        if clean_base.is_empty() {
                            None
                        } else {
                            let ticker = format!("{clean_base}USDT");
                            Some((
                                format!("BINANCE:{ticker}"),
                                ticker,
                                AssetClass::Crypto,
                                "binance".to_owned(),
                            ))
                        }
                    } else {
                        let clean_sym: String = upper
                            .chars()
                            .filter(char::is_ascii_alphanumeric)
                            .collect();
                        if clean_sym.is_empty() {
                            None
                        } else {
                            Some((
                                format!("COINBASE:{clean_sym}"),
                                clean_sym,
                                AssetClass::Crypto,
                                "coinbase".to_owned(),
                            ))
                        }
                    }
                }
                "CURRENCY" => {
                    let upper = raw_sym.to_uppercase();
                    let stripped = upper.strip_suffix("=X").unwrap_or(&upper);
                    let clean: String = stripped
                        .chars()
                        .filter(char::is_ascii_alphanumeric)
                        .collect();
                    if clean.is_empty() {
                        None
                    } else {
                        let pair = if clean.len() == 3 {
                            format!("USD{clean}")
                        } else {
                            clean
                        };
                        Some((
                            format!("FX:{pair}"),
                            pair,
                            AssetClass::Forex,
                            "lmax".to_owned(),
                        ))
                    }
                }
                "FUTURE" => {
                    let upper = raw_sym.to_uppercase();
                    let mapped_ticker = match upper.as_str() {
                        "GC=F" => Some("XAUUSD".to_owned()),
                        "SI=F" => Some("XAGUSD".to_owned()),
                        "CL=F" => Some("USOIL".to_owned()),
                        "BZ=F" => Some("UKOIL".to_owned()),
                        "NG=F" => Some("NATGAS".to_owned()),
                        other => {
                            let base = other.strip_suffix("=F").unwrap_or(other);
                            let clean: String = base
                                .chars()
                                .filter(char::is_ascii_alphanumeric)
                                .collect();
                            (!clean.is_empty()).then_some(clean)
                        }
                    };
                    mapped_ticker.map(|ticker| {
                        (
                            format!("COMMODITY:{ticker}"),
                            ticker,
                            AssetClass::Commodities,
                            "cme".to_owned(),
                        )
                    })
                }
                _ => None,
            };

        let Some((id_str, ticker, asset_class, venue_str)) = mapped else {
            continue;
        };
        let Ok(id) = InstrumentId::new(&id_str) else {
            continue;
        };
        if !seen.insert(id.as_str().to_owned()) {
            continue;
        }
        let Ok(venue) = VenueId::new(&venue_str).or_else(|_| VenueId::new("yahoo")) else {
            continue;
        };
        let dir_match = dir.iter().find(|d| d.id == id || d.ticker == ticker);
        let name = display_name
            .map(str::to_owned)
            .or_else(|| dir_match.map(|d| d.name.clone()))
            .unwrap_or_else(|| ticker.clone());
        let base_price = dir_match.map_or(0.0, |d| d.base_price);

        out.push(SymbolInfo {
            id,
            ticker,
            name,
            asset_class,
            venue,
            base_price,
        });
    }
    out
}

/// Searches global symbols across live Binance spot pairs (5-minute cached) and Yahoo Finance Search.
///
/// Merges and deduplicates crypto, equities, ETFs, FX, and commodities results, falling back to
/// `search_symbols(query, None)` when offline.
pub fn fetch_live_symbol_search(query: &str) -> Vec<SymbolInfo> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return search_symbols("", None).unwrap_or_default();
    }

    let mut binance_results: Vec<SymbolInfo> = Vec::new();
    let mut yahoo_results: Vec<SymbolInfo> = Vec::new();

    std::thread::scope(|scope| {
        let h_binance = scope.spawn(|| {
            let pairs = fetch_or_refresh_binance_pairs();
            match_binance_pairs(&pairs, trimmed, 12)
        });
        let h_yahoo = scope.spawn(|| {
            let encoded = percent_encode_query_value(trimmed);
            let url = format!(
                "https://query2.finance.yahoo.com/v1/finance/search?q={encoded}&quotesCount=10&newsCount=0"
            );
            let agent = http_agent(3);
            match get_json_with_agent(&agent, &url, "yahoo finance search") {
                Ok(payload) => parse_yahoo_search_quotes(&payload),
                Err(_) => Vec::new(),
            }
        });

        if let Ok(res) = h_binance.join() {
            binance_results = res;
        }
        if let Ok(res) = h_yahoo.join() {
            yahoo_results = res;
        }
    });

    let mut merged = Vec::with_capacity(binance_results.len() + yahoo_results.len());
    let mut seen_ids = BTreeSet::new();
    let q_upper = trimmed.to_uppercase();
    let q_clean = q_upper
        .rsplit_once(':')
        .map_or(q_upper.as_str(), |(_, rhs)| rhs)
        .replace(['/', '-', '_', ' '], "");

    for item in binance_results.into_iter().chain(yahoo_results) {
        if seen_ids.insert(item.id.as_str().to_owned()) {
            merged.push(item);
        }
    }

    if merged.is_empty() {
        return search_symbols(trimmed, None).unwrap_or_default();
    }

    merged.sort_by_key(|item| {
        let ticker_up = item.ticker.to_uppercase();
        let base_match = binance_quote_split(&ticker_up)
            .is_some_and(|(base, quote, _)| base == q_clean && quote == "USDT");
        if ticker_up == q_clean || base_match {
            0_u8
        } else if ticker_up.starts_with(&q_clean) {
            1_u8
        } else if ticker_up.contains(&q_clean) {
            2_u8
        } else {
            3_u8
        }
    });

    merged
}

/// Deterministic market & liquidity headline for a ticker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickerHeadline {
    pub id: String,
    pub title: String,
    pub source: String,
    pub published_ago: String,
    pub sentiment: String,
    pub symbol: String,
}

/// Rich instrument profile & cross-venue mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolProfile {
    pub symbol: String,
    pub name: String,
    pub sector: String,
    pub market_cap: String,
    pub volume_24h: String,
    pub high_52w: f64,
    pub low_52w: f64,
    pub also_trades_as: Vec<(String, String)>,
}

fn is_asset_class_tag(part: &str) -> bool {
    matches!(
        part,
        "CRYPTO"
            | "STOCKS"
            | "STOCK"
            | "EQUITY"
            | "EQUITIES"
            | "FOREX"
            | "FX"
            | "ETF"
            | "ETFS"
            | "COMMODITY"
            | "COMMODITIES"
            | "INDEX"
            | "INDICES"
            | "BOND"
            | "BONDS"
            | "TREASURY"
            | "ECONOMICS"
            | "FRED"
    )
}

fn normalize_symbol_parts(raw: &str) -> (String, String, Option<AssetClass>) {
    let trimmed = raw.trim().to_uppercase();
    if trimmed.is_empty() {
        return (
            "BINANCE:BTCUSDT".to_owned(),
            "BTCUSDT".to_owned(),
            Some(AssetClass::Crypto),
        );
    }
    if let Some((left, right)) = trimmed.split_once(':') {
        if is_asset_class_tag(right) && !is_asset_class_tag(left) {
            let class = match right {
                "CRYPTO" => Some(AssetClass::Crypto),
                "STOCKS" | "STOCK" | "EQUITY" | "EQUITIES" => Some(AssetClass::Stocks),
                "FOREX" | "FX" => Some(AssetClass::Forex),
                "ETF" | "ETFS" | "INDEX" | "INDICES" | "BOND" | "BONDS" | "TREASURY" => {
                    Some(AssetClass::Etfs)
                }
                "COMMODITY" | "COMMODITIES" => Some(AssetClass::Commodities),
                _ => None,
            };
            return (left.to_owned(), left.to_owned(), class);
        }
        let class = match left {
            "BINANCE"
            | "BINANCE_PERP"
            | "BINANCE.US"
            | "COINBASE"
            | "OKX"
            | "KRAKEN"
            | "BYBIT"
            | "HYPERLIQUID" => Some(AssetClass::Crypto),
            "NASDAQ" | "NYSE" | "AMEX" | "ARCA" | "BATS" | "EDGX" => Some(AssetClass::Stocks),
            "FX" | "FOREX" | "LMAX" | "OANDA" => Some(AssetClass::Forex),
            "COMMODITY" | "COMMODITIES" | "CME" | "COMEX" | "NYMEX" => {
                Some(AssetClass::Commodities)
            }
            "INDEX" | "INDICES" | "BOND" | "BONDS" | "TREASURY" => Some(AssetClass::Etfs),
            _ => None,
        };
        return (trimmed.clone(), right.to_owned(), class);
    }
    (trimmed.clone(), trimmed, None)
}

fn find_directory_match(raw: &str) -> Option<SymbolInfo> {
    let (canonical, ticker, _) = normalize_symbol_parts(raw);
    let dir = default_symbol_directory().ok()?;
    dir.iter()
        .find(|s| s.id.as_str() == canonical)
        .or_else(|| dir.iter().find(|s| s.ticker == ticker))
        .cloned()
}

fn round_price(value: f64, reference: f64) -> f64 {
    let factor = if reference < 10.0 { 10_000.0 } else { 100.0 };
    (value * factor).round() / factor
}

/// Returns 4 realistic deterministic market & liquidity headlines tailored to the ticker.
pub fn ticker_headlines(symbol: &str) -> Vec<TickerHeadline> {
    let (canonical, ticker, inferred_class) = normalize_symbol_parts(symbol);
    let matched = find_directory_match(symbol);
    let asset_class = matched
        .as_ref()
        .map(|m| m.asset_class)
        .or(inferred_class)
        .unwrap_or(AssetClass::Crypto);
    let display_symbol = matched
        .as_ref()
        .map(|m| m.id.as_str().to_owned())
        .unwrap_or(canonical);
    let slug: String = ticker
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let slug = if slug.is_empty() {
        "market".to_owned()
    } else {
        slug
    };

    let entries: [(&str, &str, &str, &str); 4] = match asset_class {
        AssetClass::Crypto => [
            (
                "Cross-venue spot depth expands as NBBO spread compresses below 2.5 bps",
                "Kaiko Liquidity Desk",
                "11m ago",
                "bullish",
            ),
            (
                "Perpetual funding stabilizes while institutional TWAP bids absorb intraday dips",
                "GALER Market Structure",
                "42m ago",
                "bullish",
            ),
            (
                "Options dealers adjust gamma hedges around key round-number liquidity clusters",
                "Amberdata Research",
                "2h ago",
                "neutral",
            ),
            (
                "Multi-exchange arbitrage flows rebalance inventory across Binance, Coinbase, and OKX",
                "Bloomberg Crypto",
                "5h ago",
                "neutral",
            ),
        ],
        AssetClass::Stocks => [
            (
                "Institutional block volume accelerates above 20-day average in regular session",
                "Bloomberg Markets",
                "14m ago",
                "bullish",
            ),
            (
                "EDGX and NASDAQ top-of-book liquidity tightens ahead of macro data release",
                "Reuters Equities",
                "51m ago",
                "neutral",
            ),
            (
                "Quantitative momentum desks lift upside call skew on resilient earnings revisions",
                "WSJ Markets",
                "2h ago",
                "bullish",
            ),
            (
                "Dark-pool midpoint prints cluster near session VWAP as volatility cools",
                "GALER Equity Desk",
                "4h ago",
                "neutral",
            ),
        ],
        AssetClass::Etfs => [
            (
                "Primary market creations drive net institutional inflows across benchmark baskets",
                "Bloomberg ETF Desk",
                "18m ago",
                "bullish",
            ),
            (
                "Market makers tighten bid-ask spreads as index arbitrage efficiency improves",
                "Financial Times",
                "1h ago",
                "neutral",
            ),
            (
                "Zero-DTE options hedging anchors intraday range near volume point of control",
                "Reuters Markets",
                "3h ago",
                "neutral",
            ),
            (
                "Cross-asset volatility parity flows rotate into liquid index exposure",
                "GALER Quant Desk",
                "6h ago",
                "bullish",
            ),
        ],
        AssetClass::Forex => [
            (
                "London-New York overlap liquidity peaks with interbank spreads near session lows",
                "FXStreet Institutional",
                "9m ago",
                "neutral",
            ),
            (
                "Front-end sovereign yield differentials steer systematic carry rebalancing",
                "Reuters FX",
                "37m ago",
                "bullish",
            ),
            (
                "Corporate hedging flows cap intraday spikes near option barrier expiries",
                "Bloomberg FX",
                "2h ago",
                "neutral",
            ),
            (
                "Central bank policy repricing keeps implied volatility bid into weekly close",
                "GALER Macro Desk",
                "5h ago",
                "bearish",
            ),
        ],
        AssetClass::Commodities => [
            (
                "Physical and futures curve spreads reflect steady commercial restocking demand",
                "Reuters Commodities",
                "16m ago",
                "bullish",
            ),
            (
                "CME open interest climbs as macro funds hedge inflation and real-rate sensitivity",
                "Bloomberg Commodities",
                "55m ago",
                "bullish",
            ),
            (
                "Intraday order flow consolidates above session VWAP following inventory prints",
                "Platts Desk",
                "3h ago",
                "neutral",
            ),
            (
                "Systematic CTA trend models maintain core allocation amid firm spot basis",
                "GALER Macro Desk",
                "6h ago",
                "neutral",
            ),
        ],
    };

    entries
        .into_iter()
        .enumerate()
        .map(|(idx, (headline, source, published_ago, sentiment))| TickerHeadline {
            id: format!("hl-{slug}-{:02}", idx.saturating_add(1)),
            title: format!("{ticker}: {headline}"),
            source: source.to_owned(),
            published_ago: published_ago.to_owned(),
            sentiment: sentiment.to_owned(),
            symbol: display_symbol.clone(),
        })
        .collect()
}

fn yahoo_news_query_for_symbol(symbol: &str) -> String {
    let (canonical, ticker, inferred_class) = normalize_symbol_parts(symbol);
    if let Ok(inst) = InstrumentId::new(&canonical) {
        let is_crypto = is_crypto_instrument(&inst)
            || matches!(inferred_class, Some(AssetClass::Crypto));
        if is_crypto {
            let (base, _) = crypto_base_quote(&inst);
            return format!("{base}-USD");
        }
        return normalize_yahoo_symbol(&inst);
    }
    if matches!(inferred_class, Some(AssetClass::Crypto)) {
        let base = ticker
            .trim_end_matches("USDT")
            .trim_end_matches("USDC")
            .trim_end_matches("USD");
        if !base.is_empty() {
            return format!("{base}-USD");
        }
    }
    ticker
}

pub(crate) fn format_relative_age(published_secs: i64, now_secs: i64) -> String {
    let diff = now_secs.saturating_sub(published_secs).max(0);
    if diff < 60 {
        "just now".to_owned()
    } else if diff < 3_600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3_600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}

pub(crate) fn classify_headline_sentiment(title: &str) -> &'static str {
    let lower = title.to_lowercase();
    let mut bull: u32 = 0;
    let mut bear: u32 = 0;

    for phrase in [
        "all-time high",
        "record high",
        "price target raised",
        "beats estimates",
    ] {
        if lower.contains(phrase) {
            bull = bull.saturating_add(2);
        }
    }
    for phrase in [
        "sell-off",
        "price target cut",
        "misses estimates",
        "rate hike",
    ] {
        if lower.contains(phrase) {
            bear = bear.saturating_add(2);
        }
    }

    for token in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if matches!(
            token,
            "surge"
                | "surges"
                | "rally"
                | "rallies"
                | "soar"
                | "soars"
                | "jump"
                | "jumps"
                | "gain"
                | "gains"
                | "beat"
                | "beats"
                | "breakout"
                | "upgrade"
                | "upgraded"
                | "bull"
                | "bullish"
                | "outperform"
                | "growth"
                | "boom"
                | "inflow"
                | "inflows"
                | "buy"
                | "rebound"
                | "rebounds"
                | "climb"
                | "climbs"
                | "rise"
                | "rises"
                | "rising"
                | "tops"
                | "strong"
                | "approval"
                | "approved"
                | "boost"
                | "boosts"
                | "expands"
                | "higher"
        ) {
            bull = bull.saturating_add(1);
        } else if matches!(
            token,
            "drop"
                | "drops"
                | "fall"
                | "falls"
                | "falling"
                | "plunge"
                | "plunges"
                | "crash"
                | "crashes"
                | "slump"
                | "slumps"
                | "tumble"
                | "tumbles"
                | "selloff"
                | "miss"
                | "misses"
                | "downgrade"
                | "downgraded"
                | "bear"
                | "bearish"
                | "underperform"
                | "loss"
                | "losses"
                | "outflow"
                | "outflows"
                | "warning"
                | "lawsuit"
                | "probe"
                | "investigation"
                | "decline"
                | "declines"
                | "sink"
                | "sinks"
                | "lower"
                | "cut"
                | "cuts"
                | "fear"
                | "fears"
                | "risk"
                | "risks"
                | "weak"
                | "hack"
                | "ban"
                | "tariff"
                | "tariffs"
                | "recession"
                | "layoffs"
                | "liquidation"
                | "liquidations"
        ) {
            bear = bear.saturating_add(1);
        }
    }

    if bull > bear {
        "Bullish"
    } else if bear > bull {
        "Bearish"
    } else {
        "Neutral"
    }
}

fn parse_yahoo_news_items(
    payload: &Value,
    display_symbol: &str,
    now_secs: i64,
) -> Vec<TickerHeadline> {
    let Some(items) = payload.get("news").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let Some(title) = item
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let id = item
            .get("uuid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("yf-news-{}", idx.saturating_add(1)), str::to_owned);
        let source = item
            .get("publisher")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Yahoo Finance")
            .to_owned();
        let published_ago = item
            .get("providerPublishTime")
            .and_then(json_i64)
            .map_or_else(
                || "recent".to_owned(),
                |ts| format_relative_age(ts, now_secs),
            );
        let sentiment = classify_headline_sentiment(title).to_owned();

        out.push(TickerHeadline {
            id,
            title: title.to_owned(),
            source,
            published_ago,
            sentiment,
            symbol: display_symbol.to_owned(),
        });
    }
    out
}

fn yahoo_news_fallback_query_for_symbol(symbol: &str) -> Option<&'static str> {
    let (canonical, ticker, inferred_class) = normalize_symbol_parts(symbol);
    let base = if let Ok(inst) = InstrumentId::new(&canonical) {
        let is_crypto =
            is_crypto_instrument(&inst) || matches!(inferred_class, Some(AssetClass::Crypto));
        if !is_crypto {
            return None;
        }
        crypto_base_quote(&inst).0
    } else if matches!(inferred_class, Some(AssetClass::Crypto)) {
        ticker
            .trim_end_matches("USDT")
            .trim_end_matches("USDC")
            .trim_end_matches("USD")
            .to_owned()
    } else {
        return None;
    };
    match base.as_str() {
        "BTC" | "XBT" => Some("Bitcoin"),
        "ETH" => Some("Ethereum"),
        "SOL" => Some("Solana"),
        "XRP" => Some("XRP"),
        "LINK" => Some("Chainlink"),
        "BNB" => Some("Binance"),
        "AVAX" => Some("Avalanche"),
        "DOGE" => Some("Dogecoin"),
        "ADA" => Some("Cardano"),
        _ => None,
    }
}

/// Fetches real live ticker headlines via Yahoo Finance's public news search API.
///
/// Falls back to deterministic `ticker_headlines(symbol)` only if HTTP fails or returns 0 news items.
pub fn fetch_live_ticker_news(symbol: &str) -> Vec<TickerHeadline> {
    let (canonical, _, _) = normalize_symbol_parts(symbol);
    let display_symbol = find_directory_match(symbol)
        .map(|m| m.id.as_str().to_owned())
        .unwrap_or(canonical);
    let query = yahoo_news_query_for_symbol(symbol);
    let agent = http_agent(3);

    let fetch_for_query = |q: &str| -> Option<Vec<TickerHeadline>> {
        let encoded = percent_encode_query_value(q);
        let url = format!(
            "https://query2.finance.yahoo.com/v1/finance/search?q={encoded}&quotesCount=1&newsCount=6"
        );
        let payload = get_json_with_agent(&agent, &url, "yahoo finance news").ok()?;
        let items = parse_yahoo_news_items(&payload, &display_symbol, now_ms() / 1_000);
        (!items.is_empty()).then_some(items)
    };

    if let Some(headlines) = fetch_for_query(&query) {
        return headlines;
    }
    if let Some(fallback_q) = yahoo_news_fallback_query_for_symbol(symbol)
        && let Some(headlines) = fetch_for_query(fallback_q)
    {
        return headlines;
    }
    ticker_headlines(symbol)
}

/// Builds a rich deterministic instrument profile & cross-venue mapping.
pub fn symbol_profile(symbol: &str, last_price: f64) -> SymbolProfile {
    let (canonical, ticker, inferred_class) = normalize_symbol_parts(symbol);
    let matched = find_directory_match(symbol);
    let effective_price = if last_price.is_finite() && last_price > 0.0 {
        last_price
    } else if let Some(ref m) = matched {
        m.base_price
    } else {
        100.0
    };
    let asset_class = matched
        .as_ref()
        .map(|m| m.asset_class)
        .or(inferred_class)
        .unwrap_or(AssetClass::Crypto);
    let canonical_symbol = matched
        .as_ref()
        .map(|m| m.id.as_str().to_owned())
        .unwrap_or(canonical);
    let name = matched
        .as_ref()
        .map(|m| m.name.clone())
        .unwrap_or_else(|| format!("{ticker} Global Instrument"));

    let (sector, market_cap, volume_24h, high_mult, low_mult) = match ticker.as_str() {
        "BTCUSDT" | "BTCUSD" => ("Layer 1 Digital Asset", "$1.88T", "$48.2B", 1.18, 0.56),
        "ETHUSDT" | "ETHUSD" => ("Smart Contract Layer 1", "$412.0B", "$21.6B", 1.24, 0.61),
        "SOLUSDT" | "SOLUSD" => ("High-Throughput Layer 1", "$104.5B", "$6.8B", 1.28, 0.48),
        "XRPUSDT" => ("Cross-Border Settlement", "$138.4B", "$8.4B", 1.32, 0.35),
        "BNBUSDT" => ("Exchange Infrastructure L1", "$103.8B", "$2.9B", 1.19, 0.58),
        "DOGEUSDT" => ("Community Digital Asset", "$58.1B", "$5.4B", 1.38, 0.32),
        "PEPEUSDT" => ("Meme & Social Liquidity", "$9.6B", "$3.2B", 1.45, 0.28),
        "AVAXUSDT" => ("Subnet Smart Contract L1", "$19.8B", "$1.4B", 1.34, 0.49),
        "NVDA" => ("Semiconductors & AI Compute", "$3.49T", "$34.8B", 1.15, 0.52),
        "AAPL" => ("Consumer Technology", "$3.76T", "$14.2B", 1.11, 0.71),
        "MSFT" => ("Cloud & Enterprise Software", "$3.32T", "$11.6B", 1.12, 0.78),
        "TSLA" => ("Automotive, Autonomy & Energy", "$1.39T", "$28.5B", 1.22, 0.42),
        "META" => ("Interactive Media & AI", "$1.56T", "$10.9B", 1.14, 0.64),
        "AMZN" => ("Cloud Infrastructure & Retail", "$2.39T", "$12.4B", 1.13, 0.68),
        "SPY" => ("US Large-Cap Index ETF", "$628.0B", "$31.2B", 1.09, 0.81),
        "QQQ" => ("Nasdaq-100 Index ETF", "$316.0B", "$22.4B", 1.11, 0.77),
        "IWM" => ("US Small-Cap Index ETF", "$76.4B", "$7.8B", 1.14, 0.76),
        "EURUSD" => ("G10 Spot FX", "Spot Interbank FX", "$1.42T", 1.07, 0.94),
        "USDJPY" => ("G10 Spot FX", "Spot Interbank FX", "$890B", 1.08, 0.91),
        "GBPUSD" => ("G10 Spot FX", "Spot Interbank FX", "$640B", 1.07, 0.93),
        "XAUUSD" => ("Precious Metals", "$17.9T Above-Ground", "$168B", 1.14, 0.78),
        "XAGUSD" => ("Precious Metals", "$1.74T Above-Ground", "$24.6B", 1.19, 0.72),
        "USOIL" => ("Energy Commodities", "WTI Benchmark Futures", "$92.5B", 1.21, 0.82),
        _ => match asset_class {
            AssetClass::Crypto => ("Digital Assets", "$18.4B", "$1.1B", 1.32, 0.55),
            AssetClass::Stocks => ("Global Equities", "$142.0B", "$2.8B", 1.21, 0.72),
            AssetClass::Etfs => ("Index & Sector ETFs", "$64.0B", "$4.5B", 1.13, 0.80),
            AssetClass::Forex => ("Global Spot FX", "Spot Interbank FX", "$420B", 1.07, 0.93),
            AssetClass::Commodities => ("Global Commodities & Macro", "Benchmark Futures", "$38.0B", 1.18, 0.81),
        },
    };

    let also_trades_as = match ticker.as_str() {
        "BTCUSDT" | "BTCUSD" => vec![
            ("binance".to_owned(), "BINANCE:BTCUSDT".to_owned()),
            ("coinbase".to_owned(), "COINBASE:BTCUSD".to_owned()),
            ("okx".to_owned(), "OKX:BTCUSDT".to_owned()),
            ("kraken".to_owned(), "KRAKEN:BTCUSD".to_owned()),
            ("bybit".to_owned(), "BYBIT:BTCUSDT".to_owned()),
            ("hyperliquid".to_owned(), "HYPERLIQUID:BTC-PERP".to_owned()),
        ],
        _ => match asset_class {
            AssetClass::Crypto => {
                let base_sym = ticker.trim_end_matches("USDT").trim_end_matches("USD");
                vec![
                    ("binance".to_owned(), format!("BINANCE:{base_sym}USDT")),
                    ("coinbase".to_owned(), format!("COINBASE:{base_sym}USD")),
                    ("okx".to_owned(), format!("OKX:{base_sym}USDT")),
                    ("bybit".to_owned(), format!("BYBIT:{base_sym}USDT")),
                ]
            }
            AssetClass::Stocks | AssetClass::Etfs => vec![
                ("edgx".to_owned(), format!("EDGX:{ticker}")),
                ("nasdaq".to_owned(), format!("NASDAQ:{ticker}")),
                ("nyse".to_owned(), format!("NYSE:{ticker}")),
            ],
            AssetClass::Forex => vec![
                ("fx".to_owned(), format!("FX:{ticker}")),
                ("lmax".to_owned(), format!("LMAX:{ticker}")),
            ],
            AssetClass::Commodities => vec![
                ("commodities".to_owned(), format!("COMMODITY:{ticker}")),
                ("cme".to_owned(), format!("CME:{ticker}")),
            ],
        },
    };

    SymbolProfile {
        symbol: canonical_symbol,
        name,
        sector: sector.to_owned(),
        market_cap: market_cap.to_owned(),
        volume_24h: volume_24h.to_owned(),
        high_52w: round_price(effective_price * high_mult, effective_price),
        low_52w: round_price(effective_price * low_mult, effective_price),
        also_trades_as,
    }
}

/// Returns all 12 REA-observed Vela regional data sources.
pub fn vela_sources() -> Value {
    json!([
        {
            "id": "binance",
            "name": "Binance Global",
            "assetClass": "Crypto",
            "region": "global",
            "realtime": true,
            "supportsTags": true,
            "tags": ["crypto", "spot", "perps", "global"]
        },
        {
            "id": "binance.us",
            "name": "Binance.US",
            "assetClass": "Crypto",
            "region": "us-east",
            "realtime": true,
            "supportsTags": true,
            "tags": ["crypto", "spot", "us"]
        },
        {
            "id": "bybit",
            "name": "Bybit",
            "assetClass": "Crypto",
            "region": "ap-southeast",
            "realtime": true,
            "supportsTags": true,
            "tags": ["crypto", "perps", "spot"]
        },
        {
            "id": "coinbase",
            "name": "Coinbase Exchange",
            "assetClass": "Crypto",
            "region": "us-east",
            "realtime": true,
            "supportsTags": true,
            "tags": ["crypto", "spot", "us"]
        },
        {
            "id": "okx",
            "name": "OKX Liquidity",
            "assetClass": "Crypto",
            "region": "ap-northeast",
            "realtime": true,
            "supportsTags": true,
            "tags": ["crypto", "spot", "perps"]
        },
        {
            "id": "hyperliquid",
            "name": "Hyperliquid DEX",
            "assetClass": "Crypto",
            "region": "global",
            "realtime": true,
            "supportsTags": true,
            "tags": ["crypto", "dex", "perps"]
        },
        {
            "id": "edgx",
            "name": "Cboe EDGX Equities",
            "assetClass": "Stocks",
            "region": "us-east",
            "realtime": true,
            "supportsTags": true,
            "tags": ["stocks", "etfs", "equities", "us"]
        },
        {
            "id": "fx",
            "name": "Global Spot FX",
            "assetClass": "Forex",
            "region": "eu-west",
            "realtime": true,
            "supportsTags": true,
            "tags": ["forex", "fx", "g10"]
        },
        {
            "id": "commodities",
            "name": "Global Commodities",
            "assetClass": "Commodities",
            "region": "us-central",
            "realtime": true,
            "supportsTags": true,
            "tags": ["commodities", "metals", "energy"]
        },
        {
            "id": "indices",
            "name": "Global Market Indices",
            "assetClass": "ETFs",
            "region": "global",
            "realtime": true,
            "supportsTags": true,
            "tags": ["indices", "etfs", "benchmarks"]
        },
        {
            "id": "economics",
            "name": "Global Macro & Economics",
            "assetClass": "Macro",
            "region": "global",
            "realtime": false,
            "supportsTags": true,
            "tags": ["economics", "macro", "calendar"]
        },
        {
            "id": "fred",
            "name": "Federal Reserve Economic Data (FRED)",
            "assetClass": "Macro",
            "region": "us-central",
            "realtime": false,
            "supportsTags": true,
            "tags": ["fred", "macro", "rates", "us"]
        }
    ])
}

/// Returns a rich deterministic financial / fundamental summary for Vela's market intelligence API.
pub fn financials_summary(symbol: &str) -> Value {
    let (canonical, ticker, inferred_class) = normalize_symbol_parts(symbol);
    let matched = find_directory_match(symbol);
    let profile = symbol_profile(symbol, 0.0);
    let asset_class = matched
        .as_ref()
        .map(|m| m.asset_class)
        .or(inferred_class)
        .unwrap_or(AssetClass::Crypto);
    let display_symbol = matched
        .as_ref()
        .map(|m| m.id.as_str().to_owned())
        .unwrap_or(canonical);

    match asset_class {
        AssetClass::Stocks | AssetClass::Etfs => {
            let (
                pe,
                fwd_pe,
                ps,
                pb,
                ev_ebitda,
                div_yield,
                rev_ttm,
                rev_growth,
                gross_m,
                op_m,
                net_m,
                roe,
                eps,
                fcf,
                cash,
                debt,
                q_revs,
            ) = match ticker.as_str() {
                "NVDA" => (
                    52.4, 34.8, 28.6, 46.2, 41.5, 0.03, "$130.5B", 94.2, 75.1, 62.4, 55.8, 118.4,
                    2.94, "$60.9B", "$38.5B", "$10.2B", [26.0, 30.0, 35.1, 39.4],
                ),
                "AAPL" => (
                    37.2, 31.5, 9.4, 58.1, 27.9, 0.42, "$391.0B", 4.8, 46.2, 31.5, 24.3, 154.2,
                    6.67, "$108.8B", "$65.2B", "$106.6B", [90.8, 85.8, 94.9, 119.5],
                ),
                "MSFT" => (
                    35.8, 30.2, 13.1, 11.4, 24.6, 0.74, "$254.2B", 16.1, 69.8, 44.6, 35.9, 36.2,
                    12.42, "$74.1B", "$78.4B", "$64.9B", [61.9, 64.7, 65.6, 69.6],
                ),
                "TSLA" => (
                    112.4, 86.5, 13.8, 19.2, 74.0, 0.0, "$97.7B", 5.2, 18.2, 8.9, 13.1, 18.4,
                    3.65, "$3.8B", "$33.6B", "$12.8B", [21.3, 25.5, 25.2, 25.7],
                ),
                "META" => (
                    28.4, 24.1, 9.8, 9.6, 17.8, 0.32, "$156.2B", 21.4, 81.5, 41.2, 35.4, 35.8,
                    21.84, "$52.1B", "$70.9B", "$28.8B", [36.5, 39.1, 40.6, 48.4],
                ),
                "AMZN" => (
                    44.6, 35.2, 3.8, 9.1, 18.4, 0.0, "$620.1B", 11.8, 48.4, 10.6, 8.1, 22.9,
                    5.08, "$47.7B", "$88.1B", "$132.4B", [143.3, 148.0, 158.9, 187.8],
                ),
                "SPY" | "QQQ" | "IWM" => (
                    24.8, 21.4, 2.9, 4.6, 15.2, 1.24, "Index Basket", 8.6, 42.0, 21.4, 14.8, 19.2,
                    24.10, "ETF Composite", "N/A", "N/A", [100.0, 103.2, 106.5, 110.1],
                ),
                _ => (
                    26.5, 22.0, 4.2, 5.4, 16.8, 0.85, "$48.2B", 12.4, 54.0, 24.5, 18.2, 24.6,
                    5.40, "$11.2B", "$14.5B", "$18.0B", [11.2, 11.8, 12.3, 12.9],
                ),
            };
            let [q1, q2, q3, q4] = q_revs;
            json!({
                "symbol": display_symbol,
                "ticker": ticker,
                "name": profile.name,
                "assetClass": asset_class.label(),
                "sector": profile.sector,
                "currency": "USD",
                "fiscalPeriod": "TTM",
                "valuation": {
                    "marketCap": profile.market_cap,
                    "peRatio": pe,
                    "forwardPe": fwd_pe,
                    "priceToSales": ps,
                    "priceToBook": pb,
                    "evToEbitda": ev_ebitda,
                    "dividendYieldPct": div_yield,
                    "high52w": profile.high_52w,
                    "low52w": profile.low_52w
                },
                "profitability": {
                    "revenueTtm": rev_ttm,
                    "revenueGrowthYoYPct": rev_growth,
                    "grossMarginPct": gross_m,
                    "operatingMarginPct": op_m,
                    "netMarginPct": net_m,
                    "roePct": roe,
                    "epsTtm": eps,
                    "freeCashFlowTtm": fcf
                },
                "balanceSheet": {
                    "cashAndEquivalents": cash,
                    "totalDebt": debt,
                    "currentRatio": 1.85
                },
                "quarterlyHistory": [
                    { "period": "Q1", "revenueB": q1, "grossMarginPct": gross_m - 0.8 },
                    { "period": "Q2", "revenueB": q2, "grossMarginPct": gross_m - 0.3 },
                    { "period": "Q3", "revenueB": q3, "grossMarginPct": gross_m + 0.1 },
                    { "period": "Q4", "revenueB": q4, "grossMarginPct": gross_m }
                ]
            })
        }
        AssetClass::Crypto => {
            let (fdv, circ_supply, max_supply, nvt, staking_pct, active_addr, fees_24h, tvl, rv30) =
                match ticker.as_str() {
                    "BTCUSDT" | "BTCUSD" => (
                        "$1.99T", "19.81M BTC", "21.00M BTC", 38.4, 0.0, "912K", "$2.4M", "$6.2B",
                        44.5,
                    ),
                    "ETHUSDT" | "ETHUSD" => (
                        "$412.0B", "120.4M ETH", "Uncapped", 29.2, 3.15, "485K", "$6.8M", "$68.4B",
                        56.2,
                    ),
                    "SOLUSDT" | "SOLUSD" => (
                        "$128.4B", "478.2M SOL", "Uncapped", 24.6, 6.45, "3.82M", "$4.9M", "$9.8B",
                        68.4,
                    ),
                    _ => (
                        "$24.6B", "Dynamic", "Protocol Defined", 31.0, 4.2, "142K", "$840K",
                        "$2.1B", 62.0,
                    ),
                };
            json!({
                "symbol": display_symbol,
                "ticker": ticker,
                "name": profile.name,
                "assetClass": asset_class.label(),
                "sector": profile.sector,
                "currency": "USD",
                "fiscalPeriod": "24H / On-Chain",
                "valuation": {
                    "marketCap": profile.market_cap,
                    "fullyDilutedValuation": fdv,
                    "volume24h": profile.volume_24h,
                    "circulatingSupply": circ_supply,
                    "maxSupply": max_supply,
                    "nvtRatio": nvt,
                    "stakingYieldPct": staking_pct,
                    "high52w": profile.high_52w,
                    "low52w": profile.low_52w
                },
                "networkMetrics": {
                    "activeAddresses24h": active_addr,
                    "protocolFees24h": fees_24h,
                    "totalValueLocked": tvl,
                    "realizedVolatility30dPct": rv30,
                    "perpFundingBps8h": 1.05
                },
                "quarterlyHistory": [
                    { "period": "Q1", "avgDailyVolumeB": 28.4, "realizedVolPct": rv30 + 4.2 },
                    { "period": "Q2", "avgDailyVolumeB": 31.2, "realizedVolPct": rv30 - 1.5 },
                    { "period": "Q3", "avgDailyVolumeB": 36.8, "realizedVolPct": rv30 + 2.1 },
                    { "period": "Q4", "avgDailyVolumeB": 44.1, "realizedVolPct": rv30 }
                ]
            })
        }
        AssetClass::Forex | AssetClass::Commodities => {
            let (carry_pct, iv_30d, cot_net) = match ticker.as_str() {
                "EURUSD" => (-1.35, 7.2, "+42.8K contracts"),
                "USDJPY" => (4.15, 10.4, "-68.5K contracts"),
                "GBPUSD" => (0.25, 7.8, "+29.1K contracts"),
                "XAUUSD" => (-0.45, 15.6, "+246.4K contracts"),
                "XAGUSD" => (-0.60, 26.8, "+51.2K contracts"),
                "USOIL" => (1.85, 31.4, "+184.0K contracts"),
                _ => (0.50, 14.2, "+18.5K contracts"),
            };
            json!({
                "symbol": display_symbol,
                "ticker": ticker,
                "name": profile.name,
                "assetClass": asset_class.label(),
                "sector": profile.sector,
                "currency": "USD",
                "fiscalPeriod": "Spot / Futures Curve",
                "valuation": {
                    "benchmarkSize": profile.market_cap,
                    "volume24h": profile.volume_24h,
                    "high52w": profile.high_52w,
                    "low52w": profile.low_52w
                },
                "macroMetrics": {
                    "carryRateDifferentialPct": carry_pct,
                    "impliedVolatility30dPct": iv_30d,
                    "cotNetPositioning": cot_net,
                    "curveStructure": if carry_pct >= 0.0 { "Backwardation / Positive Carry" } else { "Contango / Negative Carry" }
                },
                "quarterlyHistory": [
                    { "period": "Q1", "impliedVolPct": iv_30d - 0.9 },
                    { "period": "Q2", "impliedVolPct": iv_30d + 0.6 },
                    { "period": "Q3", "impliedVolPct": iv_30d - 0.3 },
                    { "period": "Q4", "impliedVolPct": iv_30d }
                ]
            })
        }
    }
}

/// Returns upcoming global macroeconomic calendar events for Vela's Macro Intelligence feed.
pub fn economic_events() -> Value {
    let events = vec![
        json!({
            "id": "econ-us-fomc",
            "title": "FOMC Federal Funds Rate Decision & Press Conference",
            "country": "US",
            "currency": "USD",
            "category": "Central Bank",
            "impact": "high",
            "date": "2026-01-28",
            "timeUtc": "19:00",
            "forecast": "4.25%",
            "previous": "4.50%",
            "actual": Value::Null,
            "affectedAssets": ["FX:EURUSD", "FX:USDJPY", "COMMODITY:XAUUSD", "NYSE:SPY", "BINANCE:BTCUSDT"]
        }),
        json!({
            "id": "econ-us-cpi",
            "title": "US Consumer Price Index (CPI) YoY",
            "country": "US",
            "currency": "USD",
            "category": "Inflation",
            "impact": "high",
            "date": "2026-01-14",
            "timeUtc": "13:30",
            "forecast": "2.7%",
            "previous": "2.7%",
            "actual": Value::Null,
            "affectedAssets": ["NYSE:SPY", "NASDAQ:QQQ", "COMMODITY:XAUUSD", "FX:EURUSD", "BINANCE:BTCUSDT"]
        }),
        json!({
            "id": "econ-us-nfp",
            "title": "US Non-Farm Payrolls & Unemployment Rate",
            "country": "US",
            "currency": "USD",
            "category": "Employment",
            "impact": "high",
            "date": "2026-01-09",
            "timeUtc": "13:30",
            "forecast": "175K / 4.2%",
            "previous": "227K / 4.2%",
            "actual": Value::Null,
            "affectedAssets": ["FX:USDJPY", "FX:EURUSD", "NYSE:SPY", "COMMODITY:XAUUSD"]
        }),
        json!({
            "id": "econ-eu-ecb",
            "title": "ECB Monetary Policy Statement & Deposit Facility Rate",
            "country": "EU",
            "currency": "EUR",
            "category": "Central Bank",
            "impact": "high",
            "date": "2026-01-30",
            "timeUtc": "13:15",
            "forecast": "2.75%",
            "previous": "3.00%",
            "actual": Value::Null,
            "affectedAssets": ["FX:EURUSD", "FX:GBPUSD"]
        }),
        json!({
            "id": "econ-us-pce",
            "title": "US Core PCE Price Index YoY",
            "country": "US",
            "currency": "USD",
            "category": "Inflation",
            "impact": "high",
            "date": "2026-01-31",
            "timeUtc": "13:30",
            "forecast": "2.8%",
            "previous": "2.8%",
            "actual": Value::Null,
            "affectedAssets": ["NASDAQ:QQQ", "NYSE:SPY", "BINANCE:BTCUSDT", "COMMODITY:XAUUSD"]
        }),
        json!({
            "id": "econ-jp-boj",
            "title": "Bank of Japan Policy Rate Decision & Outlook Report",
            "country": "JP",
            "currency": "JPY",
            "category": "Central Bank",
            "impact": "high",
            "date": "2026-01-24",
            "timeUtc": "03:00",
            "forecast": "0.50%",
            "previous": "0.25%",
            "actual": Value::Null,
            "affectedAssets": ["FX:USDJPY", "BINANCE:BTCUSDT", "NYSE:SPY"]
        }),
        json!({
            "id": "econ-us-ism-mfg",
            "title": "US ISM Manufacturing PMI",
            "country": "US",
            "currency": "USD",
            "category": "Activity",
            "impact": "medium",
            "date": "2026-01-05",
            "timeUtc": "15:00",
            "forecast": "48.8",
            "previous": "48.4",
            "actual": Value::Null,
            "affectedAssets": ["NYSE:IWM", "COMMODITY:USOIL", "FX:EURUSD"]
        }),
        json!({
            "id": "econ-us-retail",
            "title": "US Advance Monthly Retail Sales MoM",
            "country": "US",
            "currency": "USD",
            "category": "Consumption",
            "impact": "medium",
            "date": "2026-01-16",
            "timeUtc": "13:30",
            "forecast": "0.5%",
            "previous": "0.7%",
            "actual": Value::Null,
            "affectedAssets": ["NASDAQ:AMZN", "NYSE:SPY", "NYSE:IWM"]
        }),
    ];
    let count = events.len();
    json!({
        "source": "GALER Macro Calendar",
        "timezone": "UTC",
        "events": events,
        "count": count
    })
}

/// Returns upcoming corporate, protocol, or contract catalyst events for an instrument.
pub fn corporate_events(symbol: &str) -> Value {
    let (canonical, ticker, inferred_class) = normalize_symbol_parts(symbol);
    let matched = find_directory_match(symbol);
    let asset_class = matched
        .as_ref()
        .map(|m| m.asset_class)
        .or(inferred_class)
        .unwrap_or(AssetClass::Crypto);
    let display_symbol = matched
        .as_ref()
        .map(|m| m.id.as_str().to_owned())
        .unwrap_or(canonical);
    let slug: String = ticker
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let slug = if slug.is_empty() {
        "instrument".to_owned()
    } else {
        slug
    };

    let events = match asset_class {
        AssetClass::Stocks | AssetClass::Etfs => {
            let (eps_est, rev_est, imp_move) = match ticker.as_str() {
                "NVDA" => (0.89, "$38.4B", 7.8),
                "AAPL" => (2.35, "$124.2B", 4.1),
                "MSFT" => (3.12, "$68.9B", 4.6),
                "TSLA" => (0.76, "$27.1B", 9.2),
                "META" => (6.74, "$46.8B", 6.5),
                "AMZN" => (1.48, "$187.4B", 5.8),
                _ => (1.85, "$18.6B", 4.9),
            };
            vec![
                json!({
                    "id": format!("corp-{slug}-earnings"),
                    "type": "earnings",
                    "title": format!("{ticker} Quarterly Earnings & Guidance Release"),
                    "date": "2026-02-26",
                    "timing": "after-market",
                    "impact": "high",
                    "epsEstimate": eps_est,
                    "revenueEstimate": rev_est,
                    "impliedMovePct": imp_move,
                    "status": "upcoming"
                }),
                json!({
                    "id": format!("corp-{slug}-dividend"),
                    "type": "dividend",
                    "title": format!("{ticker} Quarterly Distribution / Ex-Dividend Window"),
                    "date": "2026-03-11",
                    "timing": "pre-market",
                    "impact": "medium",
                    "status": "scheduled"
                }),
                json!({
                    "id": format!("corp-{slug}-opex"),
                    "type": "options-expiry",
                    "title": format!("{ticker} Monthly Institutional Options Expiration"),
                    "date": "2026-01-16",
                    "timing": "market-close",
                    "impact": "medium",
                    "status": "upcoming"
                }),
                json!({
                    "id": format!("corp-{slug}-conference"),
                    "type": "investor-day",
                    "title": format!("{ticker} Institutional Investor Briefing & Roadmap"),
                    "date": "2026-03-18",
                    "timing": "intraday",
                    "impact": "medium",
                    "status": "scheduled"
                }),
            ]
        }
        AssetClass::Crypto => vec![
            json!({
                "id": format!("corp-{slug}-deribit-opex"),
                "type": "options-expiry",
                "title": format!("{ticker} Monthly Multi-Venue Options & Futures Settlement"),
                "date": "2026-01-30",
                "timing": "08:00 UTC",
                "impact": "high",
                "status": "upcoming"
            }),
            json!({
                "id": format!("corp-{slug}-etf-rebalance"),
                "type": "flow-rebalance",
                "title": format!("{ticker} Spot ETF & Institutional Index Weight Rebalance"),
                "date": "2026-01-31",
                "timing": "21:00 UTC",
                "impact": "medium",
                "status": "scheduled"
            }),
            json!({
                "id": format!("corp-{slug}-protocol-upgrade"),
                "type": "protocol-upgrade",
                "title": format!("{ticker} Core Validator & Execution Client Governance Window"),
                "date": "2026-02-18",
                "timing": "14:00 UTC",
                "impact": "medium",
                "status": "scheduled"
            }),
            json!({
                "id": format!("corp-{slug}-cme-roll"),
                "type": "futures-roll",
                "title": format!("{ticker} CME Front-Month Futures Contract Expiry"),
                "date": "2026-01-30",
                "timing": "16:00 UTC",
                "impact": "high",
                "status": "upcoming"
            }),
        ],
        AssetClass::Forex | AssetClass::Commodities => vec![
            json!({
                "id": format!("corp-{slug}-roll"),
                "type": "contract-roll",
                "title": format!("{ticker} Front-Month Futures Liquidity Roll Window"),
                "date": "2026-01-21",
                "timing": "17:00 UTC",
                "impact": "high",
                "status": "upcoming"
            }),
            json!({
                "id": format!("corp-{slug}-cot"),
                "type": "positioning-report",
                "title": format!("{ticker} CFTC Commitments of Traders (CoT) Release"),
                "date": "2026-01-09",
                "timing": "20:30 UTC",
                "impact": "medium",
                "status": "upcoming"
            }),
            json!({
                "id": format!("corp-{slug}-fix"),
                "type": "benchmark-fix",
                "title": format!("{ticker} Month-End London / WM Benchmark Fixing Window"),
                "date": "2026-01-30",
                "timing": "16:00 UTC",
                "impact": "medium",
                "status": "scheduled"
            }),
        ],
    };

    let count = events.len();
    json!({
        "symbol": display_symbol,
        "ticker": ticker,
        "assetClass": asset_class.label(),
        "events": events,
        "count": count
    })
}

/// Returns Vela's structured quantitative, market-structure, and microstructure concept library.
pub fn library_concepts() -> Value {
    let concepts = vec![
        json!({
            "id": "nbbo-consolidated-depth",
            "title": "NBBO & Consolidated Multi-Venue Depth",
            "category": "Order Flow & Microstructure",
            "difficulty": "intermediate",
            "summary": "Aggregates live L2 order books across global venues (Binance, OKX, Bybit, Kraken) to establish the National Best Bid and Offer, measure effective spread in bps, and surface venue-level depth skew.",
            "formula": "Spread (bps) = ((BestAsk - BestBid) / Mid) * 10000",
            "relatedIndicators": ["Orderbook Imbalance", "VWAP"],
            "tags": ["nbbo", "liquidity", "orderbook", "microstructure"]
        }),
        json!({
            "id": "smart-order-routing",
            "title": "Fee-Adjusted Smart Order Routing (SOR)",
            "category": "Execution & Routing",
            "difficulty": "advanced",
            "summary": "Splits institutional child orders across multiple liquidity venues ranked by net all-in price (quoted price adjusted for maker/taker fee bps and venue latency) to minimize slippage.",
            "formula": "NetBuyPrice = Ask * (1 + FeeBps / 10000)",
            "relatedIndicators": ["VWAP", "ATR"],
            "tags": ["sor", "execution", "routing", "slippage"]
        }),
        json!({
            "id": "orderbook-imbalance",
            "title": "Orderbook Imbalance & Depth Pressure",
            "category": "Order Flow & Microstructure",
            "difficulty": "intermediate",
            "summary": "Measures the normalized ratio of resting bid notional versus ask notional across consolidated depth levels to identify short-horizon directional pressure and absorption zones.",
            "formula": "Imbalance = (BidNotional - AskNotional) / (BidNotional + AskNotional)",
            "relatedIndicators": ["Footprint Delta", "VWAP"],
            "tags": ["imbalance", "orderflow", "depth", "microstructure"]
        }),
        json!({
            "id": "vwap-anchored-bands",
            "title": "Session & Anchored VWAP",
            "category": "Trend & Momentum",
            "difficulty": "beginner",
            "summary": "Volume-Weighted Average Price tracks the average execution price weighted by traded volume, serving as an institutional benchmark for fair value and mean-reversion bands.",
            "formula": "VWAP = sum(TypicalPrice * Volume) / sum(Volume)",
            "relatedIndicators": ["VWAP", "Bollinger Bands"],
            "tags": ["vwap", "benchmark", "volume", "fair-value"]
        }),
        json!({
            "id": "liquidity-sweep-fvg",
            "title": "Liquidity Sweeps & Fair Value Gaps (FVG)",
            "category": "Market Structure",
            "difficulty": "intermediate",
            "summary": "Identifies stop-run sweeps beyond swing highs/lows followed by impulsive displacement candles that leave three-bar price imbalances acting as magnet retracement zones.",
            "formula": "Bullish FVG: Low[t] > High[t-2]",
            "relatedIndicators": ["ATR", "Volume Profile"],
            "tags": ["fvg", "liquidity", "market-structure", "smc"]
        }),
        json!({
            "id": "footprint-delta-absorption",
            "title": "Footprint Volume Delta & Passive Absorption",
            "category": "Order Flow & Microstructure",
            "difficulty": "advanced",
            "summary": "Separates aggressive market buys (lifting asks) from aggressive market sells (hitting bids) per price cluster to spot trapped breakout traders and resting limit absorption.",
            "formula": "BarDelta = AskTradedVol - BidTradedVol",
            "relatedIndicators": ["Footprint", "CVD"],
            "tags": ["footprint", "delta", "tape", "absorption"]
        }),
        json!({
            "id": "tpo-market-profile",
            "title": "TPO Market Profile & Value Area (70%)",
            "category": "Market Structure",
            "difficulty": "intermediate",
            "summary": "Maps Time Price Opportunity letters across session intervals to identify the Point of Control (POC), Value Area High (VAH), and Value Area Low (VAL) containing 70% of activity.",
            "formula": "VA = contiguous price range covering 70% of TPO blocks around POC",
            "relatedIndicators": ["TPO", "VWAP"],
            "tags": ["tpo", "profile", "poc", "value-area"]
        }),
        json!({
            "id": "ema-trend-alignment",
            "title": "Multi-Horizon EMA Trend Alignment",
            "category": "Trend & Momentum",
            "difficulty": "beginner",
            "summary": "Evaluates exponential moving average slope and stacked ribbon separation (EMA 9 / 21 / 50 / 200) to classify trending versus mean-reverting market regimes.",
            "formula": "EMA[t] = alpha * Close[t] + (1 - alpha) * EMA[t-1]",
            "relatedIndicators": ["EMA", "MACD"],
            "tags": ["ema", "trend", "momentum", "regime"]
        }),
        json!({
            "id": "rsi-divergence-regimes",
            "title": "RSI Momentum Regimes & Hidden Divergence",
            "category": "Trend & Momentum",
            "difficulty": "beginner",
            "summary": "Wilder's Relative Strength Index normalizes average gains against losses to detect exhaustion divergences at extremes and trend-continuation pullbacks around the 40-50 zone.",
            "formula": "RSI = 100 - (100 / (1 + AvgGain / AvgLoss))",
            "relatedIndicators": ["RSI", "Stochastic"],
            "tags": ["rsi", "divergence", "momentum", "oscillator"]
        }),
        json!({
            "id": "bollinger-volatility-squeeze",
            "title": "Bollinger Bandwidth & Volatility Compression",
            "category": "Volatility & Risk",
            "difficulty": "intermediate",
            "summary": "Tracks contracting standard-deviation envelopes around a moving average to anticipate volatility expansion breakouts following quiet consolidation regimes.",
            "formula": "Bandwidth = (UpperBand - LowerBand) / MiddleBand",
            "relatedIndicators": ["Bollinger Bands", "ATR"],
            "tags": ["volatility", "squeeze", "bollinger", "breakout"]
        }),
        json!({
            "id": "atr-risk-sizing",
            "title": "ATR Volatility-Adjusted Position Sizing",
            "category": "Volatility & Risk",
            "difficulty": "beginner",
            "summary": "Scales position notional inversely with Average True Range so every trade targets consistent portfolio risk-per-unit regardless of asset volatility regime.",
            "formula": "PositionQty = (Equity * RiskPct) / (ATR * StopMultiple)",
            "relatedIndicators": ["ATR", "Supertrend"],
            "tags": ["atr", "risk", "sizing", "stops"]
        }),
        json!({
            "id": "mae-mfe-attribution",
            "title": "Backtest MAE / MFE & Profit Factor Attribution",
            "category": "Execution & Routing",
            "difficulty": "advanced",
            "summary": "Decomposes each simulated trade's Maximum Adverse Excursion (MAE) and Maximum Favorable Excursion (MFE) alongside Profit Factor to optimize stop placement and profit capture.",
            "formula": "ProfitFactor = GrossProfit / |GrossLoss|",
            "relatedIndicators": ["Backtest Engine", "ATR"],
            "tags": ["backtest", "mae", "mfe", "profit-factor"]
        }),
    ];
    let count = concepts.len();
    json!({
        "categories": [
            "Market Structure",
            "Order Flow & Microstructure",
            "Trend & Momentum",
            "Volatility & Risk",
            "Execution & Routing"
        ],
        "concepts": concepts,
        "count": count
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn directory_search_and_deterministic_bars() {
        let dir = default_symbol_directory().unwrap();
        assert_eq!(dir.len(), 27);
        // Ensure all 11 original entries remain intact
        for required in [
            "BINANCE:BTCUSDT",
            "BINANCE:ETHUSDT",
            "BINANCE:SOLUSDT",
            "NASDAQ:NVDA",
            "NASDAQ:AAPL",
            "NASDAQ:MSFT",
            "NYSE:SPY",
            "NASDAQ:QQQ",
            "FX:EURUSD",
            "FX:USDJPY",
            "COMMODITY:XAUUSD",
            "COINBASE:BTCUSD",
            "OKX:BTCUSDT",
            "KRAKEN:BTCUSD",
            "BYBIT:BTCUSDT",
            "BINANCE:XRPUSDT",
            "BINANCE:BNBUSDT",
            "BINANCE:DOGEUSDT",
            "BINANCE:PEPEUSDT",
            "BINANCE:AVAXUSDT",
            "NASDAQ:TSLA",
            "NASDAQ:META",
            "NASDAQ:AMZN",
            "NYSE:IWM",
            "FX:GBPUSD",
            "COMMODITY:USOIL",
            "COMMODITY:XAGUSD",
        ] {
            assert!(
                dir.iter().any(|s| s.id.as_str() == required),
                "missing directory entry {required}"
            );
        }

        let crypto = search_symbols("btc", Some(AssetClass::Crypto)).unwrap();
        assert_eq!(crypto.len(), 5);
        assert!(crypto.iter().any(|s| s.id.as_str() == "BINANCE:BTCUSDT"));

        let id = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let s1 = generate_deterministic_series(&id, Timeframe::M15, 120, 1_766_000_000_000).unwrap();
        let s2 = generate_deterministic_series(&id, Timeframe::M15, 120, 1_766_000_000_000).unwrap();
        assert_eq!(s1.len(), 120);
        assert_eq!(s1.last(), s2.last());
    }

    #[test]
    fn ticker_headlines_and_symbol_profile_are_deterministic() {
        let h1 = ticker_headlines("BTCUSDT:crypto");
        let h2 = ticker_headlines("BINANCE:BTCUSDT");
        assert_eq!(h1.len(), 4);
        assert_eq!(h1, h2);
        assert!(h1.first().unwrap().title.contains("BTCUSDT"));

        let eq = ticker_headlines("NASDAQ:NVDA");
        assert_eq!(eq.len(), 4);
        assert!(eq.first().unwrap().title.contains("NVDA"));

        let prof = symbol_profile("BINANCE:BTCUSDT", 95_000.0);
        assert_eq!(prof.symbol, "BINANCE:BTCUSDT");
        assert!(prof.high_52w > 95_000.0);
        assert!(prof.low_52w < 95_000.0);
        assert!(prof.also_trades_as.len() >= 4);
    }

    #[test]
    fn vela_sources_contains_all_twelve_regional_feeds() {
        let sources = vela_sources();
        let arr = sources.as_array().unwrap();
        assert_eq!(arr.len(), 12);
        let ids: Vec<&str> = arr
            .iter()
            .filter_map(|v| v.get("id").and_then(Value::as_str))
            .collect();
        assert_eq!(
            ids,
            vec![
                "binance",
                "binance.us",
                "bybit",
                "coinbase",
                "okx",
                "hyperliquid",
                "edgx",
                "fx",
                "commodities",
                "indices",
                "economics",
                "fred",
            ]
        );
    }

    #[test]
    fn symbol_normalization_handles_crypto_and_tradfi() {
        let btc_binance = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let btc_cb = InstrumentId::new("COINBASE:BTCUSD").unwrap();
        let btc_dash = InstrumentId::new("COINBASE:BTC-USD").unwrap();
        let eth_binance = InstrumentId::new("BINANCE:ETHUSDT").unwrap();
        let sol_binance = InstrumentId::new("BINANCE:SOLUSDT").unwrap();
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let spy = InstrumentId::new("NYSE:SPY").unwrap();
        let eurusd = InstrumentId::new("FX:EURUSD").unwrap();
        let usdjpy = InstrumentId::new("FX:USDJPY").unwrap();
        let gbpusd = InstrumentId::new("FX:GBPUSD").unwrap();
        let xau = InstrumentId::new("COMMODITY:XAUUSD").unwrap();
        let xag = InstrumentId::new("COMMODITY:XAGUSD").unwrap();
        let usoil = InstrumentId::new("COMMODITY:USOIL").unwrap();

        assert!(is_crypto_instrument(&btc_binance));
        assert!(is_crypto_instrument(&btc_cb));
        assert!(is_crypto_instrument(&btc_dash));
        assert!(is_crypto_instrument(&eth_binance));
        assert!(is_crypto_instrument(&sol_binance));

        assert!(!is_crypto_instrument(&nvda));
        assert!(!is_crypto_instrument(&spy));
        assert!(!is_crypto_instrument(&eurusd));
        assert!(!is_crypto_instrument(&usdjpy));
        assert!(!is_crypto_instrument(&gbpusd));
        assert!(!is_crypto_instrument(&xau));
        assert!(!is_crypto_instrument(&xag));
        assert!(!is_crypto_instrument(&usoil));

        assert_eq!(normalize_binance_symbol(&btc_binance), "BTCUSDT");
        assert_eq!(normalize_binance_symbol(&btc_cb), "BTCUSDT");
        assert_eq!(normalize_binance_symbol(&btc_dash), "BTCUSDT");
        assert_eq!(normalize_binance_symbol(&eth_binance), "ETHUSDT");

        assert_eq!(normalize_okx_inst_id(&btc_cb), "BTC-USDT");
        assert_eq!(normalize_okx_inst_id(&sol_binance), "SOL-USDT");

        assert_eq!(normalize_kraken_pair(&btc_binance), "XBTUSDT");
        assert_eq!(normalize_kraken_pair(&eth_binance), "ETHUSDT");
        assert_eq!(normalize_kraken_pair(&sol_binance), "SOLUSDT");
        assert_eq!(normalize_kraken_pair(&btc_cb), "XBTUSD");
        assert_eq!(normalize_kraken_pair(&btc_dash), "XBTUSD");
        let btc_usdc = InstrumentId::new("BINANCE:BTCUSDC").unwrap();
        assert_eq!(normalize_kraken_pair(&btc_usdc), "XBTUSDC");

        assert_eq!(normalize_yahoo_symbol(&nvda), "NVDA");
        assert_eq!(normalize_yahoo_symbol(&spy), "SPY");
        assert_eq!(normalize_yahoo_symbol(&eurusd), "EURUSD=X");
        assert_eq!(normalize_yahoo_symbol(&usdjpy), "USDJPY=X");
        assert_eq!(normalize_yahoo_symbol(&gbpusd), "GBPUSD=X");
        assert_eq!(normalize_yahoo_symbol(&xau), "GC=F");
        assert_eq!(normalize_yahoo_symbol(&xag), "SI=F");
        assert_eq!(normalize_yahoo_symbol(&usoil), "CL=F");
    }

    #[test]
    fn parses_binance_okx_bybit_and_yahoo_kline_fixtures() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        let binance_json = json!([
            [1_700_000_000_000_i64, "94000.0", "94500.0", "93800.0", "94250.0", "123.45", 1_700_000_899_999_i64],
            [1_700_000_900_000_i64, "94250.0", "94800.0", "94100.0", "94700.0", "98.10", 1_700_001_799_999_i64]
        ]);
        let binance_series = parse_binance_klines_json(&btc, Timeframe::M15, &binance_json).unwrap();
        assert_eq!(binance_series.len(), 2);
        assert_eq!(binance_series.get(0).unwrap().time_ms, 1_700_000_000_000);
        assert!((binance_series.last().unwrap().close - 94_700.0).abs() < 1e-6);

        // OKX returns newest-first -> must be reversed to ascending order
        let okx_json = json!({
            "code": "0",
            "msg": "",
            "data": [
                ["1700001800000", "94700.0", "95000.0", "94600.0", "94950.0", "64.2", "6090000", "6090000", "1"],
                ["1700000900000", "94250.0", "94800.0", "94100.0", "94700.0", "98.1", "9280000", "9280000", "1"],
                ["1700000000000", "94000.0", "94500.0", "93800.0", "94250.0", "123.4", "11630000", "11630000", "1"]
            ]
        });
        let okx_series = parse_okx_candles_json(&btc, Timeframe::M15, &okx_json).unwrap();
        assert_eq!(okx_series.len(), 3);
        assert_eq!(okx_series.get(0).unwrap().time_ms, 1_700_000_000_000);
        assert_eq!(okx_series.get(1).unwrap().time_ms, 1_700_000_900_000);
        assert_eq!(okx_series.get(2).unwrap().time_ms, 1_700_001_800_000);
        assert!((okx_series.last().unwrap().close - 94_950.0).abs() < 1e-6);

        // Bybit returns newest-first -> must be reversed to ascending order
        let bybit_json = json!({
            "retCode": 0,
            "retMsg": "OK",
            "result": {
                "symbol": "BTCUSDT",
                "category": "spot",
                "list": [
                    ["1700000900000", "94250.0", "94800.0", "94100.0", "94700.0", "98.1", "9280000"],
                    ["1700000000000", "94000.0", "94500.0", "93800.0", "94250.0", "123.4", "11630000"]
                ]
            }
        });
        let bybit_series = parse_bybit_klines_json(&btc, Timeframe::M15, &bybit_json).unwrap();
        assert_eq!(bybit_series.len(), 2);
        assert_eq!(bybit_series.get(0).unwrap().time_ms, 1_700_000_000_000);
        assert_eq!(bybit_series.get(1).unwrap().time_ms, 1_700_000_900_000);

        // Yahoo Finance chart JSON with a null gap candle and a null volume candle
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let yahoo_json = json!({
            "chart": {
                "result": [{
                    "timestamp": [1_700_000_000_i64, 1_700_000_900_i64, 1_700_001_800_i64],
                    "indicators": {
                        "quote": [{
                            "open": [140.0, null, 141.5],
                            "high": [142.0, null, 143.2],
                            "low": [139.5, null, 141.0],
                            "close": [141.2, null, 142.8],
                            "volume": [1_500_000, null, null]
                        }]
                    }
                }],
                "error": null
            }
        });
        let yahoo_series = parse_yahoo_chart_json(&nvda, Timeframe::M15, &yahoo_json, 50).unwrap();
        assert_eq!(yahoo_series.len(), 2);
        assert_eq!(yahoo_series.get(0).unwrap().time_ms, 1_700_000_000_000);
        assert_eq!(yahoo_series.get(1).unwrap().time_ms, 1_700_001_800_000);
        assert!((yahoo_series.get(1).unwrap().volume - 0.0).abs() < 1e-6);
        assert!((yahoo_series.last().unwrap().close - 142.8).abs() < 1e-6);
    }

    #[test]
    fn parses_multi_venue_l2_book_fixtures_and_aggregates_nbbo() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        let binance_depth = json!({
            "lastUpdateId": 1001,
            "bids": [["94990.0", "1.50"], ["94989.0", "2.10"]],
            "asks": [["94992.0", "0.80"], ["94993.0", "1.40"]]
        });
        let okx_books = json!({
            "code": "0",
            "msg": "",
            "data": [{
                "bids": [["94991.5", "0.60", "0", "2"], ["94989.5", "1.00", "0", "3"]],
                "asks": [["94992.5", "0.90", "0", "1"], ["94994.0", "1.20", "0", "2"]],
                "ts": "1700000000100"
            }]
        });
        let bybit_book = json!({
            "retCode": 0,
            "retMsg": "OK",
            "result": {
                "s": "BTCUSDT",
                "b": [["94990.5", "0.95"], ["94988.0", "1.75"]],
                "a": [["94991.8", "0.55"], ["94993.5", "1.10"]],
                "ts": 1_700_000_000_200_i64
            }
        });
        let kraken_depth = json!({
            "error": [],
            "result": {
                "XBTUSDT": {
                    "bids": [["94988.5", "0.70", 1_700_000_000_i64]],
                    "asks": [["94994.5", "0.65", 1_700_000_000_i64]]
                }
            }
        });

        let b_book = parse_binance_book_json(&btc, &binance_depth, 12, 1_700_000_000_000).unwrap();
        let o_book = parse_okx_book_json(&btc, &okx_books, 18, 1_700_000_000_000).unwrap();
        let y_book = parse_bybit_book_json(&btc, &bybit_book, 15, 1_700_000_000_000).unwrap();
        let k_book = parse_kraken_book_json(&btc, &kraken_depth, 24, 1_700_000_000_000).unwrap();

        assert_eq!(b_book.venue.as_str(), "binance");
        assert_eq!(o_book.venue.as_str(), "okx");
        assert_eq!(y_book.venue.as_str(), "bybit");
        assert_eq!(k_book.venue.as_str(), "kraken");
        assert!((b_book.maker_fee_bps - 2.0).abs() < 1e-6);
        assert!((b_book.taker_fee_bps - 10.0).abs() < 1e-6);
        assert!((o_book.maker_fee_bps - 2.0).abs() < 1e-6);
        assert!((o_book.taker_fee_bps - 8.0).abs() < 1e-6);
        assert!((y_book.maker_fee_bps - 2.0).abs() < 1e-6);
        assert!((y_book.taker_fee_bps - 10.0).abs() < 1e-6);
        assert!((k_book.maker_fee_bps - 16.0).abs() < 1e-6);
        assert!((k_book.taker_fee_bps - 26.0).abs() < 1e-6);
        assert!((k_book.fee_bps - 26.0).abs() < 1e-6);

        let mut agg = LiquidityAggregator::new();
        for book in [b_book.clone(), o_book.clone(), y_book.clone(), k_book.clone()] {
            agg.upsert_book(book);
        }
        let nbbo = agg.nbbo(&btc).unwrap();
        assert_eq!(nbbo.venue_count, 4);
        assert_eq!(nbbo.best_bid_venue.as_str(), "okx");
        assert!((nbbo.best_bid - 94_991.5).abs() < 1e-6);
        assert_eq!(nbbo.best_ask_venue.as_str(), "bybit");
        assert!((nbbo.best_ask - 94_991.8).abs() < 1e-6);

        let label = format_source_label(Some("Binance"), &[b_book, o_book, y_book, k_book]);
        assert_eq!(label, "Live · Binance + OKX + Bybit + Kraken");
    }

    #[test]
    fn parses_binance_and_okx_trade_fixtures() {
        let binance_trades_json = json!([
            { "a": 1001, "p": "94990.50", "q": "0.125", "m": true, "T": 1_700_000_000_100_i64 },
            { "a": 1002, "p": "94991.20", "q": "0.400", "m": false, "T": 1_700_000_000_250_i64 }
        ]);
        let binance_trades = parse_binance_agg_trades_json(&binance_trades_json).unwrap();
        assert_eq!(binance_trades.len(), 2);
        let first = binance_trades.first().unwrap();
        assert_eq!(first.id, "1001");
        assert!((first.price - 94_990.50).abs() < 1e-6);
        assert!((first.quantity - 0.125).abs() < 1e-6);
        assert!(first.is_buyer_maker);
        assert_eq!(first.venue, "binance");

        let okx_trades_json = json!({
            "code": "0",
            "msg": "",
            "data": [
                { "instId": "BTC-USDT", "tradeId": "9002", "px": "94992.0", "sz": "0.20", "side": "buy", "ts": "1700000000400" },
                { "instId": "BTC-USDT", "tradeId": "9001", "px": "94990.0", "sz": "0.15", "side": "sell", "ts": "1700000000300" }
            ]
        });
        let okx_trades = parse_okx_trades_json(&okx_trades_json).unwrap();
        assert_eq!(okx_trades.len(), 2);
        assert_eq!(okx_trades.first().unwrap().id, "9001");
        assert!(okx_trades.first().unwrap().is_buyer_maker);
        assert_eq!(okx_trades.last().unwrap().id, "9002");
        assert!(!okx_trades.last().unwrap().is_buyer_maker);
        assert_eq!(okx_trades.last().unwrap().venue, "okx");
    }

    #[test]
    fn parses_binance_24h_ticker_batch_fixture() {
        assert_eq!(
            percent_encode_query_value(r#"["BTCUSDT","ETHUSDT"]"#),
            "%5B%22BTCUSDT%22%2C%22ETHUSDT%22%5D"
        );

        let instruments = vec![
            InstrumentId::new("BINANCE:BTCUSDT").unwrap(),
            InstrumentId::new("COINBASE:BTCUSD").unwrap(),
            InstrumentId::new("BINANCE:ETHUSDT").unwrap(),
            InstrumentId::new("NASDAQ:NVDA").unwrap(),
            InstrumentId::new("BINANCE:SOLUSDT").unwrap(),
        ];
        let payload = json!([
            {
                "symbol": "BTCUSDT",
                "lastPrice": "95120.50",
                "bidPrice": "95120.00",
                "askPrice": "95121.00",
                "priceChangePercent": "2.45",
                "quoteVolume": "1845000000.0",
                "closeTime": 1_700_000_000_500_i64
            },
            {
                "symbol": "ETHUSDT",
                "lastPrice": "3455.25",
                "bidPrice": "3455.00",
                "askPrice": "3455.50",
                "priceChangePercent": "-0.85",
                "quoteVolume": "742000000.0",
                "closeTime": 1_700_000_000_600_i64
            },
            {
                "symbol": "SOLUSDT",
                "lastPrice": "221.40",
                "bidPrice": "221.35",
                "askPrice": "221.45",
                "priceChangePercent": "4.12",
                "quoteVolume": "312000000.0",
                "closeTime": 1_700_000_000_700_i64
            }
        ]);

        let quotes = parse_binance_24h_tickers_json(&instruments, &payload).unwrap();
        assert_eq!(quotes.len(), 4);
        assert_eq!(quotes.first().unwrap().id.as_str(), "BINANCE:BTCUSDT");
        assert_eq!(quotes.get(1).unwrap().id.as_str(), "COINBASE:BTCUSD");
        assert!((quotes.get(1).unwrap().last - 95_120.50).abs() < 1e-6);
        assert_eq!(quotes.get(2).unwrap().id.as_str(), "BINANCE:ETHUSDT");
        assert!((quotes.get(2).unwrap().change_pct + 0.85).abs() < 1e-6);
        assert_eq!(quotes.get(3).unwrap().id.as_str(), "BINANCE:SOLUSDT");
    }

    #[test]
    fn market_intelligence_helpers_and_source_labels_are_well_formed() {
        assert_eq!(
            format_source_label(Some("Yahoo Finance"), &[]),
            "Live · Yahoo Finance"
        );
        assert_eq!(format_source_label(None, &[]), "Offline Deterministic");

        let nvda_fin = financials_summary("NASDAQ:NVDA");
        assert_eq!(
            nvda_fin.get("symbol").and_then(Value::as_str),
            Some("NASDAQ:NVDA")
        );
        assert!(nvda_fin.get("valuation").and_then(|v| v.get("peRatio")).is_some());

        let btc_fin = financials_summary("BINANCE:BTCUSDT");
        assert_eq!(
            btc_fin.get("assetClass").and_then(Value::as_str),
            Some("Crypto")
        );
        assert!(btc_fin.get("networkMetrics").is_some());

        let econ = economic_events();
        assert!(econ.get("events").and_then(Value::as_array).unwrap().len() >= 6);

        let corp = corporate_events("NASDAQ:NVDA");
        assert_eq!(corp.get("ticker").and_then(Value::as_str), Some("NVDA"));
        assert!(corp.get("events").and_then(Value::as_array).unwrap().len() >= 3);

        let lib = library_concepts();
        assert!(lib.get("concepts").and_then(Value::as_array).unwrap().len() >= 10);
    }

    #[test]
    fn live_connectivity_smoke_check_is_graceful() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let snap = fetch_live_instrument_snapshot(&btc, Timeframe::M15, 25);
        if snap.live {
            assert!(snap.source_label.starts_with("Live · "));
            assert!(snap.series.is_some() || !snap.books.is_empty());
            assert!(snap.quote.is_some());
            if let Some(ref series) = snap.series {
                assert!(!series.is_empty());
            }
            let quotes = fetch_live_24h_quotes(&[
                btc.clone(),
                InstrumentId::new("BINANCE:ETHUSDT").unwrap(),
                InstrumentId::new("BINANCE:SOLUSDT").unwrap(),
            ]);
            eprintln!(
                "[live-smoke] BTC source={} bars={} books={} trades={} batch_quotes={}",
                snap.source_label,
                snap.series.as_ref().map_or(0, BarSeries::len),
                snap.books.len(),
                snap.trades.len(),
                quotes.len(),
            );
            for book in &snap.books {
                eprintln!(
                    "  book venue={} bids={} asks={} latency={}ms best_bid={:?} best_ask={:?}",
                    book.venue,
                    book.bids.len(),
                    book.asks.len(),
                    book.latency_ms,
                    book.best_bid().map(|l| l.price),
                    book.best_ask().map(|l| l.price),
                );
            }
        } else {
            eprintln!("[live-smoke] offline fallback active ({})", snap.source_label);
            assert_eq!(snap.source_label, "Offline Deterministic");
            assert!(snap.series.is_none());
            assert!(snap.books.is_empty());
        }

        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let eq_res = fetch_live_klines(&nvda, Timeframe::D1, 20);
        match eq_res {
            Ok(series) => {
                assert!(!series.is_empty());
                eprintln!(
                    "[live-smoke] NVDA Yahoo Finance bars={} last_close={:?}",
                    series.len(),
                    series.last().map(|b| b.close),
                );
            }
            Err(err) => {
                eprintln!("[live-smoke] NVDA Yahoo Finance skipped/offline: {err}");
            }
        }
    }

    #[test]
    fn parses_binance_ticker_prices_and_matches_pairs() {
        let payload = json!([
            { "symbol": "SUIUSDT", "price": "4.28500000" },
            { "symbol": "SUIUSDC", "price": "4.28400000" },
            { "symbol": "SUIBTC", "price": "0.00004510" },
            { "symbol": "SUIEUR", "price": "4.05000000" },
            { "symbol": "PEPEUSDT", "price": "0.00002250" },
            { "symbol": "WIFUSDT", "price": "2.64000000" },
            { "symbol": "LINKUSDT", "price": "24.85000000" },
            { "symbol": "BROKEN", "price": "not-a-number" },
            { "symbol": "ZEROUSDT", "price": "0.0" }
        ]);
        let parsed = parse_binance_ticker_prices(&payload);
        assert_eq!(parsed.len(), 7);
        assert_eq!(parsed.first().unwrap().0, "SUIUSDT");
        assert!((parsed.first().unwrap().1 - 4.285).abs() < 1e-6);

        let sui_matches = match_binance_pairs(&parsed, "sui", 12);
        // SUIEUR excluded (only USDT/USDC/BTC matched)
        assert_eq!(sui_matches.len(), 3);
        let top = sui_matches.first().unwrap();
        assert_eq!(top.id.as_str(), "BINANCE:SUIUSDT");
        assert_eq!(top.ticker, "SUIUSDT");
        assert_eq!(top.asset_class, AssetClass::Crypto);
        assert_eq!(top.venue.as_str(), "binance");
        assert!((top.base_price - 4.285).abs() < 1e-6);
        assert_eq!(sui_matches.get(1).unwrap().id.as_str(), "BINANCE:SUIUSDC");
        assert_eq!(sui_matches.get(2).unwrap().id.as_str(), "BINANCE:SUIBTC");

        let link_matches = match_binance_pairs(&parsed, "LINK", 12);
        assert_eq!(link_matches.len(), 1);
        assert_eq!(link_matches.first().unwrap().id.as_str(), "BINANCE:LINKUSDT");
    }

    #[test]
    fn parses_yahoo_search_quotes_for_equities_etfs_fx_futures_and_crypto() {
        let payload = json!({
            "quotes": [
                {
                    "symbol": "NVDA",
                    "shortname": "NVIDIA Corporation",
                    "longname": "NVIDIA Corporation",
                    "exchange": "NMS",
                    "quoteType": "EQUITY"
                },
                {
                    "symbol": "SPY",
                    "shortname": "SPDR S&P 500",
                    "longname": "SPDR S&P 500 ETF Trust",
                    "exchange": "NYQ",
                    "quoteType": "ETF"
                },
                {
                    "symbol": "EURUSD=X",
                    "shortname": "EUR/USD",
                    "exchange": "CCY",
                    "quoteType": "CURRENCY"
                },
                {
                    "symbol": "GC=F",
                    "shortname": "Gold Futures",
                    "exchange": "CMX",
                    "quoteType": "FUTURE"
                },
                {
                    "symbol": "CL=F",
                    "shortname": "Crude Oil",
                    "exchange": "NYM",
                    "quoteType": "FUTURE"
                },
                {
                    "symbol": "BTC-USD",
                    "shortname": "Bitcoin USD",
                    "exchange": "CCC",
                    "quoteType": "CRYPTOCURRENCY"
                },
                {
                    "symbol": "AMZN",
                    "shortname": "Amazon.com, Inc.",
                    "exchange": "NGM",
                    "quoteType": "EQUITY"
                }
            ]
        });

        let results = parse_yahoo_search_quotes(&payload);
        assert_eq!(results.len(), 7);

        let nvda = results.first().unwrap();
        assert_eq!(nvda.id.as_str(), "NASDAQ:NVDA");
        assert_eq!(nvda.ticker, "NVDA");
        assert_eq!(nvda.name, "NVIDIA Corporation");
        assert_eq!(nvda.asset_class, AssetClass::Stocks);
        assert_eq!(nvda.venue.as_str(), "nasdaq");

        let spy = results.get(1).unwrap();
        assert_eq!(spy.id.as_str(), "NYSE:SPY");
        assert_eq!(spy.ticker, "SPY");
        assert_eq!(spy.name, "SPDR S&P 500 ETF Trust");
        assert_eq!(spy.asset_class, AssetClass::Etfs);
        assert_eq!(spy.venue.as_str(), "nyse");

        let eur = results.get(2).unwrap();
        assert_eq!(eur.id.as_str(), "FX:EURUSD");
        assert_eq!(eur.ticker, "EURUSD");
        assert_eq!(eur.asset_class, AssetClass::Forex);
        assert_eq!(eur.venue.as_str(), "lmax");

        let gold = results.get(3).unwrap();
        assert_eq!(gold.id.as_str(), "COMMODITY:XAUUSD");
        assert_eq!(gold.asset_class, AssetClass::Commodities);
        assert_eq!(gold.venue.as_str(), "cme");

        let oil = results.get(4).unwrap();
        assert_eq!(oil.id.as_str(), "COMMODITY:USOIL");
        assert_eq!(oil.asset_class, AssetClass::Commodities);

        let btc = results.get(5).unwrap();
        assert_eq!(btc.id.as_str(), "BINANCE:BTCUSDT");
        assert_eq!(btc.asset_class, AssetClass::Crypto);
        assert_eq!(btc.venue.as_str(), "binance");

        let amzn = results.get(6).unwrap();
        assert_eq!(amzn.id.as_str(), "NASDAQ:AMZN");
    }

    #[test]
    fn parses_yahoo_news_items_and_maps_symbol_queries() {
        assert_eq!(yahoo_news_query_for_symbol("BINANCE:BTCUSDT"), "BTC-USD");
        assert_eq!(yahoo_news_query_for_symbol("BINANCE:ETHUSDT"), "ETH-USD");
        assert_eq!(yahoo_news_query_for_symbol("NASDAQ:NVDA"), "NVDA");
        assert_eq!(yahoo_news_query_for_symbol("FX:EURUSD"), "EURUSD=X");
        assert_eq!(yahoo_news_query_for_symbol("COMMODITY:XAUUSD"), "GC=F");

        let now_secs = 1_700_100_000_i64;
        let payload = json!({
            "news": [
                {
                    "uuid": "news-001",
                    "title": "NVIDIA surges to record high after AI chip demand beats estimates",
                    "publisher": "Reuters",
                    "providerPublishTime": now_secs - 14 * 60
                },
                {
                    "uuid": "news-002",
                    "title": "Semiconductor stocks slump amid export tariff warning",
                    "publisher": "Bloomberg",
                    "providerPublishTime": now_secs - 2 * 3_600
                },
                {
                    "uuid": "news-003",
                    "title": "NVIDIA schedules quarterly earnings webcast for institutional analysts",
                    "publisher": "Business Wire",
                    "providerPublishTime": now_secs - 86_400
                }
            ]
        });

        let headlines = parse_yahoo_news_items(&payload, "NASDAQ:NVDA", now_secs);
        assert_eq!(headlines.len(), 3);

        let h0 = headlines.first().unwrap();
        assert_eq!(h0.id, "news-001");
        assert_eq!(h0.source, "Reuters");
        assert_eq!(h0.published_ago, "14m ago");
        assert_eq!(h0.sentiment, "Bullish");
        assert_eq!(h0.symbol, "NASDAQ:NVDA");

        let h1 = headlines.get(1).unwrap();
        assert_eq!(h1.id, "news-002");
        assert_eq!(h1.source, "Bloomberg");
        assert_eq!(h1.published_ago, "2h ago");
        assert_eq!(h1.sentiment, "Bearish");

        let h2 = headlines.get(2).unwrap();
        assert_eq!(h2.id, "news-003");
        assert_eq!(h2.source, "Business Wire");
        assert_eq!(h2.published_ago, "1d ago");
        assert_eq!(h2.sentiment, "Neutral");
    }

    #[test]
    fn live_ws_search_and_news_smoke_is_graceful() {
        // 1. Live Global Symbol Search (Binance cache + Yahoo Search, offline fallback)
        let sui_results = fetch_live_symbol_search("SUI");
        eprintln!(
            "[live-search] SUI count={} top={:?}",
            sui_results.len(),
            sui_results
                .first()
                .map(|s| (s.id.as_str(), s.name.as_str(), s.base_price))
        );
        let nvda_results = fetch_live_symbol_search("NVDA");
        assert!(!nvda_results.is_empty());
        eprintln!(
            "[live-search] NVDA count={} top={:?}",
            nvda_results.len(),
            nvda_results
                .first()
                .map(|s| (s.id.as_str(), s.name.as_str(), s.asset_class))
        );

        // 2. Live Ticker News (Yahoo News API with deterministic fallback)
        let nvda_news = fetch_live_ticker_news("NASDAQ:NVDA");
        assert!(!nvda_news.is_empty());
        eprintln!(
            "[live-news] NVDA count={} first={:?}",
            nvda_news.len(),
            nvda_news
                .first()
                .map(|h| (&h.source, &h.published_ago, &h.sentiment, &h.title))
        );
        let btc_news = fetch_live_ticker_news("BINANCE:BTCUSDT");
        assert!(!btc_news.is_empty());
        eprintln!(
            "[live-news] BTC count={} first={:?}",
            btc_news.len(),
            btc_news
                .first()
                .map(|h| (&h.source, &h.published_ago, &h.sentiment, &h.title))
        );

        // 3. Live Binance Combined WebSocket Stream (pure-Rust rustls + webpki-roots)
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let handle = start_live_ws_stream(btc, Timeframe::M1).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut connected = false;
        let mut book_tickers = 0_usize;
        let mut klines = 0_usize;
        let mut trades = 0_usize;
        let mut depths = 0_usize;
        while Instant::now() < deadline {
            for ev in handle.try_recv_batch(128) {
                match ev {
                    LiveStreamEvent::Connected(label) => {
                        connected = true;
                        eprintln!("[live-ws] connected: {label}");
                    }
                    LiveStreamEvent::BookTicker { .. } => book_tickers += 1,
                    LiveStreamEvent::Kline { .. } => klines += 1,
                    LiveStreamEvent::Trade { .. } => trades += 1,
                    LiveStreamEvent::Depth { .. } => depths += 1,
                    LiveStreamEvent::LiveQuote { .. } => {}
                    LiveStreamEvent::Disconnected(reason) => {
                        eprintln!("[live-ws] disconnected/offline: {reason}");
                    }
                }
            }
            if connected && book_tickers > 0 && klines > 0 && trades > 0 && depths > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let stats = handle.stats();
        eprintln!(
            "[live-ws] summary connected={connected} book_tickers={book_tickers} klines={klines} trades={trades} depths={depths} latency={}ms rate={}/s",
            stats.wire_latency_ms, stats.msgs_per_sec
        );
        handle.stop();
        drop(handle);
    }

    #[test]
    fn select_base_timeframe_picks_largest_exact_divisor_for_custom_intervals() {
        let tf_22m = Timeframe::parse("22m").unwrap();
        assert_eq!(select_base_timeframe(tf_22m), (Timeframe::M1, 22));
        assert_eq!(binance_interval(tf_22m), "1m");
        assert_eq!(okx_interval(tf_22m), "1m");
        assert_eq!(bybit_interval(tf_22m), "1");

        let tf_3h = Timeframe::parse("3h").unwrap();
        assert_eq!(select_base_timeframe(tf_3h), (Timeframe::H1, 3));
        assert_eq!(binance_interval(tf_3h), "1h");
        assert_eq!(okx_interval(tf_3h), "1H");
        assert_eq!(bybit_interval(tf_3h), "60");

        let tf_2d = Timeframe::parse("2D").unwrap();
        assert_eq!(select_base_timeframe(tf_2d), (Timeframe::D1, 2));
        assert_eq!(binance_interval(tf_2d), "1d");
        assert_eq!(okx_interval(tf_2d), "1D");
        assert_eq!(bybit_interval(tf_2d), "D");

        let tf_45m = Timeframe::parse("45m").unwrap();
        assert_eq!(select_base_timeframe(tf_45m), (Timeframe::M15, 3));
        assert_eq!(binance_interval(tf_45m), "15m");

        let tf_10m = Timeframe::parse("10m").unwrap();
        assert_eq!(select_base_timeframe(tf_10m), (Timeframe::M5, 2));
        assert_eq!(binance_interval(tf_10m), "5m");

        // Native intervals stay 1:1 with zero resampling
        assert_eq!(select_base_timeframe(Timeframe::M15), (Timeframe::M15, 1));
        assert_eq!(select_base_timeframe(Timeframe::H4), (Timeframe::H4, 1));
    }

    #[test]
    fn resamples_22m_3h_and_2d_ohlcv_candles_accurately() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // 1. 22m from 44 one-minute bars aligned to a 22m UTC boundary -> exact 2 resampled 22m bars
        let tf_22m = Timeframe::parse("22m").unwrap();
        let step_22m_ms = i64::from(tf_22m.seconds) * 1_000;
        let origin_22m = (1_700_000_000_000_i64 / step_22m_ms) * step_22m_ms;
        let mut s_1m = BarSeries::new(btc.clone(), Timeframe::M1);
        for i in 0..44_i64 {
            let t = origin_22m + i * 60_000;
            let o = 95_000.0 + (i as f64);
            let h = o + if i == 10 { 250.0 } else { 5.0 };
            let l = o - if i == 5 { 180.0 } else { 3.0 };
            let c = o + 1.0;
            s_1m.push(Bar::new(t, o, h, l, c, 2.5).unwrap()).unwrap();
        }
        let s_22m = resample_bar_series(&s_1m, tf_22m).unwrap();
        assert_eq!(s_22m.timeframe, tf_22m);
        assert_eq!(s_22m.len(), 2);
        let b0 = s_22m.get(0).unwrap();
        assert_eq!(b0.time_ms, origin_22m);
        assert!((b0.open - 95_000.0).abs() < 1e-6);
        assert!((b0.high - (95_010.0 + 250.0)).abs() < 1e-6);
        assert!((b0.low - (95_005.0 - 180.0)).abs() < 1e-6);
        assert!((b0.close - (95_021.0 + 1.0)).abs() < 1e-6);
        assert!((b0.volume - (22.0 * 2.5)).abs() < 1e-6);
        let b1 = s_22m.get(1).unwrap();
        assert_eq!(b1.time_ms, origin_22m + step_22m_ms);
        assert!((b1.open - 95_022.0).abs() < 1e-6);
        assert!((b1.close - (95_043.0 + 1.0)).abs() < 1e-6);
        assert!((b1.volume - (22.0 * 2.5)).abs() < 1e-6);

        // 2. 3h from 6 one-hour bars -> exact 2 resampled 3h bars
        let tf_3h = Timeframe::parse("3h").unwrap();
        let step_3h_ms = i64::from(tf_3h.seconds) * 1_000;
        let origin_3h = (1_700_000_000_000_i64 / step_3h_ms) * step_3h_ms;
        let mut s_1h = BarSeries::new(btc.clone(), Timeframe::H1);
        for i in 0..6_i64 {
            let t = origin_3h + i * 3_600_000;
            let o = 100.0 + (i as f64) * 10.0;
            let h = o + 15.0;
            let l = o - 4.0;
            let c = o + 8.0;
            s_1h.push(Bar::new(t, o, h, l, c, 100.0 + (i as f64) * 10.0).unwrap())
                .unwrap();
        }
        let s_3h = resample_bar_series(&s_1h, tf_3h).unwrap();
        assert_eq!(s_3h.timeframe, tf_3h);
        assert_eq!(s_3h.len(), 2);
        let h0 = s_3h.get(0).unwrap();
        assert_eq!(h0.time_ms, origin_3h);
        assert!((h0.open - 100.0).abs() < 1e-6);
        assert!((h0.high - 135.0).abs() < 1e-6);
        assert!((h0.low - 96.0).abs() < 1e-6);
        assert!((h0.close - 128.0).abs() < 1e-6);
        assert!((h0.volume - (100.0 + 110.0 + 120.0)).abs() < 1e-6);
        let h1 = s_3h.get(1).unwrap();
        assert_eq!(h1.time_ms, origin_3h + step_3h_ms);
        assert!((h1.open - 130.0).abs() < 1e-6);
        assert!((h1.close - 158.0).abs() < 1e-6);
        assert!((h1.volume - (130.0 + 140.0 + 150.0)).abs() < 1e-6);

        // 3. 2D from 4 daily bars -> exact 2 resampled 2D bars
        let tf_2d = Timeframe::parse("2D").unwrap();
        let step_2d_ms = i64::from(tf_2d.seconds) * 1_000;
        let origin_2d = (1_700_000_000_000_i64 / step_2d_ms) * step_2d_ms;
        let mut s_1d = BarSeries::new(btc, Timeframe::D1);
        for i in 0..4_i64 {
            let t = origin_2d + i * 86_400_000;
            let o = 500.0 + (i as f64) * 20.0;
            s_1d.push(Bar::new(t, o, o + 30.0, o - 12.0, o + 15.0, 1_000.0).unwrap())
                .unwrap();
        }
        let s_2d = resample_bar_series(&s_1d, tf_2d).unwrap();
        assert_eq!(s_2d.timeframe, tf_2d);
        assert_eq!(s_2d.len(), 2);
        let d0 = s_2d.get(0).unwrap();
        assert_eq!(d0.time_ms, origin_2d);
        assert!((d0.open - 500.0).abs() < 1e-6);
        assert!((d0.high - 550.0).abs() < 1e-6);
        assert!((d0.low - 488.0).abs() < 1e-6);
        assert!((d0.close - 535.0).abs() < 1e-6);
        assert!((d0.volume - 2_000.0).abs() < 1e-6);
        let d1 = s_2d.get(1).unwrap();
        assert_eq!(d1.time_ms, origin_2d + step_2d_ms);
        assert!((d1.open - 540.0).abs() < 1e-6);
        assert!((d1.close - 575.0).abs() < 1e-6);
        assert!((d1.volume - 2_000.0).abs() < 1e-6);
    }

    #[test]
    fn kraken_quote_separation_rejects_fiat_usd_into_usdt_and_accepts_matching_quotes() {
        let btc_usdt = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let btc_usd = InstrumentId::new("KRAKEN:BTCUSD").unwrap();

        let kraken_fiat_usd = json!({
            "error": [],
            "result": {
                "XXBTZUSD": {
                    "bids": [["94900.0", "1.0", 1_700_000_000_i64]],
                    "asks": [["94905.0", "1.0", 1_700_000_000_i64]]
                }
            }
        });
        let kraken_usdt = json!({
            "error": [],
            "result": {
                "XBTUSDT": {
                    "bids": [["95000.0", "1.0", 1_700_000_000_i64]],
                    "asks": [["95005.0", "1.0", 1_700_000_000_i64]]
                }
            }
        });

        // Fiat XXBTZUSD must NEVER be accepted for BTCUSDT
        assert!(parse_kraken_book_json(&btc_usdt, &kraken_fiat_usd, 20, 1_700_000_000_000).is_err());
        // XBTUSDT must be accepted for BTCUSDT with quote_currency = "USDT"
        let ok_usdt = parse_kraken_book_json(&btc_usdt, &kraken_usdt, 20, 1_700_000_000_000).unwrap();
        assert_eq!(ok_usdt.quote_currency.as_deref(), Some("USDT"));

        // Fiat XXBTZUSD is accepted for KRAKEN:BTCUSD with quote_currency = "USD"
        let ok_usd = parse_kraken_book_json(&btc_usd, &kraken_fiat_usd, 20, 1_700_000_000_000).unwrap();
        assert_eq!(ok_usd.quote_currency.as_deref(), Some("USD"));
        // XBTUSDT is rejected for fiat KRAKEN:BTCUSD
        assert!(parse_kraken_book_json(&btc_usd, &kraken_usdt, 20, 1_700_000_000_000).is_err());
    }

    #[test]
    fn seed_multi_venue_liquidity_never_injects_crypto_books_onto_tradfi() {
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut agg = LiquidityAggregator::new();

        seed_multi_venue_liquidity(&mut agg, &nvda, 142.8, 1_700_000_000_000).unwrap();
        assert!(
            agg.books_for(&nvda).is_empty(),
            "TradFi equities must NOT receive fake crypto L2 order books"
        );

        seed_multi_venue_liquidity(&mut agg, &btc, 95_000.0, 1_700_000_000_000).unwrap();
        assert_eq!(agg.books_for(&btc).len(), 4);
    }

    #[test]
    fn older_candles_pagination_filters_and_resamples_cleanly() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let tf_3h = Timeframe::parse("3h").unwrap();
        let step_3h_ms = i64::from(tf_3h.seconds) * 1_000;
        let origin = (1_700_000_000_000_i64 / step_3h_ms) * step_3h_ms;

        let mut base_1h = BarSeries::new(btc, Timeframe::H1);
        for i in 0..9_i64 {
            let t = origin + i * 3_600_000;
            base_1h
                .push(Bar::new(t, 100.0 + (i as f64), 105.0 + (i as f64), 95.0, 102.0 + (i as f64), 10.0).unwrap())
                .unwrap();
        }
        // Only bars strictly older than origin + 2 * step_3h_ms (first 2 resampled 3h buckets)
        let older = filter_and_resample_older_bars(&base_1h, tf_3h, origin + 2 * step_3h_ms, 50).unwrap();
        assert_eq!(older.len(), 2);
        assert_eq!(older.first().unwrap().time_ms, origin);
        assert_eq!(older.get(1).unwrap().time_ms, origin + step_3h_ms);
        assert!((older.first().unwrap().volume - 30.0).abs() < 1e-6);
    }

    #[test]
    fn parses_crypto_derivatives_and_fear_and_greed_fixtures() {
        let prem = json!({
            "symbol": "BTCUSDT",
            "markPrice": "95100.50",
            "indexPrice": "95090.00",
            "lastFundingRate": "0.00010000",
            "nextFundingTime": 1_700_006_400_000_i64
        });
        let oi = json!({
            "symbol": "BTCUSDT",
            "openInterest": "82500.25"
        });
        let ls = json!([
            { "longShortRatio": "1.65", "longAccount": "0.6226", "shortAccount": "0.3774" }
        ]);
        let deriv = parse_binance_derivatives_json(
            "BTCUSDT",
            Some(&prem),
            Some(&oi),
            Some(&ls),
            1_700_000_000_000,
        )
        .unwrap();
        assert!(deriv.live);
        assert_eq!(deriv.source, "Binance Futures");
        assert!((deriv.funding_rate - 0.0001).abs() < 1e-9);
        assert!((deriv.annualized_funding_pct - 10.95).abs() < 1e-6);
        assert!((deriv.open_interest - 82_500.25).abs() < 1e-6);
        assert!((deriv.long_short_ratio - 1.65).abs() < 1e-6);
        assert!((deriv.long_account_pct - 62.26).abs() < 1e-4);

        let fng_json = json!({
            "name": "Fear and Greed Index",
            "data": [
                { "value": "72", "value_classification": "Greed", "timestamp": "1700000000" },
                { "value": "66", "value_classification": "Greed", "timestamp": "1699913600" }
            ]
        });
        let fng = parse_fear_and_greed_json(&fng_json).unwrap();
        assert!(fng.live);
        assert_eq!(fng.value, 72);
        assert_eq!(fng.classification, "Greed");
        assert_eq!(fng.previous_value, Some(66));
        assert_eq!(fng.timestamp_ms, 1_700_000_000_000);
    }

    #[test]
    fn parses_iso_dates_and_selects_bars_around_target() {
        assert_eq!(parse_iso_timestamp_ms("1970-01-01").unwrap(), 0);
        assert_eq!(
            parse_iso_timestamp_ms("2025-12-18 09:34:44").unwrap(),
            1_766_050_484_000
        );
        assert_eq!(
            parse_iso_timestamp_ms("2025-12-18T09:34Z").unwrap(),
            1_766_050_440_000
        );
        assert_eq!(
            parse_iso_timestamp_ms("2024-02-29").unwrap(),
            1_709_164_800_000
        );
        assert_eq!(
            parse_iso_timestamp_ms("1766050484000").unwrap(),
            1_766_050_484_000
        );
        // Invalid calendar dates must error cleanly
        assert!(parse_iso_timestamp_ms("2025-02-29").is_err());
        assert!(parse_iso_timestamp_ms("2025-13-01").is_err());
        assert!(parse_iso_timestamp_ms("not-a-date").is_err());
        assert!(parse_iso_timestamp_ms("").is_err());

        // `select_bars_around_target` centers cleanly around the target bar
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut s = BarSeries::new(btc.clone(), Timeframe::H1);
        let origin = 1_700_000_000_000_i64;
        for i in 0..100_i64 {
            let t = origin + i * 3_600_000;
            s.push(Bar::new(t, 100.0, 105.0, 95.0, 102.0, 50.0).unwrap())
                .unwrap();
        }
        let target = origin + 50 * 3_600_000;
        let centered = select_bars_around_target(&s, Timeframe::H1, target, 20).unwrap();
        assert_eq!(centered.len(), 20);
        assert_eq!(centered.first().unwrap().time_ms, origin + 40 * 3_600_000);
        assert_eq!(centered.last().unwrap().time_ms, origin + 59 * 3_600_000);

        // `fetch_candles_around` rejects non-positive target_ms without network I/O
        assert!(fetch_candles_around(&btc, Timeframe::H1, 0, 50).is_err());
        assert!(fetch_candles_around(&btc, Timeframe::H1, -1000, 50).is_err());
    }

    #[test]
    fn normalizes_all_six_tradingview_asset_classes_and_international_tickers() {
        let cases = [
            ("NASDAQ:PLTR", "PLTR"),
            ("NYSE:BRK.B", "BRK-B"),
            ("AMEX:SPY", "SPY"),
            ("ARCA:GLD", "GLD"),
            ("IDX:BBRI.JK", "BBRI.JK"),
            ("TSE:7203.T", "7203.T"),
            ("INDEX:SPX", "^GSPC"),
            ("INDEX:NDX", "^NDX"),
            ("INDEX:DJI", "^DJI"),
            ("INDEX:VIX", "^VIX"),
            ("INDEX:DXY", "DX-Y.NYB"),
            ("INDEX:RUT", "^RUT"),
            ("INDEX:FTSE", "^FTSE"),
            ("INDEX:N225", "^N225"),
            ("INDEX:HSI", "^HSI"),
            ("FX:EURUSD", "EURUSD=X"),
            ("FX:GBPUSD", "GBPUSD=X"),
            ("FX:USDJPY", "USDJPY=X"),
            ("FX:AUDUSD", "AUDUSD=X"),
            ("FX:USDCAD", "USDCAD=X"),
            ("FX:USDCHF", "USDCHF=X"),
            ("FX:NZDUSD", "NZDUSD=X"),
            ("FX:EURJPY", "EURJPY=X"),
            ("FX:GBPJPY", "GBPJPY=X"),
            ("FX:USDIDR", "USDIDR=X"),
            ("COMMODITY:XAUUSD", "GC=F"),
            ("COMMODITY:XAGUSD", "SI=F"),
            ("COMMODITY:WTI", "CL=F"),
            ("COMMODITY:BRENT", "BZ=F"),
            ("COMMODITY:NATGAS", "NG=F"),
            ("COMMODITY:COPPER", "HG=F"),
            ("BOND:US10Y", "^TNX"),
            ("BOND:US30Y", "^TYX"),
            ("BOND:US02Y", "2YY=F"),
            ("BOND:US13W", "^IRX"),
        ];
        for (raw, expected) in cases {
            let inst = InstrumentId::new(raw).unwrap();
            assert!(!is_crypto_instrument(&inst), "{raw} must not be classified as crypto");
            assert_eq!(normalize_yahoo_symbol(&inst), expected, "mismatch for {raw}");
        }

        let perp = InstrumentId::new("BINANCE_PERP:BTCUSDT.P").unwrap();
        assert!(is_crypto_instrument(&perp));
        assert!(is_binance_perp_instrument(&perp));
        assert_eq!(normalize_binance_symbol(&perp), "BTCUSDT");

        let cb_usd = InstrumentId::new("COINBASE:BTCUSD").unwrap();
        let bin_usdt = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        assert_eq!(normalize_coinbase_product_id(&cb_usd), "BTC-USD");
        assert_eq!(normalize_coinbase_product_id(&bin_usdt), "BTC-USDT");
    }

    #[test]
    fn parses_coinbase_candles_book_and_iso_utc_roundtrip() {
        let cb_usd = InstrumentId::new("COINBASE:BTCUSD").unwrap();
        let bin_usdt = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // Coinbase returns [time_sec, low, high, open, close, volume] newest-first
        let candles_json = json!([
            [1_700_000_900_i64, 47_050.0, 47_290.0, 47_180.0, 47_250.0, 27.5],
            [1_700_000_000_i64, 47_000.0, 47_210.0, 47_100.0, 47_180.0, 42.2]
        ]);
        let series = parse_coinbase_candles_json(&cb_usd, Timeframe::M15, &candles_json).unwrap();
        assert_eq!(series.len(), 2);
        let b0 = series.get(0).unwrap();
        assert_eq!(b0.time_ms, 1_700_000_000_000);
        assert!((b0.open - 47_100.0).abs() < 1e-6);
        assert!((b0.high - 47_210.0).abs() < 1e-6);
        assert!((b0.low - 47_000.0).abs() < 1e-6);
        assert!((b0.close - 47_180.0).abs() < 1e-6);
        assert!((b0.volume - 42.2).abs() < 1e-6);

        // Coinbase timeframe base divisor (4h -> 1h x 4)
        assert_eq!(select_coinbase_base_timeframe(Timeframe::H4), (Timeframe::H1, 4));
        assert_eq!(select_coinbase_base_timeframe(Timeframe::M15), (Timeframe::M15, 1));

        // Coinbase L2 book preserves exact quote currency (USD vs USDT) & truncates levels
        let book_json = json!({
            "bids": [["47181.05", "0.50", 2], ["47180.00", "1.20", 1], ["47179.00", "2.00", 3]],
            "asks": [["47182.00", "0.40", 1], ["47183.00", "0.80", 2], ["47184.00", "1.50", 1]]
        });
        let book_usd =
            parse_coinbase_book_json(&cb_usd, &book_json, 2, 19, 1_700_000_000_000).unwrap();
        assert_eq!(book_usd.venue.as_str(), "coinbase");
        assert_eq!(book_usd.bids.len(), 2);
        assert_eq!(book_usd.asks.len(), 2);
        assert_eq!(book_usd.quote_currency.as_deref(), Some("USD"));

        let book_usdt =
            parse_coinbase_book_json(&bin_usdt, &book_json, 2, 19, 1_700_000_000_000).unwrap();
        assert_eq!(book_usdt.quote_currency.as_deref(), Some("USDT"));

        // ISO UTC roundtrip
        let ts = parse_iso_timestamp_ms("2026-12-19T13:20:02Z").unwrap();
        assert_eq!(format_iso_utc_from_ms(ts), "2026-12-19T13:20:02Z");
        assert_eq!(format_iso_utc_from_ms(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn binance_spot_api_hosts_prioritize_global_binance_vision_mirror() {
        assert_eq!(
            BINANCE_SPOT_API_HOSTS.first().copied(),
            Some("https://data-api.binance.vision")
        );
        assert!(BINANCE_SPOT_API_HOSTS.contains(&"https://api.binance.com"));
    }
}
