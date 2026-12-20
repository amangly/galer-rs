use crate::stream::{
    LiveStreamEvent, MarketSession, StreamTelemetry, WS_CONNECT_TIMEOUT,
    configure_low_latency_socket, connect_ws_with_timeout,
};
use crate::now_ms;
use galer_types::InstrumentId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::Message;

pub const YAHOO_WS_URLS: [&str; 2] = [
    "wss://streamer.finance.yahoo.com/",
    "wss://streamer.finance.yahoo.com/?version=2",
];

const RECONNECT_SLICE_MS: u64 = 50;
const INITIAL_BACKOFF_MS: u64 = 150;
const MAX_BACKOFF_MS: u64 = 2_500;
const YAHOO_PING_INTERVAL: Duration = Duration::from_secs(20);

/// Decoded Yahoo Finance real-time WebSocket `PricingData` protobuf payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct YahooPricingData {
    pub id: String,
    pub price: f64,
    pub time_ms: i64,
    pub currency: Option<String>,
    pub exchange: Option<String>,
    pub quote_type: Option<i32>,
    pub market_hours: Option<i32>,
    pub session: MarketSession,
    pub change_percent: Option<f64>,
    pub day_volume: Option<i64>,
    pub day_high: Option<f64>,
    pub day_low: Option<f64>,
    pub change: Option<f64>,
    pub open_price: Option<f64>,
    pub previous_close: Option<f64>,
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    pub short_name: Option<String>,
}

const fn b64_decode_val(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// Pure-Rust RFC 4648 base64 decoder (standard and URL-safe alphabets, ignores ASCII whitespace).
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() / 4).saturating_mul(3));
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    let mut valid_chars: usize = 0;
    let mut seen_pad = false;

    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            seen_pad = true;
            continue;
        }
        if seen_pad {
            return None;
        }
        let val = b64_decode_val(byte)?;
        buf = (buf << 6) | u32::from(val);
        bits = bits.saturating_add(6);
        valid_chars = valid_chars.saturating_add(1);
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }

    if valid_chars == 0 || valid_chars % 4 == 1 {
        return None;
    }
    Some(out)
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    for _ in 0..10 {
        let byte = *bytes.get(*pos)?;
        *pos = pos.checked_add(1)?;
        val |= u64::from(byte & 0x7F).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(val);
        }
        shift = shift.saturating_add(7);
    }
    None
}

const fn zigzag_decode_i64(u: u64) -> i64 {
    ((u >> 1) as i64) ^ (-((u & 1) as i64))
}

fn read_fixed32_f64(bytes: &[u8], pos: &mut usize) -> Option<f64> {
    let end = pos.checked_add(4)?;
    let slice = bytes.get(*pos..end)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    *pos = end;
    let f = f64::from(f32::from_le_bytes(arr));
    f.is_finite().then_some(f)
}

fn read_fixed64_f64(bytes: &[u8], pos: &mut usize) -> Option<f64> {
    let end = pos.checked_add(8)?;
    let slice = bytes.get(*pos..end)?;
    let arr: [u8; 8] = slice.try_into().ok()?;
    *pos = end;
    let f = f64::from_le_bytes(arr);
    f.is_finite().then_some(f)
}

fn read_length_delimited<'a>(bytes: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let len_u64 = read_varint(bytes, pos)?;
    let len = usize::try_from(len_u64).ok()?;
    let end = pos.checked_add(len)?;
    let slice = bytes.get(*pos..end)?;
    *pos = end;
    Some(slice)
}

fn classify_yahoo_session(
    id: &str,
    exchange: Option<&str>,
    quote_type: Option<i32>,
    market_hours: Option<i32>,
) -> MarketSession {
    // Yahoo PricingData.QuoteType::CRYPTOCURRENCY == 41, exchange == "CCC"
    if quote_type == Some(41)
        || exchange.is_some_and(|ex| ex.eq_ignore_ascii_case("CCC"))
        || id.ends_with("-USD")
        || id.ends_with("-USDT")
    {
        return MarketSession::Crypto24x7;
    }
    match market_hours {
        Some(0) => MarketSession::PreMarket,
        Some(1) => MarketSession::Regular,
        Some(2) => MarketSession::PostMarket,
        Some(3) => MarketSession::Closed,
        // Proto3 omits enum value 0 (PRE_MARKET) on the wire when quote_type is populated.
        None if quote_type.is_some() => MarketSession::PreMarket,
        _ => MarketSession::Regular,
    }
}

/// Pure-Rust Protobuf wire decoder for Yahoo Finance `PricingData` binary payloads.
pub fn decode_yahoo_pricing_protobuf(bytes: &[u8]) -> Option<YahooPricingData> {
    if bytes.is_empty() {
        return None;
    }

    let mut pos: usize = 0;
    let mut id = String::new();
    let mut price: Option<f64> = None;
    let mut time_raw: Option<i64> = None;
    let mut currency: Option<String> = None;
    let mut exchange: Option<String> = None;
    let mut quote_type: Option<i32> = None;
    let mut market_hours: Option<i32> = None;
    let mut change_percent: Option<f64> = None;
    let mut day_volume: Option<i64> = None;
    let mut vol_24hr: Option<i64> = None;
    let mut day_high: Option<f64> = None;
    let mut day_low: Option<f64> = None;
    let mut change: Option<f64> = None;
    let mut short_name: Option<String> = None;
    let mut open_price: Option<f64> = None;
    let mut previous_close: Option<f64> = None;
    let mut bid: Option<f64> = None;
    let mut ask: Option<f64> = None;

    while pos < bytes.len() {
        let tag = read_varint(bytes, &mut pos)?;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;

        match wire_type {
            0 => {
                let raw = read_varint(bytes, &mut pos)?;
                match field_num {
                    3 => time_raw = Some(zigzag_decode_i64(raw)),
                    6 => quote_type = i32::try_from(raw).ok(),
                    7 => market_hours = i32::try_from(raw).ok(),
                    9 => day_volume = Some(zigzag_decode_i64(raw).max(0)),
                    28 => vol_24hr = Some(zigzag_decode_i64(raw).max(0)),
                    _ => {}
                }
            }
            1 => {
                let val = read_fixed64_f64(bytes, &mut pos);
                if field_num == 2 && price.is_none() {
                    price = val.filter(|p| *p > 0.0);
                }
            }
            2 => {
                let slice = read_length_delimited(bytes, &mut pos)?;
                if let Ok(text) = std::str::from_utf8(slice) {
                    let trimmed = text.trim();
                    match field_num {
                        1 => id = trimmed.to_owned(),
                        4 if !trimmed.is_empty() => currency = Some(trimmed.to_owned()),
                        5 if !trimmed.is_empty() => exchange = Some(trimmed.to_owned()),
                        13 if !trimmed.is_empty() => short_name = Some(trimmed.to_owned()),
                        _ => {}
                    }
                }
            }
            5 => {
                let val = read_fixed32_f64(bytes, &mut pos);
                match field_num {
                    2 => price = val.filter(|p| *p > 0.0),
                    8 => change_percent = val,
                    10 => day_high = val.filter(|v| *v > 0.0),
                    11 => day_low = val.filter(|v| *v > 0.0),
                    12 => change = val,
                    15 => open_price = val.filter(|v| *v > 0.0),
                    16 => previous_close = val.filter(|v| *v > 0.0),
                    23 => bid = val.filter(|v| *v > 0.0),
                    25 => ask = val.filter(|v| *v > 0.0),
                    _ => {}
                }
            }
            _ => return None,
        }
    }

    if id.is_empty() {
        return None;
    }
    let price = price.filter(|p| p.is_finite() && *p > 0.0)?;
    let time_ms = match time_raw {
        Some(t) if t > 0 && t < 10_000_000_000 => t.saturating_mul(1_000),
        Some(t) if t > 0 => t,
        _ => now_ms(),
    };
    let effective_volume = day_volume.or(vol_24hr);
    let session = classify_yahoo_session(&id, exchange.as_deref(), quote_type, market_hours);

    Some(YahooPricingData {
        id,
        price,
        time_ms,
        currency,
        exchange,
        quote_type,
        market_hours,
        session,
        change_percent,
        day_volume: effective_volume,
        day_high,
        day_low,
        change,
        open_price,
        previous_close,
        bid,
        ask,
        short_name,
    })
}

/// Decodes a Yahoo Finance WebSocket text frame (supports both raw base64 frames from
/// `wss://streamer.finance.yahoo.com/` and JSON `{"message":"<base64>"}` frames from `?version=2`).
pub fn decode_yahoo_ws_message(raw: &str) -> Option<YahooPricingData> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        let root: Value = serde_json::from_str(trimmed).ok()?;
        let msg = root.get("message").and_then(Value::as_str)?;
        let bytes = decode_base64(msg)?;
        return decode_yahoo_pricing_protobuf(&bytes);
    }
    let bytes = decode_base64(trimmed)?;
    decode_yahoo_pricing_protobuf(&bytes)
}

fn is_yahoo_intl_suffix(suffix: &str) -> bool {
    matches!(
        suffix,
        "JK" | "T"
            | "L"
            | "TO"
            | "HK"
            | "NS"
            | "BO"
            | "AX"
            | "DE"
            | "PA"
            | "AS"
            | "SW"
            | "SI"
            | "KS"
            | "KQ"
            | "TW"
            | "TWO"
            | "SA"
            | "SS"
            | "SZ"
            | "F"
            | "MI"
            | "MC"
            | "BR"
            | "ST"
            | "CO"
            | "OL"
            | "HE"
            | "VI"
            | "IR"
            | "LS"
            | "WA"
            | "PR"
            | "TA"
            | "SR"
            | "JO"
            | "NZ"
            | "MX"
            | "V"
            | "CN"
            | "NE"
            | "NYB"
    )
}

fn is_asset_tag_only(sym: &str) -> bool {
    matches!(
        sym,
        "STOCK"
            | "STOCKS"
            | "EQUITY"
            | "ETF"
            | "ETFS"
            | "FX"
            | "FOREX"
            | "COMMODITY"
            | "COMMODITIES"
            | "INDEX"
            | "INDICES"
            | "BOND"
            | "BONDS"
            | "CRYPTO"
    )
}

/// Maps a GALER [`InstrumentId`] to its corresponding Yahoo Finance WebSocket ticker symbol.
///
/// Examples:
/// - `NASDAQ:NVDA` -> `NVDA`
/// - `NYSE:SPY` -> `SPY`
/// - `INDEX:SPX` -> `^GSPC`
/// - `INDEX:DXY` -> `DX-Y.NYB`
/// - `FX:EURUSD` -> `EURUSD=X`
/// - `COMMODITY:XAUUSD` / `COMMODITY:GOLD` -> `GC=F`
/// - `COMMODITY:WTI` / `COMMODITY:USOIL` -> `CL=F`
/// - `BOND:US10Y` -> `^TNX`
pub fn to_yahoo_ws_ticker(instrument: &InstrumentId) -> Option<String> {
    let exchange = instrument.exchange_part().unwrap_or("");
    let raw_sym = if is_asset_tag_only(instrument.symbol_part()) {
        exchange
    } else {
        instrument.symbol_part()
    };
    let ticker = raw_sym.trim().to_ascii_uppercase();
    if ticker.is_empty() {
        return None;
    }

    // Indices
    if matches!(exchange, "INDEX" | "INDICES" | "SP" | "CBOE" | "TVC" | "") {
        let mapped = match ticker.as_str() {
            "SPX" | "SP500" | "GSPC" => Some("^GSPC"),
            "NDX" | "NAS100" | "NASDAQ100" => Some("^NDX"),
            "IXIC" | "COMP" => Some("^IXIC"),
            "DJI" | "DJIA" | "US30" => Some("^DJI"),
            "VIX" => Some("^VIX"),
            "RUT" | "US2000" => Some("^RUT"),
            "DXY" | "USDX" => Some("DX-Y.NYB"),
            "FTSE" | "UK100" => Some("^FTSE"),
            "DAX" | "GDAXI" | "DE40" => Some("^GDAXI"),
            "CAC" | "FCHI" | "FR40" => Some("^FCHI"),
            "N225" | "NI225" | "JP225" => Some("^N225"),
            "HSI" | "HK50" => Some("^HSI"),
            "SSEC" | "SHCOMP" => Some("000001.SS"),
            "STI" => Some("^STI"),
            "AXJO" | "ASX200" => Some("^AXJO"),
            "KS11" | "KOSPI" => Some("^KS11"),
            "BSESN" | "SENSEX" => Some("^BSESN"),
            "NSEI" | "NIFTY" | "NIFTY50" => Some("^NSEI"),
            "JKSE" | "IHSG" => Some("^JKSE"),
            "STOXX50E" | "SX5E" => Some("^STOXX50E"),
            _ => None,
        };
        if let Some(m) = mapped {
            return Some(m.to_owned());
        }
    }

    // Bonds & Sovereign Yields
    if matches!(
        exchange,
        "BOND" | "BONDS" | "RATES" | "TREASURY" | "TVC" | "FRED" | ""
    ) {
        let mapped = match ticker.as_str() {
            "US10Y" | "TNX" => Some("^TNX"),
            "US30Y" | "TYX" => Some("^TYX"),
            "US05Y" | "US5Y" | "FVX" => Some("^FVX"),
            "US13W" | "US3M" | "IRX" => Some("^IRX"),
            "US02Y" | "US2Y" => Some("2YY=F"),
            _ => None,
        };
        if let Some(m) = mapped {
            return Some(m.to_owned());
        }
    }

    // Commodities & Futures
    let clean_comm = ticker.replace(['/', '-', '_'], "");
    match clean_comm.as_str() {
        "XAUUSD" | "GOLD" | "XAU" => return Some("GC=F".to_owned()),
        "XAGUSD" | "SILVER" | "XAG" => return Some("SI=F".to_owned()),
        "WTI" | "USOIL" | "CRUDE" | "WTIUSD" => return Some("CL=F".to_owned()),
        "BRENT" | "UKOIL" => return Some("BZ=F".to_owned()),
        "NATGAS" => return Some("NG=F".to_owned()),
        "COPPER" | "XCUUSD" => return Some("HG=F".to_owned()),
        "PLATINUM" | "XPTUSD" => return Some("PL=F".to_owned()),
        "PALLADIUM" | "XPDUSD" => return Some("PA=F".to_owned()),
        "CORN" => return Some("ZC=F".to_owned()),
        "WHEAT" => return Some("ZW=F".to_owned()),
        "SOYBEAN" | "SOYBEANS" => return Some("ZS=F".to_owned()),
        _ => {}
    }
    if matches!(
        exchange,
        "COMMODITY" | "COMMODITIES" | "CME" | "COMEX" | "NYMEX" | "CBOT"
    ) {
        let mapped = match clean_comm.as_str() {
            "GC" => Some("GC=F"),
            "SI" => Some("SI=F"),
            "CL" => Some("CL=F"),
            "BZ" => Some("BZ=F"),
            "NG" => Some("NG=F"),
            "HG" => Some("HG=F"),
            "PL" => Some("PL=F"),
            "PA" => Some("PA=F"),
            "ES" | "ES1" => Some("ES=F"),
            "NQ" | "NQ1" => Some("NQ=F"),
            "YM" | "YM1" => Some("YM=F"),
            "RTY" | "RTY1" => Some("RTY=F"),
            "ZC" => Some("ZC=F"),
            "ZW" => Some("ZW=F"),
            "ZS" => Some("ZS=F"),
            _ => None,
        };
        if let Some(m) = mapped {
            return Some(m.to_owned());
        }
    }

    // Forex pairs
    let fx_clean = ticker.replace(['/', '-', '_'], "");
    let is_known_fx = matches!(
        fx_clean.as_str(),
        "EURUSD"
            | "GBPUSD"
            | "USDJPY"
            | "AUDUSD"
            | "USDCAD"
            | "USDCHF"
            | "NZDUSD"
            | "EURJPY"
            | "GBPJPY"
            | "EURGBP"
            | "AUDJPY"
            | "EURCHF"
            | "USDIDR"
            | "USDCNH"
            | "USDCNY"
            | "USDHKD"
            | "USDSGD"
            | "USDINR"
            | "USDKRW"
            | "USDMXN"
            | "USDBRL"
            | "USDTRY"
            | "USDZAR"
    );
    if is_known_fx
        || (matches!(exchange, "FX" | "FOREX" | "LMAX" | "OANDA")
            && fx_clean.len() == 6
            && fx_clean.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Some(format!("{fx_clean}=X"));
    }

    // Crypto pairs (when mapped to Yahoo format e.g. BTC-USD)
    if crate::stream::is_crypto_or_perp_instrument(instrument) {
        let (base, _) = crate::stream::stream_crypto_base_quote(instrument);
        return Some(format!("{base}-USD"));
    }

    // Equities / ETFs (preserve international Yahoo suffixes like BBRI.JK, 7203.T, SHEL.L;
    // convert US share class dots like BRK.B -> BRK-B)
    if let Some((stem, suffix)) = ticker.rsplit_once('.') {
        if is_yahoo_intl_suffix(suffix) {
            return Some(ticker);
        }
        return Some(format!("{stem}-{suffix}"));
    }

    Some(ticker)
}

/// Inverse mapping from a Yahoo Finance WebSocket ticker ID to a canonical GALER [`InstrumentId`].
pub fn from_yahoo_ws_ticker(yahoo_ticker: &str) -> Option<InstrumentId> {
    let t = yahoo_ticker.trim().to_ascii_uppercase();
    if t.is_empty() {
        return None;
    }

    let known = match t.as_str() {
        "^GSPC" => Some("INDEX:SPX"),
        "^NDX" => Some("INDEX:NDX"),
        "^IXIC" => Some("INDEX:IXIC"),
        "^DJI" => Some("INDEX:DJI"),
        "^VIX" => Some("INDEX:VIX"),
        "^RUT" => Some("INDEX:RUT"),
        "DX-Y.NYB" => Some("INDEX:DXY"),
        "^FTSE" => Some("INDEX:FTSE"),
        "^GDAXI" => Some("INDEX:DAX"),
        "^FCHI" => Some("INDEX:CAC"),
        "^N225" => Some("INDEX:N225"),
        "^HSI" => Some("INDEX:HSI"),
        "000001.SS" => Some("INDEX:SSEC"),
        "^STI" => Some("INDEX:STI"),
        "^AXJO" => Some("INDEX:AXJO"),
        "^KS11" => Some("INDEX:KS11"),
        "^BSESN" => Some("INDEX:BSESN"),
        "^NSEI" => Some("INDEX:NIFTY"),
        "^JKSE" => Some("INDEX:JKSE"),
        "^STOXX50E" => Some("INDEX:STOXX50E"),
        "^TNX" => Some("BOND:US10Y"),
        "^TYX" => Some("BOND:US30Y"),
        "^FVX" => Some("BOND:US05Y"),
        "^IRX" => Some("BOND:US13W"),
        "2YY=F" => Some("BOND:US02Y"),
        "GC=F" => Some("COMMODITY:XAUUSD"),
        "SI=F" => Some("COMMODITY:XAGUSD"),
        "CL=F" => Some("COMMODITY:WTI"),
        "BZ=F" => Some("COMMODITY:BRENT"),
        "NG=F" => Some("COMMODITY:NATGAS"),
        "HG=F" => Some("COMMODITY:COPPER"),
        "PL=F" => Some("COMMODITY:PLATINUM"),
        "PA=F" => Some("COMMODITY:PALLADIUM"),
        "ZC=F" => Some("COMMODITY:CORN"),
        "ZW=F" => Some("COMMODITY:WHEAT"),
        "ZS=F" => Some("COMMODITY:SOYBEAN"),
        "ES=F" => Some("CME:ES"),
        "NQ=F" => Some("CME:NQ"),
        "YM=F" => Some("CME:YM"),
        "RTY=F" => Some("CME:RTY"),
        _ => None,
    };
    if let Some(id_str) = known {
        return InstrumentId::new(id_str).ok();
    }

    if let Some(fx_pair) = t.strip_suffix("=X")
        && fx_pair.len() == 6
        && fx_pair.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return InstrumentId::new(format!("FX:{fx_pair}")).ok();
    }

    if let Some(base) = t.strip_suffix("-USD")
        && !base.is_empty()
        && base.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return InstrumentId::new(format!("BINANCE:{base}USDT")).ok();
    }

    if let Some(stem) = t.strip_suffix("=F")
        && !stem.is_empty()
    {
        return InstrumentId::new(format!("CME:{stem}")).ok();
    }

    if let Some(idx) = t.strip_prefix('^')
        && !idx.is_empty()
    {
        return InstrumentId::new(format!("INDEX:{idx}")).ok();
    }

    let exchange = if matches!(
        t.as_str(),
        "SPY"
            | "IWM"
            | "DIA"
            | "XLF"
            | "XLE"
            | "XLK"
            | "XLV"
            | "GLD"
            | "SLV"
            | "TLT"
            | "VTI"
            | "VOO"
            | "JPM"
            | "BAC"
            | "WMT"
            | "KO"
            | "DIS"
            | "BA"
            | "V"
            | "MA"
            | "BRK-B"
            | "BRK-A"
            | "UNH"
            | "XOM"
            | "CVX"
            | "JNJ"
            | "PG"
            | "HD"
    ) {
        "NYSE"
    } else if t.contains('.') {
        "GLOBAL"
    } else {
        "NASDAQ"
    };

    InstrumentId::new(format!("{exchange}:{t}")).ok()
}

/// Handle to a background Yahoo Finance real-time Protobuf WebSocket worker.
///
/// Supports dynamic live subscription updates (`update_tickers`), exponential reconnect backoff,
/// `TCP_NODELAY`, and clean worker shutdown on drop.
#[derive(Debug)]
pub struct YahooWsHandle {
    stop: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    tickers: Arc<Mutex<Vec<String>>>,
    generation: Arc<AtomicU64>,
    rx: Receiver<YahooPricingData>,
}

impl YahooWsHandle {
    /// Replaces the live Yahoo Finance subscription set; diffs are sent over the open WebSocket
    /// without reconnecting.
    pub fn update_tickers(&self, tickers: &[String]) {
        let deduped: Vec<String> = tickers
            .iter()
            .map(|t| t.trim().to_ascii_uppercase())
            .filter(|t| !t.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if let Ok(mut guard) = self.tickers.lock() {
            if *guard == deduped {
                return;
            }
            *guard = deduped;
            self.generation.fetch_add(1, Ordering::Release);
        }
    }

    /// Drains up to `max` decoded `YahooPricingData` updates without blocking.
    pub fn try_recv_batch(&self, max: usize) -> Vec<YahooPricingData> {
        let mut out = Vec::with_capacity(max.min(256));
        for _ in 0..max {
            match self.rx.try_recv() {
                Ok(item) => out.push(item),
                Err(_) => break,
            }
        }
        out
    }

    /// Returns `true` while the Yahoo Finance WebSocket connection is live.
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Signals the background WebSocket worker thread to terminate cleanly.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for YahooWsHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn snapshot_tickers(lock: &Mutex<Vec<String>>) -> Vec<String> {
    lock.lock().map(|g| g.clone()).unwrap_or_default()
}

fn sleep_interruptible(stop: &AtomicBool, total_ms: u64) -> bool {
    let slices = (total_ms / RECONNECT_SLICE_MS).max(1);
    for _ in 0..slices {
        if stop.load(Ordering::Acquire) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(RECONNECT_SLICE_MS));
    }
    stop.load(Ordering::Acquire)
}

/// Starts a background auto-reconnecting Yahoo Finance Live Protobuf WebSocket worker.
pub fn start_yahoo_ws(initial_tickers: Vec<String>) -> Option<YahooWsHandle> {
    let deduped: Vec<String> = initial_tickers
        .into_iter()
        .map(|t| t.trim().to_ascii_uppercase())
        .filter(|t| !t.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let connected = Arc::new(AtomicBool::new(false));
    let tickers = Arc::new(Mutex::new(deduped));
    let generation = Arc::new(AtomicU64::new(1));

    let w_stop = Arc::clone(&stop);
    let w_conn = Arc::clone(&connected);
    let w_tickers = Arc::clone(&tickers);
    let w_gen = Arc::clone(&generation);

    let spawn_res = std::thread::Builder::new()
        .name("galer-ws-yahoo".to_owned())
        .spawn(move || {
            let mut host_idx: usize = 0;
            let mut backoff_ms = INITIAL_BACKOFF_MS;

            while !w_stop.load(Ordering::Acquire) {
                let desired = snapshot_tickers(&w_tickers);
                if desired.is_empty() {
                    w_conn.store(false, Ordering::Release);
                    if sleep_interruptible(&w_stop, 200) {
                        break;
                    }
                    continue;
                }

                let url = YAHOO_WS_URLS
                    .get(host_idx % YAHOO_WS_URLS.len())
                    .copied()
                    .unwrap_or("wss://streamer.finance.yahoo.com/");

                match connect_ws_with_timeout(url, &w_stop, WS_CONNECT_TIMEOUT) {
                    Ok((mut socket, _)) => {
                        configure_low_latency_socket(socket.get_mut());
                        backoff_ms = INITIAL_BACKOFF_MS;

                        let mut applied_gen = w_gen.load(Ordering::Acquire);
                        let mut active_set: BTreeSet<String> = desired.iter().cloned().collect();
                        let sub_msg = json!({ "subscribe": desired }).to_string();
                        if socket.send(Message::Text(sub_msg.into())).is_err() {
                            let _ = socket.close(None);
                            host_idx = host_idx.wrapping_add(1);
                            continue;
                        }

                        w_conn.store(true, Ordering::Release);
                        let mut last_ping = Instant::now();

                        while !w_stop.load(Ordering::Acquire) {
                            // Apply dynamic subscription diffs live without reconnecting
                            let cur_gen = w_gen.load(Ordering::Acquire);
                            if cur_gen != applied_gen {
                                applied_gen = cur_gen;
                                let next_vec = snapshot_tickers(&w_tickers);
                                let next_set: BTreeSet<String> = next_vec.into_iter().collect();
                                let to_remove: Vec<String> =
                                    active_set.difference(&next_set).cloned().collect();
                                let to_add: Vec<String> =
                                    next_set.difference(&active_set).cloned().collect();
                                if !to_remove.is_empty() {
                                    let unsub = json!({ "unsubscribe": to_remove }).to_string();
                                    if socket.send(Message::Text(unsub.into())).is_err() {
                                        break;
                                    }
                                }
                                if !to_add.is_empty() {
                                    let sub = json!({ "subscribe": to_add }).to_string();
                                    if socket.send(Message::Text(sub.into())).is_err() {
                                        break;
                                    }
                                }
                                active_set = next_set;
                                if active_set.is_empty() {
                                    break;
                                }
                            }

                            if last_ping.elapsed() >= YAHOO_PING_INTERVAL {
                                last_ping = Instant::now();
                                if socket.send(Message::Ping(b"galer-yh".to_vec().into())).is_err()
                                {
                                    break;
                                }
                            }

                            match socket.read() {
                                Ok(Message::Text(txt)) => {
                                    if let Some(pricing) = decode_yahoo_ws_message(&txt)
                                        && tx.send(pricing).is_err()
                                    {
                                        w_stop.store(true, Ordering::Release);
                                        break;
                                    }
                                }
                                Ok(Message::Binary(bin)) => {
                                    if let Some(pricing) = decode_yahoo_pricing_protobuf(&bin)
                                        && tx.send(pricing).is_err()
                                    {
                                        w_stop.store(true, Ordering::Release);
                                        break;
                                    }
                                }
                                Ok(Message::Ping(payload)) => {
                                    if socket.send(Message::Pong(payload)).is_err() {
                                        break;
                                    }
                                }
                                Ok(Message::Close(_)) => break,
                                Ok(_) => {}
                                Err(tungstenite::Error::Io(ref io_err))
                                    if matches!(
                                        io_err.kind(),
                                        ErrorKind::WouldBlock
                                            | ErrorKind::TimedOut
                                            | ErrorKind::Interrupted
                                    ) => {}
                                Err(_) => break,
                            }
                        }

                        w_conn.store(false, Ordering::Release);
                        let _ = socket.close(None);
                    }
                    Err(_) => {
                        w_conn.store(false, Ordering::Release);
                    }
                }

                host_idx = host_idx.wrapping_add(1);
                if sleep_interruptible(&w_stop, backoff_ms) {
                    break;
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
            w_conn.store(false, Ordering::Release);
        });

    if spawn_res.is_err() {
        return None;
    }

    Some(YahooWsHandle {
        stop,
        connected,
        tickers,
        generation,
        rx,
    })
}

/// Spawns a Yahoo Finance Live Protobuf WebSocket worker emitting [`LiveStreamEvent`]s
/// directly into an active chart's [`crate::stream::LiveStreamHandle`] channel.
pub(crate) fn spawn_yahoo_stream_for_instrument(
    instrument: InstrumentId,
    tx: Sender<LiveStreamEvent>,
    stop: Arc<AtomicBool>,
    telemetry: Arc<StreamTelemetry>,
) -> bool {
    let Some(yahoo_ticker) = to_yahoo_ws_ticker(&instrument) else {
        return false;
    };

    std::thread::Builder::new()
        .name("galer-ws-yahoo-chart".to_owned())
        .spawn(move || {
            let mut host_idx: usize = 0;
            let mut backoff_ms = INITIAL_BACKOFF_MS;

            while !stop.load(Ordering::Acquire) {
                let url = YAHOO_WS_URLS
                    .get(host_idx % YAHOO_WS_URLS.len())
                    .copied()
                    .unwrap_or("wss://streamer.finance.yahoo.com/");
                let connect_started = Instant::now();

                match connect_ws_with_timeout(url, &stop, WS_CONNECT_TIMEOUT) {
                    Ok((mut socket, _)) => {
                        configure_low_latency_socket(socket.get_mut());
                        let handshake_rtt = connect_started
                            .elapsed()
                            .as_millis()
                            .min(u128::from(u32::MAX))
                            as u32;
                        backoff_ms = INITIAL_BACKOFF_MS;

                        let sub_msg = json!({ "subscribe": [&yahoo_ticker] }).to_string();
                        if socket.send(Message::Text(sub_msg.into())).is_err() {
                            let _ = socket.close(None);
                            host_idx = host_idx.wrapping_add(1);
                            continue;
                        }

                        telemetry.set_connected(true, Some(handshake_rtt.max(1)));
                        if tx
                            .send(LiveStreamEvent::Connected(format!(
                                "WS · Yahoo Live ({yahoo_ticker})"
                            )))
                            .is_err()
                        {
                            break;
                        }

                        let mut ping_sent_at: Option<Instant> = None;
                        let mut last_ping = Instant::now();
                        if socket.send(Message::Ping(b"galer-yh".to_vec().into())).is_ok() {
                            ping_sent_at = Some(Instant::now());
                        }

                        let mut reason = "closed".to_owned();
                        while !stop.load(Ordering::Acquire) {
                            if ping_sent_at.is_none() && last_ping.elapsed() >= YAHOO_PING_INTERVAL
                            {
                                last_ping = Instant::now();
                                if socket.send(Message::Ping(b"galer-yh".to_vec().into())).is_ok() {
                                    ping_sent_at = Some(Instant::now());
                                }
                            }

                            match socket.read() {
                                Ok(Message::Text(txt)) => {
                                    if let Some(pricing) = decode_yahoo_ws_message(&txt)
                                        && pricing.id.eq_ignore_ascii_case(&yahoo_ticker)
                                    {
                                        telemetry.record_message();
                                        telemetry.set_session(pricing.session);
                                        if let (Some(bid), Some(ask)) = (pricing.bid, pricing.ask)
                                            && bid > 0.0
                                            && ask > 0.0
                                        {
                                            let mut bt = LiveStreamEvent::BookTicker {
                                                instrument: instrument.clone(),
                                                best_bid: bid,
                                                best_bid_qty: 0.0,
                                                best_ask: ask,
                                                best_ask_qty: 0.0,
                                                timestamp_ms: pricing.time_ms,
                                            };
                                            crate::stream::stamp_local_reception_time(&mut bt);
                                            if tx.send(bt).is_err() {
                                                stop.store(true, Ordering::Release);
                                                return;
                                            }
                                        }
                                        let quote_ev = LiveStreamEvent::LiveQuote {
                                            instrument: instrument.clone(),
                                            price: pricing.price,
                                            bid: pricing.bid,
                                            ask: pricing.ask,
                                            change_24h_pct: pricing.change_percent,
                                            volume_24h: pricing.day_volume.map(|v| v as f64),
                                            session: pricing.session,
                                            ts_ms: pricing.time_ms,
                                        };
                                        if tx.send(quote_ev).is_err() {
                                            stop.store(true, Ordering::Release);
                                            return;
                                        }
                                    }
                                }
                                Ok(Message::Binary(bin)) => {
                                    if let Some(pricing) = decode_yahoo_pricing_protobuf(&bin)
                                        && pricing.id.eq_ignore_ascii_case(&yahoo_ticker)
                                    {
                                        telemetry.record_message();
                                        telemetry.set_session(pricing.session);
                                        let quote_ev = LiveStreamEvent::LiveQuote {
                                            instrument: instrument.clone(),
                                            price: pricing.price,
                                            bid: pricing.bid,
                                            ask: pricing.ask,
                                            change_24h_pct: pricing.change_percent,
                                            volume_24h: pricing.day_volume.map(|v| v as f64),
                                            session: pricing.session,
                                            ts_ms: pricing.time_ms,
                                        };
                                        if tx.send(quote_ev).is_err() {
                                            stop.store(true, Ordering::Release);
                                            return;
                                        }
                                    }
                                }
                                Ok(Message::Ping(p)) => {
                                    if let Err(err) = socket.send(Message::Pong(p)) {
                                        reason = format!("pong failed: {err}");
                                        break;
                                    }
                                }
                                Ok(Message::Pong(_)) => {
                                    if let Some(sent) = ping_sent_at.take() {
                                        let rtt = sent
                                            .elapsed()
                                            .as_millis()
                                            .min(u128::from(u32::MAX))
                                            as u32;
                                        telemetry.record_ping_rtt(rtt.max(1));
                                    }
                                }
                                Ok(Message::Close(_)) => {
                                    reason = "closed by remote".to_owned();
                                    break;
                                }
                                Ok(_) => {}
                                Err(tungstenite::Error::Io(ref io_err))
                                    if matches!(
                                        io_err.kind(),
                                        ErrorKind::WouldBlock
                                            | ErrorKind::TimedOut
                                            | ErrorKind::Interrupted
                                    ) => {}
                                Err(err) => {
                                    reason = format!("{err}");
                                    break;
                                }
                            }
                        }

                        telemetry.set_connected(false, None);
                        let _ = socket.close(None);
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        if tx
                            .send(LiveStreamEvent::Disconnected(format!(
                                "WS · Yahoo Live ({yahoo_ticker}): {reason}"
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(err) => {
                        telemetry.set_connected(false, None);
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        if tx
                            .send(LiveStreamEvent::Disconnected(format!(
                                "WS · Yahoo Live ({yahoo_ticker}): {err}"
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                }

                host_idx = host_idx.wrapping_add(1);
                if sleep_interruptible(&stop, backoff_ms) {
                    break;
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
        })
        .is_ok()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut byte = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    fn zigzag_encode(v: i64) -> u64 {
        ((v << 1) ^ (v >> 63)) as u64
    }

    fn push_str_field(field: u64, s: &str, out: &mut Vec<u8>) {
        encode_varint((field << 3) | 2, out);
        encode_varint(s.len() as u64, out);
        out.extend_from_slice(s.as_bytes());
    }

    fn push_f32_field(field: u64, v: f32, out: &mut Vec<u8>) {
        encode_varint((field << 3) | 5, out);
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn push_varint_field(field: u64, v: u64, out: &mut Vec<u8>) {
        encode_varint(field << 3, out);
        encode_varint(v, out);
    }

    fn encode_base64_for_test(data: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
            let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(char::from(TABLE[((triple >> 18) & 0x3F) as usize]));
            out.push(char::from(TABLE[((triple >> 12) & 0x3F) as usize]));
            if chunk.len() > 1 {
                out.push(char::from(TABLE[((triple >> 6) & 0x3F) as usize]));
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(char::from(TABLE[(triple & 0x3F) as usize]));
            } else {
                out.push('=');
            }
        }
        out
    }

    #[test]
    fn decodes_real_captured_yahoo_live_protobuf_frames() {
        // Real live frames captured from wss://streamer.finance.yahoo.com/
        let btc_b64 = "CgdCVEMtVVNEFSxFOEcYwKjL6NFoIgNVU0QqA0NDQzApOAFFl6fiQEiA4KqevgFV/Qk5R127hjJHZQAEQ0V9u4YyR7ABgOCqnr4B2AEE4AGA4KqevgHoAYDgqp6+AfIBA0JUQ4ECAAAAQBcwc0GJAgAAbAEao2tC9QIABENF/QKXp+JA";
        let btc = decode_yahoo_ws_message(btc_b64).expect("decode real BTC-USD payload");
        assert_eq!(btc.id, "BTC-USD");
        assert!((btc.price - 47_173.171_875).abs() < 1e-2);
        assert_eq!(btc.time_ms, 1_797_687_700_000);
        assert_eq!(btc.currency.as_deref(), Some("USD"));
        assert_eq!(btc.exchange.as_deref(), Some("CCC"));
        assert_eq!(btc.quote_type, Some(41));
        assert_eq!(btc.session, MarketSession::Crypto24x7);
        assert!((btc.change_percent.unwrap() - 7.082_958).abs() < 1e-3);
        assert_eq!(btc.day_volume, Some(25_533_175_808));
        assert!((btc.day_high.unwrap() - 47_369.99).abs() < 0.05);
        assert!((btc.day_low.unwrap() - 45_702.73).abs() < 0.05);
        assert!((btc.change.unwrap() - 3_120.25).abs() < 0.05);

        let eth_b64 = "CgdFVEgtVVNEFWa2wkQYkLjL6NFoIgNVU0QqA0NDQzApOAFFiNwUQUiA0IyWXFVj18VEXfNZvURlCJcEQ33zWb1EsAGA0IyWXNgBBOABgNCMllzoAYDQjJZc8gEDRVRIgQIAAABAqCmdQYkCAADcf90yRkL1AgiXBEP9AojcFEE=";
        let eth = decode_yahoo_ws_message(eth_b64).expect("decode real ETH-USD payload");
        assert_eq!(eth.id, "ETH-USD");
        assert!((eth.price - 1_557.70).abs() < 0.05);
        assert_eq!(eth.time_ms, 1_797_687_701_000);
        assert_eq!(eth.session, MarketSession::Crypto24x7);
        assert!((eth.change_percent.unwrap() - 9.303_84).abs() < 1e-3);
        assert_eq!(eth.day_volume, Some(12_371_203_072));
    }

    #[test]
    fn decodes_equity_sessions_bid_ask_and_v2_json_envelope() {
        let mut raw = Vec::new();
        push_str_field(1, "NVDA", &mut raw);
        push_f32_field(2, 148.75, &mut raw);
        push_varint_field(3, zigzag_encode(1_797_690_123_000), &mut raw);
        push_str_field(4, "USD", &mut raw);
        push_str_field(5, "NMS", &mut raw);
        push_varint_field(6, 8, &mut raw); // EQUITY
        push_varint_field(7, 2, &mut raw); // POST_MARKET
        push_f32_field(8, 2.45, &mut raw);
        push_varint_field(9, zigzag_encode(42_500_000), &mut raw);
        push_f32_field(10, 150.10, &mut raw);
        push_f32_field(11, 145.20, &mut raw);
        push_f32_field(12, 3.55, &mut raw);
        push_f32_field(23, 148.72, &mut raw);
        push_f32_field(25, 148.78, &mut raw);

        let b64 = encode_base64_for_test(&raw);
        let v2_envelope = json!({ "type": "pricing", "message": b64 }).to_string();
        let parsed = decode_yahoo_ws_message(&v2_envelope).expect("decode NVDA v2 envelope");
        assert_eq!(parsed.id, "NVDA");
        assert!((parsed.price - 148.75).abs() < 1e-3);
        assert_eq!(parsed.exchange.as_deref(), Some("NMS"));
        assert_eq!(parsed.session, MarketSession::PostMarket);
        assert!((parsed.change_percent.unwrap() - 2.45).abs() < 1e-3);
        assert_eq!(parsed.day_volume, Some(42_500_000));
        assert!((parsed.bid.unwrap() - 148.72).abs() < 1e-3);
        assert!((parsed.ask.unwrap() - 148.78).abs() < 1e-3);

        // Pre-market (proto3 omitted field 7 -> default 0 when quoteType present)
        let mut pre_raw = Vec::new();
        push_str_field(1, "SPY", &mut pre_raw);
        push_f32_field(2, 605.50, &mut pre_raw);
        push_varint_field(6, 20, &mut pre_raw); // ETF
        let pre = decode_yahoo_pricing_protobuf(&pre_raw).expect("decode pre-market SPY");
        assert_eq!(pre.session, MarketSession::PreMarket);

        // Malformed / invalid inputs return None without panicking
        assert!(decode_yahoo_ws_message("").is_none());
        assert!(decode_yahoo_ws_message("!!!not-base64!!!").is_none());
        assert!(decode_yahoo_pricing_protobuf(&[0xFF, 0xFF, 0xFF]).is_none());
    }

    #[test]
    fn maps_all_tradingview_asset_classes_to_and_from_yahoo_tickers() {
        let cases = [
            ("NASDAQ:NVDA", "NVDA", "NASDAQ:NVDA"),
            ("NYSE:SPY", "SPY", "NYSE:SPY"),
            ("INDEX:SPX", "^GSPC", "INDEX:SPX"),
            ("INDEX:NDX", "^NDX", "INDEX:NDX"),
            ("INDEX:DJI", "^DJI", "INDEX:DJI"),
            ("INDEX:VIX", "^VIX", "INDEX:VIX"),
            ("INDEX:DXY", "DX-Y.NYB", "INDEX:DXY"),
            ("FX:EURUSD", "EURUSD=X", "FX:EURUSD"),
            ("FX:GBPUSD", "GBPUSD=X", "FX:GBPUSD"),
            ("FX:USDJPY", "USDJPY=X", "FX:USDJPY"),
            ("COMMODITY:XAUUSD", "GC=F", "COMMODITY:XAUUSD"),
            ("COMMODITY:GOLD", "GC=F", "COMMODITY:XAUUSD"),
            ("COMMODITY:WTI", "CL=F", "COMMODITY:WTI"),
            ("COMMODITY:USOIL", "CL=F", "COMMODITY:WTI"),
            ("COMMODITY:XAGUSD", "SI=F", "COMMODITY:XAGUSD"),
            ("BOND:US10Y", "^TNX", "BOND:US10Y"),
            ("BOND:US30Y", "^TYX", "BOND:US30Y"),
            ("NYSE:BRK.B", "BRK-B", "NYSE:BRK-B"),
            ("IDX:BBRI.JK", "BBRI.JK", "GLOBAL:BBRI.JK"),
        ];

        for (galer_id, expected_yahoo, expected_back) in cases {
            let inst = InstrumentId::new(galer_id).unwrap();
            let yh = to_yahoo_ws_ticker(&inst).expect("mapped to yahoo");
            assert_eq!(yh, expected_yahoo, "forward mapping for {galer_id}");
            let roundtrip = from_yahoo_ws_ticker(&yh).expect("mapped back from yahoo");
            assert_eq!(
                roundtrip.as_str(),
                expected_back,
                "reverse mapping for {yh}"
            );
        }
    }
}
