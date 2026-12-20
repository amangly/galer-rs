use crate::{
    LiveTickerQuote, MarketSession, classify_headline_sentiment, crypto_base_quote,
    days_from_civil, days_in_month, default_symbol_directory, fetch_crypto_derivatives,
    fetch_fear_and_greed, format_iso_utc_from_ms, format_relative_age,
    get_binance_spot_json_with_agent, get_json_with_agent, http_agent, is_binance_perp_instrument,
    is_crypto_instrument, json_f64, json_i64, normalize_binance_symbol,
    normalize_coinbase_product_id, normalize_okx_inst_id, normalize_yahoo_symbol, now_ms,
    percent_encode_query_value,
};
use galer_types::{AssetClass, GalerError, GalerResult, InstrumentId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
const SEC_USER_AGENT: &str = "galer-rs/0.1 (market-data@galer.dev)";
const WEB_FETCH_USER_AGENT: &str = "GALER/0.1 (Market Research Agent)";
const WEB_FETCH_MAX_BYTES: u64 = 512 * 1024;
const WEB_FETCH_DEFAULT_MAX_CHARS: usize = 8_000;
const WEB_FETCH_HARD_MAX_CHARS: usize = 64_000;
const WEB_FETCH_MAX_REDIRECTS: usize = 5;

const YAHOO_SESSION_TTL: Duration = Duration::from_secs(25 * 60);
const CRYPTO_CATALOG_TTL: Duration = Duration::from_secs(10 * 60);
const FUNDAMENTALS_TTL: Duration = Duration::from_secs(5 * 60);
const NEWS_TTL: Duration = Duration::from_secs(2 * 60);
const CALENDAR_TTL: Duration = Duration::from_secs(15 * 60);
const MACRO_TTL: Duration = Duration::from_secs(5 * 60);
const COINGECKO_GLOBAL_TTL: Duration = Duration::from_secs(5 * 60);
const SEC_CIK_TTL: Duration = Duration::from_secs(24 * 3_600);

/// Unified live symbol search result across Crypto, Stocks, ETFs, Indices, Forex, Commodities, and Bonds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveSymbolMatch {
    pub instrument: InstrumentId,
    pub ticker: String,
    pub name: String,
    pub exchange: String,
    pub asset_class: String,
    pub quote_type: String,
    pub venue: String,
    pub price: Option<f64>,
    pub sector: Option<String>,
    pub live: bool,
}

/// Real live fundamental & market-structure stats for any global instrument.
///
/// Always carries an honest `live: bool` flag and `Option<f64>` fields so missing metrics are
/// never substituted with fabricated numbers or mislabeled volume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveFundamentals {
    pub instrument: InstrumentId,
    pub name: String,
    pub asset_class: String,
    pub sector: Option<String>,
    pub industry: Option<String>,
    pub currency: String,
    pub price: Option<f64>,
    pub change_pct: Option<f64>,
    pub market_cap: Option<f64>,
    pub pe_ratio: Option<f64>,
    pub forward_pe: Option<f64>,
    pub eps_ttm: Option<f64>,
    pub dividend_yield_pct: Option<f64>,
    pub beta: Option<f64>,
    pub high_52w: Option<f64>,
    pub low_52w: Option<f64>,
    pub day_high: Option<f64>,
    pub day_low: Option<f64>,
    pub volume: Option<f64>,
    pub avg_volume: Option<f64>,
    pub volume_24h_usd: Option<f64>,
    pub funding_rate: Option<f64>,
    pub open_interest_usd: Option<f64>,
    pub btc_dominance_pct: Option<f64>,
    pub fear_greed_index: Option<u8>,
    pub fear_greed_label: Option<String>,
    pub circulating_supply: Option<f64>,
    pub source: String,
    pub live: bool,
    pub fetched_at_ms: i64,
}

/// Real breaking market news headline across Crypto & TradFi sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveNewsItem {
    pub id: String,
    pub title: String,
    pub source: String,
    pub url: String,
    pub published_at_ms: i64,
    pub published_ago: String,
    pub sentiment: String,
    pub category: String,
    pub symbols: Vec<String>,
    pub live: bool,
}

/// Real current-week global macroeconomic calendar event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveEconomicEvent {
    pub id: String,
    pub title: String,
    pub country: String,
    pub impact: String,
    pub date: String,
    pub date_display: String,
    pub timestamp_ms: i64,
    pub forecast: String,
    pub previous: String,
    pub actual: Option<String>,
    pub live: bool,
}

/// Single indicator point inside [`LiveMacroSnapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroQuotePoint {
    pub symbol: String,
    pub label: String,
    pub value: f64,
    pub change_pct: f64,
    pub unit: String,
    pub live: bool,
}

/// Live global cross-asset macro regime snapshot (DXY, US10Y, US30Y, US13W, VIX, Gold, WTI, SPX,
/// BTC Dominance, Total Crypto Market Cap, Fear & Greed Index).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveMacroSnapshot {
    pub dxy: Option<MacroQuotePoint>,
    pub us10y: Option<MacroQuotePoint>,
    pub us30y: Option<MacroQuotePoint>,
    pub us13w: Option<MacroQuotePoint>,
    pub vix: Option<MacroQuotePoint>,
    pub gold: Option<MacroQuotePoint>,
    pub wti: Option<MacroQuotePoint>,
    pub spx: Option<MacroQuotePoint>,
    pub btc_dominance_pct: Option<f64>,
    pub eth_dominance_pct: Option<f64>,
    pub total_crypto_market_cap_usd: Option<f64>,
    pub total_crypto_mcap_change_24h_pct: Option<f64>,
    pub fear_greed_value: Option<u8>,
    pub fear_greed_label: Option<String>,
    pub treasury_avg_rate_date: Option<String>,
    pub source: String,
    pub live: bool,
    pub fetched_at_ms: i64,
}

/// Fast batch-hydrated real-time quote across Crypto, Stocks, ETFs, Indices, Forex, Commodities, and Bonds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveMultiQuote {
    pub instrument: InstrumentId,
    pub symbol_key: String,
    pub price: f64,
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    pub change_pct: f64,
    pub volume_24h: f64,
    pub day_high: Option<f64>,
    pub day_low: Option<f64>,
    pub session_label: String,
    pub venue: String,
    pub timestamp_ms: i64,
    pub live: bool,
}

impl LiveMultiQuote {
    /// Maps `session_label` to the canonical [`MarketSession`] enum used by `MarketTickerHub` and `GalerEngine`.
    pub fn market_session(&self) -> MarketSession {
        match self.session_label.trim().to_ascii_uppercase().as_str() {
            "24/7" | "CRYPTO" => MarketSession::Crypto24x7,
            "PRE" | "PREMARKET" => MarketSession::PreMarket,
            "AH" | "POST" | "POSTMARKET" => MarketSession::PostMarket,
            "CLOSED" => MarketSession::Closed,
            _ => MarketSession::Regular,
        }
    }

    /// Converts this REST-hydrated quote into a [`LiveTickerQuote`] ready for direct ingestion
    /// into `GalerEngine::ingest_live_ticker_quotes`.
    pub fn to_live_ticker_quote(&self) -> LiveTickerQuote {
        LiveTickerQuote {
            instrument: self.instrument.clone(),
            symbol_key: self.symbol_key.clone(),
            price: self.price,
            change_pct: self.change_pct,
            volume: self.volume_24h,
            bid: self.bid,
            ask: self.ask,
            session: self.market_session(),
            venue: self.venue.clone(),
            ts_ms: self.timestamp_ms,
        }
    }
}

/// Clean readable excerpt fetched from a public HTTP/HTTPS URL for AI research agents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebFetchResult {
    pub url: String,
    pub final_url: String,
    pub status: u16,
    pub content_type: String,
    pub title: Option<String>,
    pub text_excerpt: String,
    pub truncated: bool,
    pub fetched_at_ms: i64,
}

/// Single live web search hit returned by [`web_search_live`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub source: String,
}

#[derive(Debug, Clone)]
struct YahooSession {
    cookie: String,
    crumb: String,
    fetched_at: Instant,
}

#[derive(Debug, Clone)]
struct CryptoCatalogEntry {
    exchange: &'static str,
    venue: &'static str,
    ticker: String,
    base: String,
    quote: String,
    price: Option<f64>,
}

#[derive(Debug, Clone)]
struct CoinGeckoGlobalData {
    btc_dominance_pct: Option<f64>,
    eth_dominance_pct: Option<f64>,
    total_market_cap_usd: Option<f64>,
    mcap_change_24h_pct: Option<f64>,
}

type YahooSessionCache = Mutex<Option<YahooSession>>;
static YAHOO_SESSION_CACHE: OnceLock<YahooSessionCache> = OnceLock::new();

type CryptoCatalogCache = Mutex<Option<(Instant, Vec<CryptoCatalogEntry>)>>;
static CRYPTO_CATALOG_CACHE: OnceLock<CryptoCatalogCache> = OnceLock::new();

type FundamentalsCache = Mutex<BTreeMap<String, (Instant, LiveFundamentals)>>;
static FUNDAMENTALS_CACHE: OnceLock<FundamentalsCache> = OnceLock::new();

type NewsCache = Mutex<BTreeMap<String, (Instant, Vec<LiveNewsItem>)>>;
static NEWS_CACHE: OnceLock<NewsCache> = OnceLock::new();

type CalendarCache = Mutex<Option<(Instant, Vec<LiveEconomicEvent>)>>;
static CALENDAR_CACHE: OnceLock<CalendarCache> = OnceLock::new();

type MacroCache = Mutex<Option<(Instant, LiveMacroSnapshot)>>;
static MACRO_CACHE: OnceLock<MacroCache> = OnceLock::new();

type CoinGeckoGlobalCache = Mutex<Option<(Instant, CoinGeckoGlobalData)>>;
static COINGECKO_GLOBAL_CACHE: OnceLock<CoinGeckoGlobalCache> = OnceLock::new();

type SecCikCache = Mutex<Option<(Instant, BTreeMap<String, u64>)>>;
static SEC_CIK_CACHE: OnceLock<SecCikCache> = OnceLock::new();

/// Classifies an [`InstrumentId`] into one of the 7 canonical TradingView asset-class labels:
/// `"Crypto"`, `"Stocks"`, `"ETFs"`, `"Indices"`, `"Forex"`, `"Commodities"`, or `"Bonds"`.
pub fn classify_instrument_asset_class(instrument: &InstrumentId) -> &'static str {
    if is_crypto_instrument(instrument) {
        return "Crypto";
    }
    let exchange = instrument.exchange_part().unwrap_or("");
    let sym = instrument.symbol_part();

    if matches!(exchange, "INDEX" | "INDICES" | "SP" | "TVC")
        || matches!(
            sym,
            "SPX" | "GSPC" | "NDX" | "DJI" | "VIX" | "DXY" | "RUT" | "FTSE" | "N225" | "HSI"
                | "DAX" | "GDAXI" | "CAC40" | "JKSE" | "IXIC"
        )
    {
        return "Indices";
    }
    if matches!(exchange, "BOND" | "BONDS" | "TREASURY")
        || matches!(sym, "US10Y" | "US30Y" | "US02Y" | "US2Y" | "US05Y" | "US5Y" | "US13W" | "TNX" | "TYX" | "IRX" | "FVX")
    {
        return "Bonds";
    }
    if matches!(exchange, "FX" | "FOREX" | "LMAX" | "OANDA")
        || matches!(
            sym,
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
        )
    {
        return "Forex";
    }
    if matches!(
        exchange,
        "COMMODITY" | "COMMODITIES" | "CME" | "COMEX" | "NYMEX"
    ) || matches!(
        sym,
        "XAUUSD"
            | "GOLD"
            | "XAGUSD"
            | "SILVER"
            | "WTI"
            | "USOIL"
            | "BRENT"
            | "UKOIL"
            | "NATGAS"
            | "COPPER"
            | "PLATINUM"
    ) {
        return "Commodities";
    }
    if matches!(
        sym,
        "SPY" | "QQQ" | "IWM" | "DIA" | "GLD" | "SLV" | "TLT" | "HYG" | "EEM" | "VOO" | "VTI"
            | "ARKK" | "XLF" | "XLK" | "XLE" | "IBIT" | "FBTC"
    ) {
        return "ETFs";
    }
    if let Ok(dir) = default_symbol_directory()
        && let Some(entry) = dir.iter().find(|s| s.id == *instrument || s.ticker == sym)
    {
        return match entry.asset_class {
            AssetClass::Crypto => "Crypto",
            AssetClass::Stocks => "Stocks",
            AssetClass::Forex => "Forex",
            AssetClass::Etfs => "ETFs",
            AssetClass::Commodities => "Commodities",
        };
    }
    "Stocks"
}

fn browser_agent(timeout_secs: u64) -> ureq::Agent {
    let dur = Duration::from_secs(timeout_secs.max(1));
    ureq::AgentBuilder::new()
        .timeout_connect(dur)
        .timeout_read(dur)
        .user_agent(BROWSER_USER_AGENT)
        .build()
}

fn get_text_with_agent(agent: &ureq::Agent, url: &str, label: &str) -> GalerResult<String> {
    let resp = agent
        .get(url)
        .set("Accept", "application/xml,text/xml,application/rss+xml,text/plain,*/*")
        .call()
        .map_err(|e| GalerError::Network(format!("{label} request failed: {e}")))?;
    resp.into_string()
        .map_err(|e| GalerError::Network(format!("{label} body read failed: {e}")))
}

fn get_or_refresh_yahoo_session() -> Option<(String, String)> {
    let cache = YAHOO_SESSION_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some(ref sess) = *guard
        && sess.fetched_at.elapsed() < YAHOO_SESSION_TTL
        && !sess.crumb.is_empty()
    {
        return Some((sess.cookie.clone(), sess.crumb.clone()));
    }

    let agent = browser_agent(4);
    let cookie_header = match agent.get("https://fc.yahoo.com").call() {
        Ok(resp) => extract_set_cookie_pair(&resp),
        Err(ureq::Error::Status(_, resp)) => extract_set_cookie_pair(&resp),
        Err(_) => None,
    }?;

    let crumb_resp = agent
        .get("https://query1.finance.yahoo.com/v1/test/getcrumb")
        .set("Cookie", &cookie_header)
        .set("Accept", "text/plain")
        .call()
        .ok()?;
    let crumb = crumb_resp.into_string().ok()?.trim().to_owned();
    if crumb.is_empty() || crumb.contains('{') || crumb.len() > 64 {
        return None;
    }

    if let Ok(mut guard) = cache.lock() {
        *guard = Some(YahooSession {
            cookie: cookie_header.clone(),
            crumb: crumb.clone(),
            fetched_at: Instant::now(),
        });
    }
    Some((cookie_header, crumb))
}

fn extract_set_cookie_pair(resp: &ureq::Response) -> Option<String> {
    let mut pairs = Vec::new();
    for raw in resp.all("Set-Cookie") {
        let first_part = raw.split(';').next().map(str::trim).unwrap_or("");
        if !first_part.is_empty() && first_part.contains('=') {
            pairs.push(first_part.to_owned());
        }
    }
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

fn get_yahoo_authed_json(url_without_crumb: &str, label: &str) -> GalerResult<Value> {
    let (cookie, crumb) = get_or_refresh_yahoo_session()
        .ok_or_else(|| GalerError::Network(format!("{label}: yahoo crumb unavailable")))?;
    let sep = if url_without_crumb.contains('?') { '&' } else { '?' };
    let encoded_crumb = percent_encode_query_value(&crumb);
    let url = format!("{url_without_crumb}{sep}crumb={encoded_crumb}");
    let agent = browser_agent(5);
    let resp = agent
        .get(&url)
        .set("Cookie", &cookie)
        .set("Accept", "application/json")
        .call()
        .map_err(|e| GalerError::Network(format!("{label} request failed: {e}")))?;
    resp.into_json::<Value>()
        .map_err(|e| GalerError::Network(format!("{label} json parse failed: {e}")))
}

// ============================================================================
// 1. Live Global Multi-Market Symbol Search
// ============================================================================

fn built_in_global_symbol_catalog() -> Vec<LiveSymbolMatch> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    let extras: [(&str, &str, &str, &str, &str, &str); 32] = [
        // Indices
        ("INDEX:SPX", "SPX", "S&P 500 Index", "INDEX", "Indices", "INDEX"),
        ("INDEX:NDX", "NDX", "Nasdaq 100 Index", "INDEX", "Indices", "INDEX"),
        ("INDEX:DJI", "DJI", "Dow Jones Industrial Average", "INDEX", "Indices", "INDEX"),
        ("INDEX:VIX", "VIX", "CBOE Volatility Index", "INDEX", "Indices", "INDEX"),
        ("INDEX:DXY", "DXY", "US Dollar Index", "INDEX", "Indices", "INDEX"),
        ("INDEX:RUT", "RUT", "Russell 2000 Index", "INDEX", "Indices", "INDEX"),
        ("INDEX:FTSE", "FTSE", "FTSE 100 Index", "INDEX", "Indices", "INDEX"),
        ("INDEX:N225", "N225", "Nikkei 225 Index", "INDEX", "Indices", "INDEX"),
        ("INDEX:HSI", "HSI", "Hang Seng Index", "INDEX", "Indices", "INDEX"),
        // Forex
        ("FX:EURUSD", "EURUSD", "Euro / US Dollar", "FX", "Forex", "CURRENCY"),
        ("FX:GBPUSD", "GBPUSD", "British Pound / US Dollar", "FX", "Forex", "CURRENCY"),
        ("FX:USDJPY", "USDJPY", "US Dollar / Japanese Yen", "FX", "Forex", "CURRENCY"),
        ("FX:AUDUSD", "AUDUSD", "Australian Dollar / US Dollar", "FX", "Forex", "CURRENCY"),
        ("FX:USDCAD", "USDCAD", "US Dollar / Canadian Dollar", "FX", "Forex", "CURRENCY"),
        ("FX:USDCHF", "USDCHF", "US Dollar / Swiss Franc", "FX", "Forex", "CURRENCY"),
        ("FX:NZDUSD", "NZDUSD", "New Zealand Dollar / US Dollar", "FX", "Forex", "CURRENCY"),
        ("FX:EURJPY", "EURJPY", "Euro / Japanese Yen", "FX", "Forex", "CURRENCY"),
        ("FX:GBPJPY", "GBPJPY", "British Pound / Japanese Yen", "FX", "Forex", "CURRENCY"),
        ("FX:USDIDR", "USDIDR", "US Dollar / Indonesian Rupiah", "FX", "Forex", "CURRENCY"),
        // Commodities
        ("COMMODITY:XAUUSD", "XAUUSD", "Gold Spot / USD", "COMMODITY", "Commodities", "FUTURE"),
        ("COMMODITY:XAGUSD", "XAGUSD", "Silver Spot / USD", "COMMODITY", "Commodities", "FUTURE"),
        ("COMMODITY:WTI", "WTI", "WTI Crude Oil Futures", "COMMODITY", "Commodities", "FUTURE"),
        ("COMMODITY:BRENT", "BRENT", "Brent Crude Oil Futures", "COMMODITY", "Commodities", "FUTURE"),
        ("COMMODITY:NATGAS", "NATGAS", "Henry Hub Natural Gas Futures", "COMMODITY", "Commodities", "FUTURE"),
        ("COMMODITY:COPPER", "COPPER", "Copper Futures", "COMMODITY", "Commodities", "FUTURE"),
        // Bonds
        ("BOND:US10Y", "US10Y", "US 10-Year Treasury Yield", "BOND", "Bonds", "BOND"),
        ("BOND:US30Y", "US30Y", "US 30-Year Treasury Yield", "BOND", "Bonds", "BOND"),
        ("BOND:US02Y", "US02Y", "US 2-Year Treasury Yield", "BOND", "Bonds", "BOND"),
        ("BOND:US13W", "US13W", "US 13-Week Treasury Bill Yield", "BOND", "Bonds", "BOND"),
        // Perps & key global stocks
        ("BINANCE_PERP:BTCUSDT.P", "BTCUSDT.P", "Bitcoin / Tether Perpetual", "BINANCE_PERP", "Crypto", "CRYPTOCURRENCY"),
        ("BINANCE_PERP:ETHUSDT.P", "ETHUSDT.P", "Ethereum / Tether Perpetual", "BINANCE_PERP", "Crypto", "CRYPTOCURRENCY"),
        ("BINANCE_PERP:SOLUSDT.P", "SOLUSDT.P", "Solana / Tether Perpetual", "BINANCE_PERP", "Crypto", "CRYPTOCURRENCY"),
    ];

    if let Ok(dir) = default_symbol_directory() {
        for item in dir {
            let key = item.id.as_str().to_owned();
            if seen.insert(key) {
                let asset_class = classify_instrument_asset_class(&item.id).to_owned();
                let exchange = item.id.exchange_part().unwrap_or("GLOBAL").to_owned();
                let quote_type = match item.asset_class {
                    AssetClass::Crypto => "CRYPTOCURRENCY",
                    AssetClass::Stocks => "EQUITY",
                    AssetClass::Etfs => "ETF",
                    AssetClass::Forex => "CURRENCY",
                    AssetClass::Commodities => "FUTURE",
                }
                .to_owned();
                out.push(LiveSymbolMatch {
                    instrument: item.id,
                    ticker: item.ticker,
                    name: item.name,
                    exchange,
                    asset_class,
                    quote_type,
                    venue: item.venue.as_str().to_owned(),
                    price: None,
                    sector: None,
                    live: false,
                });
            }
        }
    }

    for (id_str, ticker, name, ex, class_label, qtype) in extras {
        if let Ok(inst) = InstrumentId::new(id_str)
            && seen.insert(inst.as_str().to_owned())
        {
            out.push(LiveSymbolMatch {
                instrument: inst,
                ticker: ticker.to_owned(),
                name: name.to_owned(),
                exchange: ex.to_owned(),
                asset_class: class_label.to_owned(),
                quote_type: qtype.to_owned(),
                venue: ex.to_lowercase(),
                price: None,
                sector: None,
                live: false,
            });
        }
    }

    out
}

fn parse_binance_catalog_json(payload: &Value) -> Vec<CryptoCatalogEntry> {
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
        let upper = sym.trim().to_ascii_uppercase();
        let split = if let Some(b) = upper.strip_suffix("USDT")
            && !b.is_empty()
        {
            Some((b, "USDT"))
        } else if let Some(b) = upper.strip_suffix("USDC")
            && !b.is_empty()
        {
            Some((b, "USDC"))
        } else if let Some(b) = upper.strip_suffix("BTC")
            && !b.is_empty()
        {
            Some((b, "BTC"))
        } else {
            None
        };
        if let Some((base, quote)) = split {
            out.push(CryptoCatalogEntry {
                exchange: "BINANCE",
                venue: "binance",
                ticker: upper.clone(),
                base: base.to_owned(),
                quote: quote.to_owned(),
                price: Some(price),
            });
        }
    }
    out
}

fn parse_coinbase_products_json(payload: &Value) -> Vec<CryptoCatalogEntry> {
    let Some(rows) = payload.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        let status = row.get("status").and_then(Value::as_str).unwrap_or("");
        let disabled = row
            .get("trading_disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !status.eq_ignore_ascii_case("online") || disabled {
            continue;
        }
        let Some(base) = row
            .get("base_currency")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(quote) = row
            .get("quote_currency")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|q| matches!(q.as_str(), "USD" | "USDT" | "USDC"))
        else {
            continue;
        };
        let ticker = format!("{base}{quote}");
        out.push(CryptoCatalogEntry {
            exchange: "COINBASE",
            venue: "coinbase",
            ticker,
            base,
            quote,
            price: None,
        });
    }
    out
}

fn parse_bybit_tickers_catalog_json(payload: &Value) -> Vec<CryptoCatalogEntry> {
    let Some(rows) = payload
        .get("result")
        .and_then(|r| r.get("list"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(sym) = row.get("symbol").and_then(Value::as_str) else {
            continue;
        };
        let price = row.get("lastPrice").and_then(json_f64).filter(|p| *p > 0.0);
        let upper = sym.trim().to_ascii_uppercase();
        let split = if let Some(b) = upper.strip_suffix("USDT")
            && !b.is_empty()
        {
            Some((b, "USDT"))
        } else if let Some(b) = upper.strip_suffix("USDC")
            && !b.is_empty()
        {
            Some((b, "USDC"))
        } else {
            None
        };
        if let Some((base, quote)) = split {
            out.push(CryptoCatalogEntry {
                exchange: "BYBIT",
                venue: "bybit",
                ticker: upper.clone(),
                base: base.to_owned(),
                quote: quote.to_owned(),
                price,
            });
        }
    }
    out
}

fn fetch_or_refresh_crypto_catalog() -> Vec<CryptoCatalogEntry> {
    let cache = CRYPTO_CATALOG_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((fetched_at, ref entries)) = *guard
        && fetched_at.elapsed() < CRYPTO_CATALOG_TTL
        && !entries.is_empty()
    {
        return entries.clone();
    }

    let mut binance = Vec::new();
    let mut coinbase = Vec::new();
    let mut bybit = Vec::new();

    std::thread::scope(|scope| {
        let h_bin = scope.spawn(|| {
            let agent = http_agent(3);
            get_binance_spot_json_with_agent(&agent, "/api/v3/ticker/price", "binance catalog")
                .map(|v| parse_binance_catalog_json(&v))
                .unwrap_or_default()
        });
        let h_cb = scope.spawn(|| {
            let agent = http_agent(3);
            get_json_with_agent(
                &agent,
                "https://api.exchange.coinbase.com/products",
                "coinbase products",
            )
            .map(|v| parse_coinbase_products_json(&v))
            .unwrap_or_default()
        });
        let h_bybit = scope.spawn(|| {
            let agent = http_agent(3);
            get_json_with_agent(
                &agent,
                "https://api.bybit.com/v5/market/tickers?category=spot",
                "bybit spot catalog",
            )
            .map(|v| parse_bybit_tickers_catalog_json(&v))
            .unwrap_or_default()
        });

        if let Ok(v) = h_bin.join() {
            binance = v;
        }
        if let Ok(v) = h_cb.join() {
            coinbase = v;
        }
        if let Ok(v) = h_bybit.join() {
            bybit = v;
        }
    });

    let mut combined = Vec::with_capacity(binance.len() + coinbase.len() + bybit.len());
    combined.extend(binance);
    combined.extend(coinbase);
    combined.extend(bybit);

    if !combined.is_empty() {
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((Instant::now(), combined.clone()));
        }
        return combined;
    }

    if let Ok(guard) = cache.lock()
        && let Some((_, ref stale)) = *guard
    {
        return stale.clone();
    }
    Vec::new()
}

fn match_crypto_catalog(
    catalog: &[CryptoCatalogEntry],
    query: &str,
    max_results: usize,
) -> Vec<LiveSymbolMatch> {
    let q_upper = query.trim().to_ascii_uppercase();
    let (wanted_ex, raw_sym) = match q_upper.split_once(':') {
        Some((ex, sym)) => (Some(ex.trim()), sym.trim()),
        None => (None, q_upper.as_str()),
    };
    let clean_q = raw_sym.replace(['/', '-', '_', ' '], "");
    if clean_q.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let mut scored: Vec<(u8, u8, usize, &CryptoCatalogEntry)> = Vec::new();
    for entry in catalog {
        if let Some(ex) = wanted_ex
            && !entry.exchange.eq_ignore_ascii_case(ex)
        {
            continue;
        }
        if !entry.ticker.contains(&clean_q) && !entry.base.contains(&clean_q) {
            continue;
        }
        let ex_rank: u8 = match entry.exchange {
            "BINANCE" => 0,
            "COINBASE" => 1,
            "BYBIT" => 2,
            _ => 3,
        };
        let match_rank: u8 = if entry.ticker == clean_q
            || (entry.base == clean_q && (entry.quote == "USDT" || entry.quote == "USD"))
        {
            0
        } else if entry.base == clean_q {
            1
        } else if entry.base.starts_with(&clean_q)
            && (entry.quote == "USDT" || entry.quote == "USD")
        {
            2
        } else if entry.base.starts_with(&clean_q) {
            3
        } else if entry.quote == "USDT" || entry.quote == "USD" {
            4
        } else {
            5
        };
        scored.push((match_rank, ex_rank, entry.ticker.len(), entry));
    }

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.ticker.cmp(&b.3.ticker))
    });

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (_, _, _, entry) in scored {
        if out.len() >= max_results {
            break;
        }
        let id_str = format!("{}:{}", entry.exchange, entry.ticker);
        if !seen.insert(id_str.clone()) {
            continue;
        }
        let Ok(inst) = InstrumentId::new(id_str) else {
            continue;
        };
        let quote_name = match entry.quote.as_str() {
            "USDT" => "Tether",
            "USDC" => "USD Coin",
            "USD" => "US Dollar",
            "BTC" => "Bitcoin",
            other => other,
        };
        out.push(LiveSymbolMatch {
            instrument: inst,
            ticker: entry.ticker.clone(),
            name: format!("{} / {quote_name}", entry.base),
            exchange: entry.exchange.to_owned(),
            asset_class: "Crypto".to_owned(),
            quote_type: "CRYPTOCURRENCY".to_owned(),
            venue: entry.venue.to_owned(),
            price: entry.price,
            sector: Some("Digital Assets".to_owned()),
            live: true,
        });
    }
    out
}

fn sanitize_yahoo_exchange(raw: &str) -> String {
    let upper = raw.trim().to_ascii_uppercase();
    match upper.as_str() {
        "NMS" | "NGM" | "NCM" | "NAS" | "NASDAQ" => "NASDAQ".to_owned(),
        "NYQ" | "NYSE" => "NYSE".to_owned(),
        "ASE" | "AMEX" => "AMEX".to_owned(),
        "PCX" | "ARCA" | "ARCX" => "ARCA".to_owned(),
        "BTS" | "BATS" => "BATS".to_owned(),
        "JKT" => "IDX".to_owned(),
        "JPX" | "TYO" => "TSE".to_owned(),
        "HKG" => "HKEX".to_owned(),
        "LSE" | "LON" => "LSE".to_owned(),
        "GER" | "FRA" => "XETR".to_owned(),
        "TOR" => "TSX".to_owned(),
        "ASX" => "ASX".to_owned(),
        "NSI" => "NSE".to_owned(),
        _ => {
            let cleaned: String = upper
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(12)
                .collect();
            if cleaned.is_empty() {
                "GLOBAL".to_owned()
            } else {
                cleaned
            }
        }
    }
}

fn map_yahoo_index_or_bond(raw_sym: &str) -> Option<(String, String, &'static str, &'static str)> {
    let upper = raw_sym.trim().to_ascii_uppercase();
    match upper.as_str() {
        "^TNX" => Some(("BOND:US10Y".to_owned(), "US10Y".to_owned(), "Bonds", "BOND")),
        "^TYX" => Some(("BOND:US30Y".to_owned(), "US30Y".to_owned(), "Bonds", "BOND")),
        "^FVX" => Some(("BOND:US05Y".to_owned(), "US05Y".to_owned(), "Bonds", "BOND")),
        "^IRX" => Some(("BOND:US13W".to_owned(), "US13W".to_owned(), "Bonds", "BOND")),
        "2YY=F" => Some(("BOND:US02Y".to_owned(), "US02Y".to_owned(), "Bonds", "BOND")),
        "^GSPC" => Some(("INDEX:SPX".to_owned(), "SPX".to_owned(), "Indices", "INDEX")),
        "^NDX" => Some(("INDEX:NDX".to_owned(), "NDX".to_owned(), "Indices", "INDEX")),
        "^IXIC" => Some(("INDEX:IXIC".to_owned(), "IXIC".to_owned(), "Indices", "INDEX")),
        "^DJI" => Some(("INDEX:DJI".to_owned(), "DJI".to_owned(), "Indices", "INDEX")),
        "^VIX" => Some(("INDEX:VIX".to_owned(), "VIX".to_owned(), "Indices", "INDEX")),
        "DX-Y.NYB" => Some(("INDEX:DXY".to_owned(), "DXY".to_owned(), "Indices", "INDEX")),
        "^RUT" => Some(("INDEX:RUT".to_owned(), "RUT".to_owned(), "Indices", "INDEX")),
        "^FTSE" => Some(("INDEX:FTSE".to_owned(), "FTSE".to_owned(), "Indices", "INDEX")),
        "^N225" => Some(("INDEX:N225".to_owned(), "N225".to_owned(), "Indices", "INDEX")),
        "^HSI" => Some(("INDEX:HSI".to_owned(), "HSI".to_owned(), "Indices", "INDEX")),
        "^GDAXI" => Some(("INDEX:DAX".to_owned(), "DAX".to_owned(), "Indices", "INDEX")),
        "^JKSE" => Some(("INDEX:JKSE".to_owned(), "JKSE".to_owned(), "Indices", "INDEX")),
        _ => None,
    }
}

/// Parses Yahoo Finance `/v1/finance/search` quotes into unified [`LiveSymbolMatch`] entries across
/// Stocks, ETFs, Indices, Forex, Commodities, Bonds, and Crypto.
pub(crate) fn parse_yahoo_live_symbol_matches(payload: &Value) -> Vec<LiveSymbolMatch> {
    let Some(quotes) = payload.get("quotes").and_then(Value::as_array) else {
        return Vec::new();
    };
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
        let quote_type = item
            .get("quoteType")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        if quote_type.is_empty() {
            continue;
        }
        let raw_exchange = item
            .get("exchDisp")
            .or_else(|| item.get("exchange"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let name = item
            .get("longname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("shortname")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(raw_sym)
            .to_owned();
        let sector = item
            .get("sectorDisp")
            .or_else(|| item.get("sector"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mapped: Option<(String, String, String, String, String)> =
            if let Some((id_str, ticker, asset_class, qtype)) = map_yahoo_index_or_bond(raw_sym) {
                let ex = id_str.split_once(':').map_or("INDEX", |(l, _)| l).to_owned();
                Some((id_str, ticker, ex, asset_class.to_owned(), qtype.to_owned()))
            } else {
                match quote_type.as_str() {
                    "EQUITY" => {
                        let ex = sanitize_yahoo_exchange(raw_exchange);
                        let sym: String = raw_sym
                            .to_ascii_uppercase()
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                            .collect();
                        (!sym.is_empty()).then(|| {
                            (
                                format!("{ex}:{sym}"),
                                sym,
                                ex,
                                "Stocks".to_owned(),
                                "EQUITY".to_owned(),
                            )
                        })
                    }
                    "ETF" | "MUTUALFUND" => {
                        let ex = sanitize_yahoo_exchange(raw_exchange);
                        let sym: String = raw_sym
                            .to_ascii_uppercase()
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                            .collect();
                        (!sym.is_empty()).then(|| {
                            (
                                format!("{ex}:{sym}"),
                                sym,
                                ex,
                                "ETFs".to_owned(),
                                quote_type.clone(),
                            )
                        })
                    }
                    "INDEX" => {
                        let stripped = raw_sym.trim_start_matches('^').to_ascii_uppercase();
                        let sym: String = stripped
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                            .collect();
                        (!sym.is_empty()).then(|| {
                            (
                                format!("INDEX:{sym}"),
                                sym,
                                "INDEX".to_owned(),
                                "Indices".to_owned(),
                                "INDEX".to_owned(),
                            )
                        })
                    }
                    "CURRENCY" => {
                        let upper = raw_sym.to_ascii_uppercase();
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
                                "FX".to_owned(),
                                "Forex".to_owned(),
                                "CURRENCY".to_owned(),
                            ))
                        }
                    }
                    "FUTURE" => {
                        let upper = raw_sym.to_ascii_uppercase();
                        let ticker_opt = match upper.as_str() {
                            "GC=F" => Some("XAUUSD".to_owned()),
                            "SI=F" => Some("XAGUSD".to_owned()),
                            "CL=F" => Some("WTI".to_owned()),
                            "BZ=F" => Some("BRENT".to_owned()),
                            "NG=F" => Some("NATGAS".to_owned()),
                            "HG=F" => Some("COPPER".to_owned()),
                            other => {
                                let base = other.strip_suffix("=F").unwrap_or(other);
                                let clean: String = base
                                    .chars()
                                    .filter(char::is_ascii_alphanumeric)
                                    .collect();
                                (!clean.is_empty()).then_some(clean)
                            }
                        };
                        ticker_opt.map(|ticker| {
                            (
                                format!("COMMODITY:{ticker}"),
                                ticker,
                                "COMMODITY".to_owned(),
                                "Commodities".to_owned(),
                                "FUTURE".to_owned(),
                            )
                        })
                    }
                    "CRYPTOCURRENCY" => {
                        let upper = raw_sym.to_ascii_uppercase();
                        if let Some(base) = upper
                            .strip_suffix("-USD")
                            .or_else(|| upper.strip_suffix("-USDT"))
                        {
                            let clean_base: String = base
                                .chars()
                                .filter(char::is_ascii_alphanumeric)
                                .collect();
                            (!clean_base.is_empty()).then(|| {
                                let ticker = format!("{clean_base}USDT");
                                (
                                    format!("BINANCE:{ticker}"),
                                    ticker,
                                    "BINANCE".to_owned(),
                                    "Crypto".to_owned(),
                                    "CRYPTOCURRENCY".to_owned(),
                                )
                            })
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            };

        let Some((id_str, ticker, exchange, asset_class, qtype)) = mapped else {
            continue;
        };
        let Ok(inst) = InstrumentId::new(id_str) else {
            continue;
        };
        if !seen.insert(inst.as_str().to_owned()) {
            continue;
        }
        let venue = match asset_class.as_str() {
            "Forex" => "lmax".to_owned(),
            "Commodities" => "cme".to_owned(),
            "Crypto" => exchange.to_lowercase(),
            _ => exchange.to_lowercase(),
        };
        out.push(LiveSymbolMatch {
            instrument: inst,
            ticker,
            name,
            exchange,
            asset_class,
            quote_type: qtype,
            venue,
            price: None,
            sector,
            live: true,
        });
    }
    out
}

/// Searches live Yahoo Finance autocomplete + cached live Binance/Coinbase/Bybit crypto catalogs
/// (10-minute TTL) so ANY global Stock, ETF, Crypto, Forex, Index, Commodity, or Bond ticker is
/// searchable live!
pub fn search_live_symbols(query: &str) -> Vec<LiveSymbolMatch> {
    search_live_symbols_filtered(query, None, 32)
}

/// Filtered variant of [`search_live_symbols`] supporting optional asset-class filter
/// (`"All"`, `"Crypto"`, `"Stocks"`, `"ETFs"`, `"Indices"`, `"Forex"`, `"Commodities"`, `"Bonds"`).
pub fn search_live_symbols_filtered(
    query: &str,
    asset_class_filter: Option<&str>,
    limit: usize,
) -> Vec<LiveSymbolMatch> {
    let max_results = limit.clamp(1, 100);
    let filter_norm = asset_class_filter
        .map(str::trim)
        .filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("all"));
    let matches_filter = |m: &LiveSymbolMatch| -> bool {
        match filter_norm {
            None => true,
            Some(f) => {
                m.asset_class.eq_ignore_ascii_case(f)
                    || (f.eq_ignore_ascii_case("stocks") && m.asset_class.eq_ignore_ascii_case("etfs"))
            }
        }
    };

    let trimmed = query.trim();
    let built_ins = built_in_global_symbol_catalog();

    if trimmed.is_empty() {
        return built_ins
            .into_iter()
            .filter(matches_filter)
            .take(max_results)
            .collect();
    }

    let q_lower = trimmed.to_lowercase();
    let q_upper = trimmed.to_ascii_uppercase();
    let q_clean = q_upper
        .rsplit_once(':')
        .map_or(q_upper.as_str(), |(_, rhs)| rhs)
        .replace(['/', '-', '_', ' '], "");

    let local_hits: Vec<LiveSymbolMatch> = built_ins
        .into_iter()
        .filter(|item| {
            item.instrument.as_str().to_lowercase().contains(&q_lower)
                || item.ticker.to_lowercase().contains(&q_lower)
                || item.name.to_lowercase().contains(&q_lower)
                || item.asset_class.to_lowercase().contains(&q_lower)
        })
        .collect();

    let mut crypto_hits = Vec::new();
    let mut yahoo_hits = Vec::new();

    let search_crypto = filter_norm.is_none_or(|f| f.eq_ignore_ascii_case("crypto"));
    let search_yahoo = filter_norm.is_none_or(|f| !f.eq_ignore_ascii_case("crypto"));

    std::thread::scope(|scope| {
        let h_crypto = search_crypto.then(|| {
            scope.spawn(|| {
                let catalog = fetch_or_refresh_crypto_catalog();
                match_crypto_catalog(&catalog, trimmed, 16)
            })
        });
        let h_yahoo = search_yahoo.then(|| {
            scope.spawn(|| {
                let encoded = percent_encode_query_value(trimmed);
                let agent = http_agent(3);
                let url1 = format!(
                    "https://query1.finance.yahoo.com/v1/finance/search?q={encoded}&quotesCount=14&newsCount=0"
                );
                let payload = get_json_with_agent(&agent, &url1, "yahoo search").or_else(|_| {
                    let url2 = format!(
                        "https://query2.finance.yahoo.com/v1/finance/search?q={encoded}&quotesCount=14&newsCount=0"
                    );
                    get_json_with_agent(&agent, &url2, "yahoo search fallback")
                });
                match payload {
                    Ok(v) => parse_yahoo_live_symbol_matches(&v),
                    Err(_) => Vec::new(),
                }
            })
        });

        if let Some(h) = h_crypto
            && let Ok(res) = h.join()
        {
            crypto_hits = res;
        }
        if let Some(h) = h_yahoo
            && let Ok(res) = h.join()
        {
            yahoo_hits = res;
        }
    });

    let mut merged = Vec::with_capacity(crypto_hits.len() + yahoo_hits.len() + local_hits.len());
    let mut seen_ids = BTreeSet::new();
    for item in yahoo_hits
        .into_iter()
        .chain(crypto_hits)
        .chain(local_hits)
    {
        if !matches_filter(&item) {
            continue;
        }
        if seen_ids.insert(item.instrument.as_str().to_owned()) {
            merged.push(item);
        }
    }

    merged.sort_by(|a, b| {
        let rank = |item: &LiveSymbolMatch| -> (u8, u8, usize) {
            let t_up = item.ticker.to_ascii_uppercase();
            let exact_base = t_up
                .strip_suffix("USDT")
                .or_else(|| t_up.strip_suffix("USD"))
                .is_some_and(|base| base == q_clean);
            let match_tier = if t_up == q_clean || exact_base {
                0_u8
            } else if t_up.starts_with(&q_clean) {
                1_u8
            } else if t_up.contains(&q_clean) {
                2_u8
            } else {
                3_u8
            };
            let live_tier = u8::from(!item.live);
            (match_tier, live_tier, item.ticker.len())
        };
        rank(a)
            .cmp(&rank(b))
            .then(a.instrument.as_str().cmp(b.instrument.as_str()))
    });
    merged.truncate(max_results);
    merged
}

// ============================================================================
// 2. Live Multi-Asset Fundamentals (Equities / ETFs / Crypto / FX / Macro)
// ============================================================================

fn extract_yahoo_raw_f64(obj: &Value, key: &str) -> Option<f64> {
    let field = obj.get(key)?;
    if let Some(raw) = field.get("raw") {
        json_f64(raw)
    } else {
        json_f64(field)
    }
}

fn coingecko_id_for_base(base: &str) -> Option<&'static str> {
    match base {
        "BTC" | "XBT" => Some("bitcoin"),
        "ETH" => Some("ethereum"),
        "SOL" => Some("solana"),
        "BNB" => Some("binancecoin"),
        "XRP" => Some("ripple"),
        "DOGE" | "XDG" => Some("dogecoin"),
        "ADA" => Some("cardano"),
        "AVAX" => Some("avalanche-2"),
        "LINK" => Some("chainlink"),
        "DOT" => Some("polkadot"),
        "TRX" => Some("tron"),
        "TON" => Some("the-open-network"),
        "SHIB" => Some("shiba-inu"),
        "SUI" => Some("sui"),
        "PEPE" => Some("pepe"),
        "LTC" => Some("litecoin"),
        "BCH" => Some("bitcoin-cash"),
        "UNI" => Some("uniswap"),
        "AAVE" => Some("aave"),
        "NEAR" => Some("near"),
        "APT" => Some("aptos"),
        "ARB" => Some("arbitrum"),
        "OP" => Some("optimism"),
        "ATOM" => Some("cosmos"),
        "FIL" => Some("filecoin"),
        "HBAR" => Some("hedera-hashgraph"),
        "XLM" => Some("stellar"),
        "INJ" => Some("injective-protocol"),
        "TAO" => Some("bittensor"),
        "HYPE" => Some("hyperliquid"),
        _ => None,
    }
}

fn parse_coingecko_global_json(payload: &Value) -> Option<CoinGeckoGlobalData> {
    let data = payload.get("data")?;
    let btc_dominance_pct = data
        .get("market_cap_percentage")
        .and_then(|m| m.get("btc"))
        .and_then(json_f64);
    let eth_dominance_pct = data
        .get("market_cap_percentage")
        .and_then(|m| m.get("eth"))
        .and_then(json_f64);
    let total_market_cap_usd = data
        .get("total_market_cap")
        .and_then(|m| m.get("usd"))
        .and_then(json_f64);
    let mcap_change_24h_pct = data
        .get("market_cap_change_percentage_24h_usd")
        .and_then(json_f64);
    if btc_dominance_pct.is_none() && total_market_cap_usd.is_none() {
        return None;
    }
    Some(CoinGeckoGlobalData {
        btc_dominance_pct,
        eth_dominance_pct,
        total_market_cap_usd,
        mcap_change_24h_pct,
    })
}

fn fetch_coingecko_global_cached() -> Option<CoinGeckoGlobalData> {
    let cache = COINGECKO_GLOBAL_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((fetched_at, ref data)) = *guard
        && fetched_at.elapsed() < COINGECKO_GLOBAL_TTL
    {
        return Some(data.clone());
    }

    let agent = http_agent(4);
    let payload = get_json_with_agent(
        &agent,
        "https://api.coingecko.com/api/v3/global",
        "coingecko global",
    )
    .ok()?;
    let parsed = parse_coingecko_global_json(&payload)?;
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), parsed.clone()));
    }
    Some(parsed)
}

pub(crate) fn parse_yahoo_quote_summary_fundamentals(
    instrument: &InstrumentId,
    payload: &Value,
    fetched_at_ms: i64,
) -> Option<LiveFundamentals> {
    let res = payload
        .get("quoteSummary")
        .and_then(|q| q.get("result"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())?;
    let price_obj = res.get("price");
    let detail_obj = res.get("summaryDetail");
    let stats_obj = res.get("defaultKeyStatistics");
    let profile_obj = res.get("assetProfile");

    let price = price_obj.and_then(|p| extract_yahoo_raw_f64(p, "regularMarketPrice"));
    let change_pct = price_obj
        .and_then(|p| extract_yahoo_raw_f64(p, "regularMarketChangePercent"))
        .map(|v| v * 100.0);
    let market_cap = price_obj
        .and_then(|p| extract_yahoo_raw_f64(p, "marketCap"))
        .or_else(|| detail_obj.and_then(|d| extract_yahoo_raw_f64(d, "marketCap")));
    let pe_ratio = detail_obj.and_then(|d| extract_yahoo_raw_f64(d, "trailingPE"));
    let forward_pe = detail_obj
        .and_then(|d| extract_yahoo_raw_f64(d, "forwardPE"))
        .or_else(|| stats_obj.and_then(|s| extract_yahoo_raw_f64(s, "forwardPE")));
    let eps_ttm = stats_obj.and_then(|s| extract_yahoo_raw_f64(s, "trailingEps"));
    let dividend_yield_pct = detail_obj
        .and_then(|d| extract_yahoo_raw_f64(d, "dividendYield"))
        .or_else(|| detail_obj.and_then(|d| extract_yahoo_raw_f64(d, "trailingAnnualDividendYield")))
        .map(|v| v * 100.0);
    let beta = detail_obj
        .and_then(|d| extract_yahoo_raw_f64(d, "beta"))
        .or_else(|| stats_obj.and_then(|s| extract_yahoo_raw_f64(s, "beta")));
    let high_52w = detail_obj.and_then(|d| extract_yahoo_raw_f64(d, "fiftyTwoWeekHigh"));
    let low_52w = detail_obj.and_then(|d| extract_yahoo_raw_f64(d, "fiftyTwoWeekLow"));
    let day_high = detail_obj
        .and_then(|d| extract_yahoo_raw_f64(d, "dayHigh"))
        .or_else(|| price_obj.and_then(|p| extract_yahoo_raw_f64(p, "regularMarketDayHigh")));
    let day_low = detail_obj
        .and_then(|d| extract_yahoo_raw_f64(d, "dayLow"))
        .or_else(|| price_obj.and_then(|p| extract_yahoo_raw_f64(p, "regularMarketDayLow")));
    let volume = price_obj
        .and_then(|p| extract_yahoo_raw_f64(p, "regularMarketVolume"))
        .or_else(|| detail_obj.and_then(|d| extract_yahoo_raw_f64(d, "volume")));
    let avg_volume = detail_obj
        .and_then(|d| extract_yahoo_raw_f64(d, "averageVolume"))
        .or_else(|| price_obj.and_then(|p| extract_yahoo_raw_f64(p, "averageDailyVolume3Month")));

    if price.is_none() && market_cap.is_none() && high_52w.is_none() {
        return None;
    }

    let name = price_obj
        .and_then(|p| p.get("longName").or_else(|| p.get("shortName")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| instrument.symbol_part())
        .to_owned();
    let currency = price_obj
        .and_then(|p| p.get("currency"))
        .and_then(Value::as_str)
        .unwrap_or("USD")
        .to_owned();
    let sector = profile_obj
        .and_then(|p| p.get("sector"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let industry = profile_obj
        .and_then(|p| p.get("industry"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Some(LiveFundamentals {
        instrument: instrument.clone(),
        name,
        asset_class: classify_instrument_asset_class(instrument).to_owned(),
        sector,
        industry,
        currency,
        price,
        change_pct,
        market_cap,
        pe_ratio,
        forward_pe,
        eps_ttm,
        dividend_yield_pct,
        beta,
        high_52w,
        low_52w,
        day_high,
        day_low,
        volume,
        avg_volume,
        volume_24h_usd: None,
        funding_rate: None,
        open_interest_usd: None,
        btc_dominance_pct: None,
        fear_greed_index: None,
        fear_greed_label: None,
        circulating_supply: None,
        source: "Yahoo Finance".to_owned(),
        live: true,
        fetched_at_ms,
    })
}

fn fetch_sec_cik_for_ticker(ticker: &str) -> Option<u64> {
    let key = ticker.trim().to_ascii_uppercase();
    if key.is_empty() {
        return None;
    }
    let cache = SEC_CIK_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((fetched_at, ref map)) = *guard
        && fetched_at.elapsed() < SEC_CIK_TTL
    {
        return map.get(&key).copied();
    }

    let dur = Duration::from_secs(5);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(dur)
        .timeout_read(dur)
        .user_agent(SEC_USER_AGENT)
        .build();
    let payload = get_json_with_agent(
        &agent,
        "https://www.sec.gov/files/company_tickers.json",
        "sec company_tickers",
    )
    .ok()?;
    let obj = payload.as_object()?;
    let mut map = BTreeMap::new();
    for entry in obj.values() {
        if let Some(t) = entry.get("ticker").and_then(Value::as_str)
            && let Some(cik) = entry.get("cik_str").and_then(Value::as_u64)
        {
            map.insert(t.trim().to_ascii_uppercase(), cik);
        }
    }
    let found = map.get(&key).copied();
    if !map.is_empty()
        && let Ok(mut guard) = cache.lock()
    {
        *guard = Some((Instant::now(), map));
    }
    found
}

fn fetch_sec_shares_and_eps(ticker: &str) -> (Option<f64>, Option<f64>) {
    let Some(cik) = fetch_sec_cik_for_ticker(ticker) else {
        return (None, None);
    };
    let dur = Duration::from_secs(5);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(dur)
        .timeout_read(dur)
        .user_agent(SEC_USER_AGENT)
        .build();
    let url = format!("https://data.sec.gov/api/xbrl/companyfacts/CIK{cik:010}.json");
    let Ok(payload) = get_json_with_agent(&agent, &url, "sec companyfacts") else {
        return (None, None);
    };

    let shares = payload
        .get("facts")
        .and_then(|f| f.get("dei"))
        .and_then(|d| d.get("EntityCommonStockSharesOutstanding"))
        .and_then(|e| e.get("units"))
        .and_then(|u| u.get("shares"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|row| row.get("val"))
        .and_then(json_f64)
        .filter(|v| *v > 0.0);

    // Most recent 10-K annual diluted EPS as reliable EPS fallback
    let eps = payload
        .get("facts")
        .and_then(|f| f.get("us-gaap"))
        .and_then(|g| g.get("EarningsPerShareDiluted"))
        .and_then(|e| e.get("units"))
        .and_then(|u| u.get("USD/shares"))
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .rev()
                .find(|row| row.get("form").and_then(Value::as_str) == Some("10-K"))
                .and_then(|row| row.get("val"))
                .and_then(json_f64)
        });

    (shares, eps)
}

fn fetch_yahoo_chart_meta_fallback(
    instrument: &InstrumentId,
    yf_sym: &str,
    fetched_at_ms: i64,
) -> Option<LiveFundamentals> {
    let encoded = percent_encode_query_value(yf_sym);
    let agent = http_agent(4);
    let url = format!(
        "https://query1.finance.yahoo.com/v8/finance/chart/{encoded}?interval=1d&range=5d&includePrePost=true"
    );
    let payload = get_json_with_agent(&agent, &url, "yahoo chart meta").ok()?;
    let meta = payload
        .get("chart")
        .and_then(|c| c.get("result"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|r| r.get("meta"))?;

    let price = meta.get("regularMarketPrice").and_then(json_f64).filter(|p| *p > 0.0);
    let prev = meta.get("chartPreviousClose").and_then(json_f64).filter(|p| *p > 0.0);
    let change_pct = meta
        .get("regularMarketChangePercent")
        .and_then(json_f64)
        .or_else(|| match (price, prev) {
            (Some(p), Some(pr)) if pr > 0.0 => Some(((p - pr) / pr) * 100.0),
            _ => None,
        });
    let high_52w = meta.get("fiftyTwoWeekHigh").and_then(json_f64).filter(|v| *v > 0.0);
    let low_52w = meta.get("fiftyTwoWeekLow").and_then(json_f64).filter(|v| *v > 0.0);
    let day_high = meta.get("regularMarketDayHigh").and_then(json_f64).filter(|v| *v > 0.0);
    let day_low = meta.get("regularMarketDayLow").and_then(json_f64).filter(|v| *v > 0.0);
    let volume = meta.get("regularMarketVolume").and_then(json_f64).filter(|v| *v > 0.0);
    let name = meta
        .get("longName")
        .or_else(|| meta.get("shortName"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| instrument.symbol_part())
        .to_owned();
    let currency = meta
        .get("currency")
        .and_then(Value::as_str)
        .unwrap_or("USD")
        .to_owned();

    let asset_class = classify_instrument_asset_class(instrument);
    let mut market_cap = None;
    let mut eps_ttm = None;
    let mut pe_ratio = None;
    let mut source = "Yahoo Chart".to_owned();

    if asset_class == "Stocks" {
        let (shares, sec_eps) = fetch_sec_shares_and_eps(instrument.symbol_part());
        if let (Some(p), Some(sh)) = (price, shares) {
            market_cap = Some(p * sh);
            source = "Yahoo Chart + SEC EDGAR".to_owned();
        }
        if let Some(e) = sec_eps {
            eps_ttm = Some(e);
            if let Some(p) = price
                && e > 0.0
            {
                pe_ratio = Some(p / e);
            }
            source = "Yahoo Chart + SEC EDGAR".to_owned();
        }
    }

    Some(LiveFundamentals {
        instrument: instrument.clone(),
        name,
        asset_class: asset_class.to_owned(),
        sector: None,
        industry: None,
        currency,
        price,
        change_pct,
        market_cap,
        pe_ratio,
        forward_pe: None,
        eps_ttm,
        dividend_yield_pct: None,
        beta: None,
        high_52w,
        low_52w,
        day_high,
        day_low,
        volume,
        avg_volume: None,
        volume_24h_usd: None,
        funding_rate: None,
        open_interest_usd: None,
        btc_dominance_pct: None,
        fear_greed_index: None,
        fear_greed_label: None,
        circulating_supply: None,
        source,
        live: price.is_some(),
        fetched_at_ms,
    })
}

fn fetch_crypto_fundamentals(instrument: &InstrumentId, fetched_at_ms: i64) -> LiveFundamentals {
    let (base, quote) = crypto_base_quote(instrument);
    let binance_sym = normalize_binance_symbol(instrument);
    let cg_id = coingecko_id_for_base(&base);

    let mut ticker_price: Option<f64> = None;
    let mut ticker_chg: Option<f64> = None;
    let mut ticker_vol_usd: Option<f64> = None;
    let mut ticker_high: Option<f64> = None;
    let mut ticker_low: Option<f64> = None;
    let mut cg_market_cap: Option<f64> = None;
    let mut cg_supply: Option<f64> = None;
    let mut cg_name: Option<String> = None;
    let mut cg_global: Option<CoinGeckoGlobalData> = None;
    let mut deriv_funding: Option<f64> = None;
    let mut deriv_oi_usd: Option<f64> = None;
    let mut fng_val: Option<u8> = None;
    let mut fng_lbl: Option<String> = None;

    std::thread::scope(|scope| {
        let h_ticker = scope.spawn(|| {
            let agent = http_agent(4);
            let path = format!("/api/v3/ticker/24hr?symbol={binance_sym}");
            get_binance_spot_json_with_agent(&agent, &path, "binance 24hr stats").ok()
        });
        let h_deriv = scope.spawn(|| fetch_crypto_derivatives(instrument.as_str()));
        let h_global = scope.spawn(fetch_coingecko_global_cached);
        let h_fng = scope.spawn(fetch_fear_and_greed);
        let h_cg_coin = cg_id.map(|id| {
            scope.spawn(move || {
                let agent = http_agent(4);
                let url = format!(
                    "https://api.coingecko.com/api/v3/coins/markets?vs_currency=usd&ids={id}&per_page=1"
                );
                get_json_with_agent(&agent, &url, "coingecko coin market").ok()
            })
        });

        if let Ok(Some(v)) = h_ticker.join() {
            ticker_price = v.get("lastPrice").and_then(json_f64).filter(|p| *p > 0.0);
            ticker_chg = v.get("priceChangePercent").and_then(json_f64);
            ticker_vol_usd = v.get("quoteVolume").and_then(json_f64).filter(|q| *q >= 0.0);
            ticker_high = v.get("highPrice").and_then(json_f64).filter(|p| *p > 0.0);
            ticker_low = v.get("lowPrice").and_then(json_f64).filter(|p| *p > 0.0);
        }
        if let Ok(d) = h_deriv.join()
            && d.live
        {
            deriv_funding = Some(d.funding_rate);
            if d.open_interest_usd > 0.0 {
                deriv_oi_usd = Some(d.open_interest_usd);
            }
        }
        if let Ok(g) = h_global.join() {
            cg_global = g;
        }
        if let Ok(f) = h_fng.join()
            && f.live
        {
            fng_val = Some(f.value);
            fng_lbl = Some(f.classification);
        }
        if let Some(h) = h_cg_coin
            && let Ok(Some(v)) = h.join()
            && let Some(row) = v.as_array().and_then(|a| a.first())
        {
            cg_market_cap = row.get("market_cap").and_then(json_f64).filter(|m| *m > 0.0);
            cg_supply = row
                .get("circulating_supply")
                .and_then(json_f64)
                .filter(|s| *s > 0.0);
            cg_name = row
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if ticker_price.is_none() {
                ticker_price = row
                    .get("current_price")
                    .and_then(json_f64)
                    .filter(|p| *p > 0.0);
            }
            if ticker_vol_usd.is_none() {
                ticker_vol_usd = row
                    .get("total_volume")
                    .and_then(json_f64)
                    .filter(|v| *v >= 0.0);
            }
            if ticker_chg.is_none() {
                ticker_chg = row
                    .get("price_change_percentage_24h")
                    .and_then(json_f64);
            }
        }
    });

    let live = ticker_price.is_some()
        || cg_market_cap.is_some()
        || deriv_funding.is_some()
        || cg_global.is_some();
    let mut sources = Vec::new();
    if ticker_price.is_some() || deriv_funding.is_some() {
        sources.push("Binance");
    }
    if cg_market_cap.is_some() || cg_global.is_some() {
        sources.push("CoinGecko");
    }
    if fng_val.is_some() {
        sources.push("Alternative.me");
    }

    LiveFundamentals {
        instrument: instrument.clone(),
        name: cg_name.unwrap_or_else(|| format!("{base} / {quote}")),
        asset_class: "Crypto".to_owned(),
        sector: Some("Digital Assets".to_owned()),
        industry: None,
        currency: quote,
        price: ticker_price,
        change_pct: ticker_chg,
        market_cap: cg_market_cap,
        pe_ratio: None,
        forward_pe: None,
        eps_ttm: None,
        dividend_yield_pct: None,
        beta: None,
        high_52w: None,
        low_52w: None,
        day_high: ticker_high,
        day_low: ticker_low,
        volume: None,
        avg_volume: None,
        volume_24h_usd: ticker_vol_usd,
        funding_rate: deriv_funding,
        open_interest_usd: deriv_oi_usd,
        btc_dominance_pct: cg_global.as_ref().and_then(|g| g.btc_dominance_pct),
        fear_greed_index: fng_val,
        fear_greed_label: fng_lbl,
        circulating_supply: cg_supply,
        source: if sources.is_empty() {
            "Offline".to_owned()
        } else {
            sources.join(" + ")
        },
        live,
        fetched_at_ms,
    }
}

/// Fetches real live fundamentals / market stats across Equities, ETFs, Crypto, FX, Indices,
/// Commodities, and Bonds with a 5-minute TTL cache and honest `live: bool` flag.
pub fn fetch_live_fundamentals(instrument: &InstrumentId) -> LiveFundamentals {
    let cache_key = instrument.as_str().to_owned();
    let cache = FUNDAMENTALS_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((cached_at, snap)) = guard.get(&cache_key)
        && cached_at.elapsed() < FUNDAMENTALS_TTL
    {
        return snap.clone();
    }

    let ts = now_ms();
    let snap = if is_crypto_instrument(instrument) {
        fetch_crypto_fundamentals(instrument, ts)
    } else {
        let yf_sym = normalize_yahoo_symbol(instrument);
        let encoded = percent_encode_query_value(&yf_sym);
        let summary_url = format!(
            "https://query1.finance.yahoo.com/v10/finance/quoteSummary/{encoded}?modules=price,summaryDetail,defaultKeyStatistics,assetProfile"
        );
        let from_summary = get_yahoo_authed_json(&summary_url, "yahoo quoteSummary")
            .ok()
            .and_then(|v| parse_yahoo_quote_summary_fundamentals(instrument, &v, ts));
        if let Some(fund) = from_summary {
            fund
        } else if let Some(fallback) = fetch_yahoo_chart_meta_fallback(instrument, &yf_sym, ts) {
            fallback
        } else {
            LiveFundamentals {
                instrument: instrument.clone(),
                name: instrument.symbol_part().to_owned(),
                asset_class: classify_instrument_asset_class(instrument).to_owned(),
                sector: None,
                industry: None,
                currency: "USD".to_owned(),
                price: None,
                change_pct: None,
                market_cap: None,
                pe_ratio: None,
                forward_pe: None,
                eps_ttm: None,
                dividend_yield_pct: None,
                beta: None,
                high_52w: None,
                low_52w: None,
                day_high: None,
                day_low: None,
                volume: None,
                avg_volume: None,
                volume_24h_usd: None,
                funding_rate: None,
                open_interest_usd: None,
                btc_dominance_pct: None,
                fear_greed_index: None,
                fear_greed_label: None,
                circulating_supply: None,
                source: "Offline".to_owned(),
                live: false,
                fetched_at_ms: ts,
            }
        }
    };

    if snap.live
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(cache_key, (Instant::now(), snap.clone()));
    }
    snap
}

// ============================================================================
// 3. Live Multi-Market Breaking News (Yahoo Finance Search + RSS + CoinDesk + CoinTelegraph)
// ============================================================================

fn strip_cdata(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("<![CDATA[")
        && let Some(inner) = rest.strip_suffix("]]>")
    {
        return inner.trim();
    }
    trimmed
}

fn decode_xml_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#8217;", "'")
        .replace("&#x2019;", "'")
        .replace("&#8216;", "'")
        .replace("&#8220;", "\"")
        .replace("&#8221;", "\"")
        .replace("&#8211;", "-")
        .replace("&#8212;", "-")
        .replace("\u{00e2}\u{0080}\u{0099}", "'")
}

fn extract_xml_tag_value<'a>(chunk: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut cursor = chunk;
    while let Some((_, after_open)) = cursor.split_once(&open) {
        let first_ch = after_open.chars().next()?;
        if matches!(first_ch, '>' | ' ' | '\t' | '\n' | '\r')
            && let Some((_, after_gt)) = after_open.split_once('>')
            && let Some((inner, _)) = after_gt.split_once(&close)
        {
            return Some(inner);
        }
        cursor = after_open;
    }
    None
}

fn parse_rfc2822_month(mon: &str) -> Option<u32> {
    match mon.trim().to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

/// Parses an RFC 2822 / RSS `<pubDate>` string (e.g. `"Sat, 19 Dec 2026 13:20:02 +0000"`) into
/// UTC epoch milliseconds.
pub(crate) fn parse_rfc2822_timestamp_ms(raw: &str) -> Option<i64> {
    let without_dow = raw
        .split_once(',')
        .map_or(raw.trim(), |(_, rhs)| rhs.trim());
    let parts: Vec<&str> = without_dow.split_whitespace().collect();
    let day = parts.first()?.parse::<u32>().ok()?;
    let month = parse_rfc2822_month(parts.get(1)?)?;
    let year = parts.get(2)?.parse::<i64>().ok()?;
    let time_str = parts.get(3)?;
    let tz_str = parts.get(4).copied().unwrap_or("+0000");

    if !(1970..=9999).contains(&year) || day == 0 || day > days_in_month(year, month) {
        return None;
    }

    let mut tp = time_str.split(':');
    let hour = tp.next()?.parse::<i64>().ok()?;
    let minute = tp.next()?.parse::<i64>().ok()?;
    let second = tp.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }

    let offset_secs: i64 = match tz_str.to_ascii_uppercase().as_str() {
        "GMT" | "UTC" | "UT" | "Z" => 0,
        "EST" => -5 * 3_600,
        "EDT" => -4 * 3_600,
        "CST" => -6 * 3_600,
        "CDT" => -5 * 3_600,
        "MST" => -7 * 3_600,
        "MDT" => -6 * 3_600,
        "PST" => -8 * 3_600,
        "PDT" => -7 * 3_600,
        other => {
            let (sign, digits) = if let Some(d) = other.strip_prefix('+') {
                (1_i64, d)
            } else if let Some(d) = other.strip_prefix('-') {
                (-1_i64, d)
            } else {
                (1_i64, "0000")
            };
            let clean_digits: String = digits.chars().filter(char::is_ascii_digit).collect();
            let h_val: i64 = clean_digits
                .get(0..2)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let m_val: i64 = clean_digits
                .get(2..4)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            sign * (h_val * 3_600 + m_val * 60)
        }
    };

    let days = days_from_civil(year, month, day);
    let local_secs = days
        .saturating_mul(86_400)
        .saturating_add(hour * 3_600)
        .saturating_add(minute * 60)
        .saturating_add(second);
    let utc_secs = local_secs.saturating_sub(offset_secs);
    Some(utc_secs.saturating_mul(1_000))
}

/// Parses RSS 2.0 XML `<item>` entries (Yahoo Finance RSS, CoinDesk RSS, CoinTelegraph RSS) into
/// [`LiveNewsItem`]s without external XML dependencies.
pub(crate) fn parse_rss_news_xml(
    xml: &str,
    default_source: &str,
    category: &str,
    symbols: &[String],
    now_secs: i64,
) -> Vec<LiveNewsItem> {
    let mut out = Vec::new();
    let mut cursor = xml;
    let mut idx = 0_usize;

    while let Some((_, after_item)) = cursor.split_once("<item") {
        let Some((_, item_start)) = after_item.split_once('>') else {
            break;
        };
        let Some((body, rest)) = item_start.split_once("</item>") else {
            break;
        };
        cursor = rest;
        idx = idx.saturating_add(1);

        let Some(raw_title) = extract_xml_tag_value(body, "title") else {
            continue;
        };
        let title = decode_xml_entities(strip_cdata(raw_title)).trim().to_owned();
        if title.is_empty() {
            continue;
        }
        let url = extract_xml_tag_value(body, "link")
            .map(|s| decode_xml_entities(strip_cdata(s)).trim().to_owned())
            .unwrap_or_default();
        let id = extract_xml_tag_value(body, "guid")
            .map(|s| strip_cdata(s).trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("rss-{}-{idx}", default_source.to_lowercase()));
        let published_at_ms = extract_xml_tag_value(body, "pubDate")
            .and_then(|s| parse_rfc2822_timestamp_ms(strip_cdata(s)))
            .unwrap_or_else(|| now_secs.saturating_mul(1_000));
        let published_ago = format_relative_age(published_at_ms / 1_000, now_secs);
        let sentiment = classify_headline_sentiment(&title).to_owned();

        out.push(LiveNewsItem {
            id,
            title,
            source: default_source.to_owned(),
            url,
            published_at_ms,
            published_ago,
            sentiment,
            category: category.to_owned(),
            symbols: symbols.to_vec(),
            live: true,
        });
    }
    out
}

pub(crate) fn parse_yahoo_search_live_news(
    payload: &Value,
    default_category: &str,
    now_secs: i64,
) -> Vec<LiveNewsItem> {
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
            .map_or_else(|| format!("yf-live-{}", idx.saturating_add(1)), str::to_owned);
        let source = item
            .get("publisher")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Yahoo Finance")
            .to_owned();
        let url = item
            .get("link")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let pub_secs = item
            .get("providerPublishTime")
            .and_then(json_i64)
            .unwrap_or(now_secs);
        let published_at_ms = pub_secs.saturating_mul(1_000);
        let published_ago = format_relative_age(pub_secs, now_secs);
        let symbols: Vec<String> = item
            .get("relatedTickers")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let sentiment = classify_headline_sentiment(title).to_owned();
        out.push(LiveNewsItem {
            id,
            title: title.to_owned(),
            source,
            url,
            published_at_ms,
            published_ago,
            sentiment,
            category: default_category.to_owned(),
            symbols,
            live: true,
        });
    }
    out
}

pub(crate) fn parse_cryptocompare_news_json(payload: &Value, now_secs: i64) -> Vec<LiveNewsItem> {
    let Some(rows) = payload.get("Data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        let Some(title) = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| row.get("id").and_then(json_i64).map(|n| n.to_string()))
            .unwrap_or_else(|| format!("cc-{}", idx.saturating_add(1)));
        let source = row
            .get("source_info")
            .and_then(|s| s.get("name"))
            .and_then(Value::as_str)
            .or_else(|| row.get("source").and_then(Value::as_str))
            .unwrap_or("CryptoCompare")
            .to_owned();
        let url = row
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let pub_secs = row
            .get("published_on")
            .and_then(json_i64)
            .unwrap_or(now_secs);
        let symbols: Vec<String> = row
            .get("categories")
            .and_then(Value::as_str)
            .map(|cats| {
                cats.split('|')
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .take(4)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        out.push(LiveNewsItem {
            id,
            title: title.to_owned(),
            source,
            url,
            published_at_ms: pub_secs.saturating_mul(1_000),
            published_ago: format_relative_age(pub_secs, now_secs),
            sentiment: classify_headline_sentiment(title).to_owned(),
            category: "Crypto".to_owned(),
            symbols,
            live: true,
        });
    }
    out
}

fn deduplicate_and_sort_news(items: Vec<LiveNewsItem>, limit: usize) -> Vec<LiveNewsItem> {
    let mut seen_titles = BTreeSet::new();
    let mut seen_urls = BTreeSet::new();
    let mut deduped = Vec::with_capacity(items.len());

    let mut sorted = items;
    sorted.sort_by_key(|a| std::cmp::Reverse(a.published_at_ms));

    for item in sorted {
        let norm_title: String = item
            .title
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if norm_title.is_empty() || !seen_titles.insert(norm_title) {
            continue;
        }
        if !item.url.is_empty() && !seen_urls.insert(item.url.clone()) {
            continue;
        }
        deduped.push(item);
        if deduped.len() >= limit {
            break;
        }
    }
    deduped
}

/// Fetches real breaking news headlines across Crypto & TradFi (Yahoo Finance Search + RSS +
/// CoinDesk RSS + CoinTelegraph RSS + CryptoCompare fallback), deduplicated, sorted newest-first,
/// and cached for 2 minutes.
pub fn fetch_live_market_news(symbol: Option<&str>, limit: usize) -> Vec<LiveNewsItem> {
    let clamped_limit = limit.clamp(1, 50);
    let cache_key = symbol
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ALL".to_owned());

    let cache = NEWS_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((fetched_at, items)) = guard.get(&cache_key)
        && fetched_at.elapsed() < NEWS_TTL
    {
        return items.iter().take(clamped_limit).cloned().collect();
    }

    let now_secs = now_ms() / 1_000;
    let mut collected = Vec::new();

    if let Some(raw_sym) = symbol.map(str::trim).filter(|s| !s.is_empty()) {
        let inst_opt = InstrumentId::new(raw_sym).ok();
        let is_crypto = inst_opt.as_ref().is_some_and(is_crypto_instrument);
        let yf_q = match &inst_opt {
            Some(inst) if is_crypto => format!("{}-USD", crypto_base_quote(inst).0),
            Some(inst) => normalize_yahoo_symbol(inst),
            None => raw_sym.to_ascii_uppercase(),
        };
        let base_filter = inst_opt
            .as_ref()
            .filter(|i| is_crypto_instrument(i))
            .map(|i| crypto_base_quote(i).0.to_lowercase());
        let category = if is_crypto { "Crypto" } else { "Markets" };
        let sym_tag = vec![raw_sym.to_ascii_uppercase()];

        std::thread::scope(|scope| {
            let h_yf_search = scope.spawn(|| {
                let agent = http_agent(4);
                let encoded = percent_encode_query_value(&yf_q);
                let url = format!(
                    "https://query1.finance.yahoo.com/v1/finance/search?q={encoded}&quotesCount=1&newsCount=12"
                );
                get_json_with_agent(&agent, &url, "yahoo news search")
                    .map(|v| parse_yahoo_search_live_news(&v, category, now_secs))
                    .unwrap_or_default()
            });
            let h_yf_rss = scope.spawn(|| {
                let agent = http_agent(4);
                let encoded = percent_encode_query_value(&yf_q);
                let url = format!("https://feeds.finance.yahoo.com/rss/2.0/headline?s={encoded}");
                get_text_with_agent(&agent, &url, "yahoo rss")
                    .map(|xml| parse_rss_news_xml(&xml, "Yahoo Finance", category, &sym_tag, now_secs))
                    .unwrap_or_default()
            });
            let h_crypto_rss = is_crypto.then(|| {
                scope.spawn(|| {
                    let agent = http_agent(4);
                    let mut items = Vec::new();
                    if let Ok(xml) = get_text_with_agent(
                        &agent,
                        "https://www.coindesk.com/arc/outboundfeeds/rss/",
                        "coindesk rss",
                    ) {
                        items.extend(parse_rss_news_xml(
                            &xml,
                            "CoinDesk",
                            "Crypto",
                            &sym_tag,
                            now_secs,
                        ));
                    }
                    if items.is_empty()
                        && let Ok(cc) = get_json_with_agent(
                            &agent,
                            "https://min-api.cryptocompare.com/data/v2/news/?lang=EN",
                            "cryptocompare news",
                        )
                    {
                        items.extend(parse_cryptocompare_news_json(&cc, now_secs));
                    }
                    if let Some(ref base_kw) = base_filter {
                        let matching: Vec<LiveNewsItem> = items
                            .iter()
                            .filter(|n| n.title.to_lowercase().contains(base_kw))
                            .cloned()
                            .collect();
                        if !matching.is_empty() {
                            return matching;
                        }
                    }
                    items.into_iter().take(6).collect()
                })
            });

            if let Ok(v) = h_yf_search.join() {
                collected.extend(v);
            }
            if let Ok(v) = h_yf_rss.join() {
                collected.extend(v);
            }
            if let Some(h) = h_crypto_rss
                && let Ok(v) = h.join()
            {
                collected.extend(v);
            }
        });
    } else {
        std::thread::scope(|scope| {
            let h_yf_rss = scope.spawn(|| {
                let agent = http_agent(4);
                let url = "https://feeds.finance.yahoo.com/rss/2.0/headline?s=NVDA,SPY,AAPL,BTC-USD,EURUSD=X,GC=F";
                get_text_with_agent(&agent, url, "yahoo global rss")
                    .map(|xml| parse_rss_news_xml(&xml, "Yahoo Finance", "Markets", &[], now_secs))
                    .unwrap_or_default()
            });
            let h_yf_search = scope.spawn(|| {
                let agent = http_agent(4);
                let url = "https://query1.finance.yahoo.com/v1/finance/search?q=SPY&quotesCount=1&newsCount=10";
                get_json_with_agent(&agent, url, "yahoo market news")
                    .map(|v| parse_yahoo_search_live_news(&v, "Equities", now_secs))
                    .unwrap_or_default()
            });
            let h_coindesk = scope.spawn(|| {
                let agent = http_agent(4);
                get_text_with_agent(
                    &agent,
                    "https://www.coindesk.com/arc/outboundfeeds/rss/",
                    "coindesk rss",
                )
                .map(|xml| parse_rss_news_xml(&xml, "CoinDesk", "Crypto", &[], now_secs))
                .unwrap_or_default()
            });
            let h_cointelegraph = scope.spawn(|| {
                let agent = http_agent(4);
                get_text_with_agent(&agent, "https://cointelegraph.com/rss", "cointelegraph rss")
                    .map(|xml| parse_rss_news_xml(&xml, "CoinTelegraph", "Crypto", &[], now_secs))
                    .unwrap_or_default()
            });

            if let Ok(v) = h_yf_rss.join() {
                collected.extend(v);
            }
            if let Ok(v) = h_yf_search.join() {
                collected.extend(v);
            }
            if let Ok(v) = h_coindesk.join() {
                collected.extend(v);
            }
            if let Ok(v) = h_cointelegraph.join() {
                collected.extend(v);
            }
        });
    }

    let final_items = deduplicate_and_sort_news(collected, 50);
    if !final_items.is_empty() {
        if let Ok(mut guard) = cache.lock() {
            guard.insert(cache_key, (Instant::now(), final_items.clone()));
        }
        return final_items.into_iter().take(clamped_limit).collect();
    }

    if let Ok(guard) = cache.lock()
        && let Some((_, stale)) = guard.get(&cache_key)
    {
        return stale.iter().take(clamped_limit).cloned().collect();
    }
    Vec::new()
}

// ============================================================================
// 4. Live Economic Calendar (ForexFactory / Faireconomy Weekly JSON)
// ============================================================================

/// Parses an RFC 3339 timestamp with explicit timezone offset (e.g. `"2026-12-14T08:30:00-05:00"`
/// or `"2026-12-14T13:30:00Z"`) into UTC epoch milliseconds.
pub(crate) fn parse_rfc3339_offset_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let (date_part, rest) = trimmed
        .split_once('T')
        .or_else(|| trimmed.split_once('t'))
        .or_else(|| trimmed.split_once(' '))?;

    let mut dp = date_part.split('-');
    let year = dp.next()?.parse::<i64>().ok()?;
    let month = dp.next()?.parse::<u32>().ok()?;
    let day = dp.next()?.parse::<u32>().ok()?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }

    let (time_part, offset_secs): (&str, i64) = if let Some(t) = rest
        .strip_suffix('Z')
        .or_else(|| rest.strip_suffix('z'))
    {
        (t, 0)
    } else if let Some((t, off)) = rest.rsplit_once('+') {
        let mut op = off.split(':');
        let oh = op.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let om = op.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        (t, oh * 3_600 + om * 60)
    } else if let Some((t, off)) = rest.rsplit_once('-') {
        let mut op = off.split(':');
        let oh = op.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let om = op.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        (t, -(oh * 3_600 + om * 60))
    } else {
        (rest, 0)
    };

    let mut tp = time_part.split(':');
    let hour = tp.next()?.parse::<i64>().ok()?;
    let minute = tp.next()?.parse::<i64>().ok()?;
    let second = tp
        .next()
        .and_then(|s| s.split('.').next())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let local_secs = days
        .saturating_mul(86_400)
        .saturating_add(hour * 3_600)
        .saturating_add(minute * 60)
        .saturating_add(second);
    let utc_secs = local_secs.saturating_sub(offset_secs);
    Some(utc_secs.saturating_mul(1_000))
}

fn format_utc_display_short(ts_ms: i64) -> String {
    let iso = format_iso_utc_from_ms(ts_ms);
    let date_time = iso.trim_end_matches('Z').replace('T', " ");
    let trimmed = date_time.get(0..16).unwrap_or(&date_time);
    format!("{trimmed} UTC")
}

pub(crate) fn parse_economic_calendar_json(payload: &Value) -> Vec<LiveEconomicEvent> {
    let Some(rows) = payload.as_array() else {
        return Vec::new();
    };
    let mut events = Vec::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        let Some(title) = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let country = row
            .get("country")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("GLOBAL")
            .to_ascii_uppercase();
        let raw_impact = row
            .get("impact")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("Low");
        let impact = if raw_impact.eq_ignore_ascii_case("high") {
            "High".to_owned()
        } else if raw_impact.eq_ignore_ascii_case("medium") {
            "Medium".to_owned()
        } else if raw_impact.eq_ignore_ascii_case("holiday") {
            "Holiday".to_owned()
        } else {
            "Low".to_owned()
        };
        let date = row
            .get("date")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let timestamp_ms = parse_rfc3339_offset_ms(&date).unwrap_or(0);
        let date_display = if timestamp_ms > 0 {
            format_utc_display_short(timestamp_ms)
        } else {
            date.clone()
        };
        let forecast = row
            .get("forecast")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let previous = row
            .get("previous")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let actual = row
            .get("actual")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let slug: String = title
            .to_lowercase()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(20)
            .collect();
        events.push(LiveEconomicEvent {
            id: format!("ff-{}-{slug}-{idx}", country.to_lowercase()),
            title: title.to_owned(),
            country,
            impact,
            date,
            date_display,
            timestamp_ms,
            forecast,
            previous,
            actual,
            live: true,
        });
    }
    events.sort_by_key(|e| e.timestamp_ms);
    events
}

fn offline_fallback_economic_calendar() -> Vec<LiveEconomicEvent> {
    let raw = crate::economic_events();
    let Some(rows) = raw.get("events").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(title) = row.get("title").and_then(Value::as_str) else {
            continue;
        };
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("offline-econ")
            .to_owned();
        let country = row
            .get("currency")
            .or_else(|| row.get("country"))
            .and_then(Value::as_str)
            .unwrap_or("USD")
            .to_ascii_uppercase();
        let raw_imp = row.get("impact").and_then(Value::as_str).unwrap_or("Medium");
        let impact = if raw_imp.eq_ignore_ascii_case("high") {
            "High".to_owned()
        } else if raw_imp.eq_ignore_ascii_case("medium") {
            "Medium".to_owned()
        } else {
            "Low".to_owned()
        };
        let date_day = row.get("date").and_then(Value::as_str).unwrap_or("");
        let time_utc = row.get("timeUtc").and_then(Value::as_str).unwrap_or("13:30");
        let iso = format!("{date_day}T{time_utc}:00Z");
        let timestamp_ms = parse_rfc3339_offset_ms(&iso).unwrap_or(0);
        let date_display = format!("{date_day} {time_utc} UTC");
        let forecast = row
            .get("forecast")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let previous = row
            .get("previous")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let actual = row
            .get("actual")
            .and_then(Value::as_str)
            .map(str::to_owned);
        out.push(LiveEconomicEvent {
            id,
            title: title.to_owned(),
            country,
            impact,
            date: iso,
            date_display,
            timestamp_ms,
            forecast,
            previous,
            actual,
            live: false,
        });
    }
    out.sort_by_key(|e| e.timestamp_ms);
    out
}

/// Fetches the real current-week global macroeconomic calendar from
/// `https://nfs.faireconomy.media/ff_calendar_thisweek.json` (cached 15 minutes, clean offline fallback).
pub fn fetch_live_economic_calendar() -> Vec<LiveEconomicEvent> {
    let cache = CALENDAR_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((fetched_at, ref events)) = *guard
        && fetched_at.elapsed() < CALENDAR_TTL
        && !events.is_empty()
    {
        return events.clone();
    }

    let agent = http_agent(5);
    let url = "https://nfs.faireconomy.media/ff_calendar_thisweek.json";
    if let Ok(payload) = get_json_with_agent(&agent, url, "faireconomy economic calendar") {
        let events = parse_economic_calendar_json(&payload);
        if !events.is_empty() {
            if let Ok(mut guard) = cache.lock() {
                *guard = Some((Instant::now(), events.clone()));
            }
            return events;
        }
    }

    if let Ok(guard) = cache.lock()
        && let Some((_, ref stale)) = *guard
        && !stale.is_empty()
    {
        return stale.clone();
    }
    offline_fallback_economic_calendar()
}

// ============================================================================
// 5. Live Global Macro Snapshot (DXY, US10Y, VIX, Gold, WTI, BTC.D, Crypto Cap, F&G)
// ============================================================================

#[derive(Debug, Clone)]
struct ParsedYahooQuote {
    price: f64,
    bid: Option<f64>,
    ask: Option<f64>,
    change_pct: f64,
    volume: f64,
    day_high: Option<f64>,
    day_low: Option<f64>,
    session_label: String,
    timestamp_ms: i64,
}

fn yahoo_market_state_to_session(state: &str) -> &'static str {
    match state.trim().to_ascii_uppercase().as_str() {
        "PRE" | "PREPRE" => "PRE",
        "REGULAR" => "REG",
        "POST" | "POSTPOST" => "AH",
        _ => "CLOSED",
    }
}

fn session_from_yahoo_trading_periods(meta: &Value, now_sec: i64) -> &'static str {
    let Some(periods) = meta.get("currentTradingPeriod") else {
        return "REG";
    };
    let in_period = |name: &str| -> bool {
        let Some(p) = periods.get(name) else {
            return false;
        };
        let Some(start) = p.get("start").and_then(json_i64) else {
            return false;
        };
        let Some(end) = p.get("end").and_then(json_i64) else {
            return false;
        };
        now_sec >= start && now_sec <= end
    };
    if in_period("regular") {
        "REG"
    } else if in_period("pre") {
        "PRE"
    } else if in_period("post") {
        "AH"
    } else {
        "CLOSED"
    }
}

fn parse_yahoo_spark_quotes(payload: &Value) -> BTreeMap<String, ParsedYahooQuote> {
    let mut map = BTreeMap::new();
    let Some(results) = payload
        .get("spark")
        .and_then(|s| s.get("result"))
        .and_then(Value::as_array)
    else {
        return map;
    };
    let now_sec = now_ms() / 1_000;

    for entry in results {
        let Some(resp) = entry
            .get("response")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        else {
            continue;
        };
        let Some(meta) = resp.get("meta") else {
            continue;
        };
        let Some(sym) = meta
            .get("symbol")
            .or_else(|| entry.get("symbol"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(price) = meta
            .get("regularMarketPrice")
            .and_then(json_f64)
            .filter(|p| *p > 0.0)
        else {
            continue;
        };
        let prev = meta
            .get("chartPreviousClose")
            .or_else(|| meta.get("previousClose"))
            .and_then(json_f64)
            .filter(|p| *p > 0.0);
        let change_pct = meta
            .get("regularMarketChangePercent")
            .and_then(json_f64)
            .or_else(|| prev.map(|pr| ((price - pr) / pr) * 100.0))
            .unwrap_or(0.0);
        let volume = meta
            .get("regularMarketVolume")
            .and_then(json_f64)
            .unwrap_or(0.0)
            .max(0.0);
        let day_high = meta
            .get("regularMarketDayHigh")
            .and_then(json_f64)
            .filter(|v| *v > 0.0);
        let day_low = meta
            .get("regularMarketDayLow")
            .and_then(json_f64)
            .filter(|v| *v > 0.0);
        let ts_ms = meta
            .get("regularMarketTime")
            .and_then(json_i64)
            .map_or_else(now_ms, |s| s.saturating_mul(1_000));
        let session_label = session_from_yahoo_trading_periods(meta, now_sec).to_owned();

        let key = sym.trim().to_ascii_uppercase();
        map.insert(
            key,
            ParsedYahooQuote {
                price,
                bid: None,
                ask: None,
                change_pct,
                volume,
                day_high,
                day_low,
                session_label,
                timestamp_ms: ts_ms,
            },
        );
    }
    map
}

fn parse_yahoo_v7_quotes(payload: &Value) -> BTreeMap<String, ParsedYahooQuote> {
    let mut map = BTreeMap::new();
    let Some(rows) = payload
        .get("quoteResponse")
        .and_then(|q| q.get("result"))
        .and_then(Value::as_array)
    else {
        return map;
    };

    for row in rows {
        let Some(sym) = row.get("symbol").and_then(Value::as_str) else {
            continue;
        };
        let state = row
            .get("marketState")
            .and_then(Value::as_str)
            .unwrap_or("REGULAR");
        let session = yahoo_market_state_to_session(state);

        let reg_price = row
            .get("regularMarketPrice")
            .and_then(json_f64)
            .filter(|p| *p > 0.0);
        let pre_price = row
            .get("preMarketPrice")
            .and_then(json_f64)
            .filter(|p| *p > 0.0);
        let post_price = row
            .get("postMarketPrice")
            .and_then(json_f64)
            .filter(|p| *p > 0.0);

        let Some(price) = (match session {
            "PRE" => pre_price.or(reg_price),
            "AH" => post_price.or(reg_price),
            _ => reg_price,
        }) else {
            continue;
        };

        let change_pct = match session {
            "PRE" => row
                .get("preMarketChangePercent")
                .and_then(json_f64)
                .or_else(|| row.get("regularMarketChangePercent").and_then(json_f64))
                .unwrap_or(0.0),
            "AH" => row
                .get("postMarketChangePercent")
                .and_then(json_f64)
                .or_else(|| row.get("regularMarketChangePercent").and_then(json_f64))
                .unwrap_or(0.0),
            _ => row
                .get("regularMarketChangePercent")
                .and_then(json_f64)
                .unwrap_or(0.0),
        };
        let bid = row.get("bid").and_then(json_f64).filter(|v| *v > 0.0);
        let ask = row.get("ask").and_then(json_f64).filter(|v| *v > 0.0);
        let volume = row
            .get("regularMarketVolume")
            .and_then(json_f64)
            .unwrap_or(0.0)
            .max(0.0);
        let day_high = row
            .get("regularMarketDayHigh")
            .and_then(json_f64)
            .filter(|v| *v > 0.0);
        let day_low = row
            .get("regularMarketDayLow")
            .and_then(json_f64)
            .filter(|v| *v > 0.0);
        let ts_ms = row
            .get("regularMarketTime")
            .and_then(json_i64)
            .map_or_else(now_ms, |s| s.saturating_mul(1_000));

        let key = sym.trim().to_ascii_uppercase();
        map.insert(
            key,
            ParsedYahooQuote {
                price,
                bid,
                ask,
                change_pct,
                volume,
                day_high,
                day_low,
                session_label: session.to_owned(),
                timestamp_ms: ts_ms,
            },
        );
    }
    map
}

fn fetch_yahoo_spark_batch(symbols: &[String]) -> BTreeMap<String, ParsedYahooQuote> {
    let mut out = BTreeMap::new();
    if symbols.is_empty() {
        return out;
    }
    let agent = http_agent(5);
    for chunk in symbols.chunks(18) {
        let joined = chunk.join(",");
        let encoded = percent_encode_query_value(&joined);
        let url = format!(
            "https://query1.finance.yahoo.com/v7/finance/spark?symbols={encoded}&range=1d&interval=5m"
        );
        let payload = get_json_with_agent(&agent, &url, "yahoo spark batch").or_else(|_| {
            let url2 = format!(
                "https://query2.finance.yahoo.com/v7/finance/spark?symbols={encoded}&range=1d&interval=5m"
            );
            get_json_with_agent(&agent, &url2, "yahoo spark batch fallback")
        });
        if let Ok(v) = payload {
            out.extend(parse_yahoo_spark_quotes(&v));
        }
    }
    out
}

/// Fetches the live global cross-asset macro regime snapshot (DXY, US10Y, US30Y, US13W, VIX,
/// Gold, WTI, SPX, BTC Dominance, Total Crypto Market Cap, Fear & Greed Index) with 5-minute TTL.
pub fn fetch_live_macro_snapshot() -> LiveMacroSnapshot {
    let cache = MACRO_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((fetched_at, ref snap)) = *guard
        && fetched_at.elapsed() < MACRO_TTL
    {
        return snap.clone();
    }

    let ts = now_ms();
    let mut yahoo_map: BTreeMap<String, ParsedYahooQuote> = BTreeMap::new();
    let mut cg_global: Option<CoinGeckoGlobalData> = None;
    let mut fng_val: Option<u8> = None;
    let mut fng_lbl: Option<String> = None;
    let mut treasury_date: Option<String> = None;

    std::thread::scope(|scope| {
        let h_yahoo = scope.spawn(|| {
            let syms: Vec<String> = [
                "DX-Y.NYB", "^TNX", "^TYX", "^IRX", "^VIX", "GC=F", "CL=F", "^GSPC",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            fetch_yahoo_spark_batch(&syms)
        });
        let h_cg = scope.spawn(fetch_coingecko_global_cached);
        let h_fng = scope.spawn(fetch_fear_and_greed);
        let h_treasury = scope.spawn(|| {
            let agent = http_agent(4);
            let url = "https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/avg_interest_rates?sort=-record_date&page[size]=5";
            get_json_with_agent(&agent, url, "treasury fiscaldata")
                .ok()
                .and_then(|v| {
                    v.get("data")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(|r| r.get("record_date"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
        });

        if let Ok(m) = h_yahoo.join() {
            yahoo_map = m;
        }
        if let Ok(g) = h_cg.join() {
            cg_global = g;
        }
        if let Ok(f) = h_fng.join()
            && f.live
        {
            fng_val = Some(f.value);
            fng_lbl = Some(f.classification);
        }
        if let Ok(d) = h_treasury.join() {
            treasury_date = d;
        }
    });

    let make_pt = |key: &str, sym: &str, label: &str, unit: &str| -> Option<MacroQuotePoint> {
        let q = yahoo_map.get(key)?;
        Some(MacroQuotePoint {
            symbol: sym.to_owned(),
            label: label.to_owned(),
            value: q.price,
            change_pct: q.change_pct,
            unit: unit.to_owned(),
            live: true,
        })
    };

    let dxy = make_pt("DX-Y.NYB", "INDEX:DXY", "US Dollar Index", "");
    let us10y = make_pt("^TNX", "BOND:US10Y", "US 10Y Yield", "%");
    let us30y = make_pt("^TYX", "BOND:US30Y", "US 30Y Yield", "%");
    let us13w = make_pt("^IRX", "BOND:US13W", "US 13W Yield", "%");
    let vix = make_pt("^VIX", "INDEX:VIX", "CBOE VIX", "");
    let gold = make_pt("GC=F", "COMMODITY:XAUUSD", "Gold", "USD");
    let wti = make_pt("CL=F", "COMMODITY:WTI", "WTI Crude", "USD");
    let spx = make_pt("^GSPC", "INDEX:SPX", "S&P 500", "");

    let live = dxy.is_some()
        || us10y.is_some()
        || vix.is_some()
        || cg_global.is_some()
        || fng_val.is_some();

    let mut sources = Vec::new();
    if !yahoo_map.is_empty() {
        sources.push("Yahoo Finance");
    }
    if cg_global.is_some() {
        sources.push("CoinGecko");
    }
    if fng_val.is_some() {
        sources.push("Alternative.me");
    }
    if treasury_date.is_some() {
        sources.push("US Treasury");
    }

    let snap = LiveMacroSnapshot {
        dxy,
        us10y,
        us30y,
        us13w,
        vix,
        gold,
        wti,
        spx,
        btc_dominance_pct: cg_global.as_ref().and_then(|g| g.btc_dominance_pct),
        eth_dominance_pct: cg_global.as_ref().and_then(|g| g.eth_dominance_pct),
        total_crypto_market_cap_usd: cg_global.as_ref().and_then(|g| g.total_market_cap_usd),
        total_crypto_mcap_change_24h_pct: cg_global.as_ref().and_then(|g| g.mcap_change_24h_pct),
        fear_greed_value: fng_val,
        fear_greed_label: fng_lbl,
        treasury_avg_rate_date: treasury_date,
        source: if sources.is_empty() {
            "Offline".to_owned()
        } else {
            sources.join(" + ")
        },
        live,
        fetched_at_ms: ts,
    };

    if snap.live
        && let Ok(mut guard) = cache.lock()
    {
        *guard = Some((Instant::now(), snap.clone()));
    }
    snap
}

// ============================================================================
// 6. Fast Multi-Market Batch Quote Hydration (Watchlist & Screener)
// ============================================================================

pub(crate) fn parse_fx_rates_json(payload: &Value) -> BTreeMap<String, f64> {
    let mut rates = BTreeMap::new();
    let Some(obj) = payload
        .get("rates")
        .and_then(Value::as_object)
    else {
        return rates;
    };
    rates.insert("USD".to_owned(), 1.0);
    for (ccy, val) in obj {
        if let Some(rate) = json_f64(val)
            && rate > 0.0
        {
            rates.insert(ccy.trim().to_ascii_uppercase(), rate);
        }
    }
    rates
}

fn compute_fx_cross_rate(pair: &str, usd_rates: &BTreeMap<String, f64>) -> Option<f64> {
    let clean: String = pair
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(char::is_ascii_alphabetic)
        .collect();
    if clean.len() != 6 {
        return None;
    }
    let base = clean.get(0..3)?;
    let quote = clean.get(3..6)?;
    let r_base = usd_rates.get(base).copied()?;
    let r_quote = usd_rates.get(quote).copied()?;
    if r_base <= 0.0 || r_quote <= 0.0 {
        return None;
    }
    Some(r_quote / r_base)
}

fn fetch_fx_spot_rates_fallback() -> BTreeMap<String, f64> {
    let agent = http_agent(4);
    if let Ok(v) = get_json_with_agent(&agent, "https://open.er-api.com/v6/latest/USD", "open.er-api fx") {
        let rates = parse_fx_rates_json(&v);
        if !rates.is_empty() {
            return rates;
        }
    }
    if let Ok(v) = get_json_with_agent(
        &agent,
        "https://api.frankfurter.app/latest?from=USD",
        "frankfurter fx",
    ) {
        return parse_fx_rates_json(&v);
    }
    BTreeMap::new()
}

#[derive(Debug, Clone, Copy)]
struct BinanceSpotQuoteRow {
    price: f64,
    bid: Option<f64>,
    ask: Option<f64>,
    change_pct: f64,
    volume_24h: f64,
    day_high: Option<f64>,
    day_low: Option<f64>,
    timestamp_ms: i64,
}

#[derive(Debug, Clone, Copy)]
struct BinancePerpQuoteRow {
    price: f64,
    change_pct: f64,
    volume_24h: f64,
    day_high: Option<f64>,
    day_low: Option<f64>,
    timestamp_ms: i64,
}

fn fetch_crypto_multi_quotes(instruments: &[InstrumentId]) -> Vec<LiveMultiQuote> {
    if instruments.is_empty() {
        return Vec::new();
    }
    let mut spot_syms = Vec::new();
    let mut spot_seen = BTreeSet::new();
    let mut perp_instruments = Vec::new();
    let mut coinbase_instruments = Vec::new();

    for inst in instruments {
        if inst.exchange_part() == Some("COINBASE") {
            coinbase_instruments.push(inst.clone());
        } else if is_binance_perp_instrument(inst) {
            perp_instruments.push(inst.clone());
        }
        // Always include normalized spot symbol in the single Binance Vision batch call so
        // perp/Coinbase instruments still receive live quotes if fapi/Coinbase is blocked.
        let sym = normalize_binance_symbol(inst);
        if spot_seen.insert(sym.clone()) {
            spot_syms.push(sym);
        }
    }

    let mut by_binance_spot: BTreeMap<String, BinanceSpotQuoteRow> = BTreeMap::new();
    let mut by_binance_perp: BTreeMap<String, BinancePerpQuoteRow> = BTreeMap::new();
    let mut coinbase_quotes: Vec<LiveMultiQuote> = Vec::new();

    std::thread::scope(|scope| {
        let h_spot = (!spot_syms.is_empty()).then(|| {
            scope.spawn(|| {
                let agent = http_agent(5);
                let mut map = BTreeMap::new();
                for chunk in spot_syms.chunks(100) {
                    let Ok(arr_json) = serde_json::to_string(chunk) else {
                        continue;
                    };
                    let encoded = percent_encode_query_value(&arr_json);
                    let path = format!("/api/v3/ticker/24hr?symbols={encoded}");
                    if let Ok(Value::Array(rows)) =
                        get_binance_spot_json_with_agent(&agent, &path, "binance multi 24hr")
                    {
                        for row in rows {
                            let Some(sym) = row.get("symbol").and_then(Value::as_str) else {
                                continue;
                            };
                            let Some(price) = row.get("lastPrice").and_then(json_f64).filter(|p| *p > 0.0)
                            else {
                                continue;
                            };
                            let bid = row.get("bidPrice").and_then(json_f64).filter(|v| *v > 0.0);
                            let ask = row.get("askPrice").and_then(json_f64).filter(|v| *v > 0.0);
                            let change_pct = row
                                .get("priceChangePercent")
                                .and_then(json_f64)
                                .unwrap_or(0.0);
                            let volume_24h = row
                                .get("quoteVolume")
                                .and_then(json_f64)
                                .unwrap_or(0.0)
                                .max(0.0);
                            let day_high = row.get("highPrice").and_then(json_f64).filter(|v| *v > 0.0);
                            let day_low = row.get("lowPrice").and_then(json_f64).filter(|v| *v > 0.0);
                            let timestamp_ms = row
                                .get("closeTime")
                                .and_then(json_i64)
                                .unwrap_or_else(now_ms);
                            map.insert(
                                sym.to_ascii_uppercase(),
                                BinanceSpotQuoteRow {
                                    price,
                                    bid,
                                    ask,
                                    change_pct,
                                    volume_24h,
                                    day_high,
                                    day_low,
                                    timestamp_ms,
                                },
                            );
                        }
                    }
                }
                map
            })
        });

        let h_perp = (!perp_instruments.is_empty()).then(|| {
            scope.spawn(|| {
                let agent = http_agent(4);
                let mut map = BTreeMap::new();
                for inst in &perp_instruments {
                    let sym = normalize_binance_symbol(inst);
                    let url = format!("https://fapi.binance.com/fapi/v1/ticker/24hr?symbol={sym}");
                    if let Ok(row) = get_json_with_agent(&agent, &url, "binance fapi 24hr")
                        && let Some(price) =
                            row.get("lastPrice").and_then(json_f64).filter(|p| *p > 0.0)
                    {
                        let change_pct = row
                            .get("priceChangePercent")
                            .and_then(json_f64)
                            .unwrap_or(0.0);
                        let volume_24h = row
                            .get("quoteVolume")
                            .and_then(json_f64)
                            .unwrap_or(0.0)
                            .max(0.0);
                        let day_high = row.get("highPrice").and_then(json_f64).filter(|v| *v > 0.0);
                        let day_low = row.get("lowPrice").and_then(json_f64).filter(|v| *v > 0.0);
                        let timestamp_ms = row
                            .get("closeTime")
                            .and_then(json_i64)
                            .unwrap_or_else(now_ms);
                        map.insert(
                            sym,
                            BinancePerpQuoteRow {
                                price,
                                change_pct,
                                volume_24h,
                                day_high,
                                day_low,
                                timestamp_ms,
                            },
                        );
                    }
                }
                map
            })
        });

        let h_cb = (!coinbase_instruments.is_empty()).then(|| {
            scope.spawn(|| {
                let agent = http_agent(4);
                let mut out = Vec::new();
                for inst in &coinbase_instruments {
                    let prod = normalize_coinbase_product_id(inst);
                    let url = format!("https://api.exchange.coinbase.com/products/{prod}/stats");
                    if let Ok(row) = get_json_with_agent(&agent, &url, "coinbase stats")
                        && let Some(price) = row.get("last").and_then(json_f64).filter(|p| *p > 0.0)
                    {
                        let open = row.get("open").and_then(json_f64).filter(|o| *o > 0.0);
                        let chg = open.map_or(0.0, |o| ((price - o) / o) * 100.0);
                        let base_vol = row.get("volume").and_then(json_f64).unwrap_or(0.0).max(0.0);
                        let high = row.get("high").and_then(json_f64).filter(|v| *v > 0.0);
                        let low = row.get("low").and_then(json_f64).filter(|v| *v > 0.0);
                        out.push(LiveMultiQuote {
                            instrument: inst.clone(),
                            symbol_key: inst.as_str().to_owned(),
                            price,
                            bid: None,
                            ask: None,
                            change_pct: chg,
                            volume_24h: base_vol * price,
                            day_high: high,
                            day_low: low,
                            session_label: "24/7".to_owned(),
                            venue: "coinbase".to_owned(),
                            timestamp_ms: now_ms(),
                            live: true,
                        });
                    }
                }
                out
            })
        });

        if let Some(h) = h_spot
            && let Ok(m) = h.join()
        {
            by_binance_spot = m;
        }
        if let Some(h) = h_perp
            && let Ok(m) = h.join()
        {
            by_binance_perp = m;
        }
        if let Some(h) = h_cb
            && let Ok(v) = h.join()
        {
            coinbase_quotes = v;
        }
    });

    let mut out = Vec::with_capacity(instruments.len());
    let mut covered = BTreeSet::new();
    for q in coinbase_quotes {
        covered.insert(q.symbol_key.clone());
        out.push(q);
    }

    for inst in instruments {
        if covered.contains(inst.as_str()) {
            continue;
        }
        let key = normalize_binance_symbol(inst);
        if is_binance_perp_instrument(inst)
            && let Some(&row) = by_binance_perp.get(&key)
        {
            covered.insert(inst.as_str().to_owned());
            out.push(LiveMultiQuote {
                instrument: inst.clone(),
                symbol_key: inst.as_str().to_owned(),
                price: row.price,
                bid: None,
                ask: None,
                change_pct: row.change_pct,
                volume_24h: row.volume_24h,
                day_high: row.day_high,
                day_low: row.day_low,
                session_label: "24/7".to_owned(),
                venue: "binance-perp".to_owned(),
                timestamp_ms: row.timestamp_ms,
                live: true,
            });
            continue;
        }
        if let Some(&row) = by_binance_spot.get(&key) {
            covered.insert(inst.as_str().to_owned());
            out.push(LiveMultiQuote {
                instrument: inst.clone(),
                symbol_key: inst.as_str().to_owned(),
                price: row.price,
                bid: row.bid,
                ask: row.ask,
                change_pct: row.change_pct,
                volume_24h: row.volume_24h,
                day_high: row.day_high,
                day_low: row.day_low,
                session_label: "24/7".to_owned(),
                venue: "binance".to_owned(),
                timestamp_ms: row.timestamp_ms,
                live: true,
            });
        }
    }

    // OKX spot fallback for any missed crypto instruments
    let missed: Vec<&InstrumentId> = instruments
        .iter()
        .filter(|i| !covered.contains(i.as_str()))
        .collect();
    if !missed.is_empty() {
        let agent = http_agent(4);
        if let Ok(payload) = get_json_with_agent(
            &agent,
            "https://www.okx.com/api/v5/market/tickers?instType=SPOT",
            "okx multi tickers",
        ) && let Some(rows) = payload.get("data").and_then(Value::as_array)
        {
            let mut okx_map: BTreeMap<String, &Value> = BTreeMap::new();
            for row in rows {
                if let Some(id) = row.get("instId").and_then(Value::as_str) {
                    okx_map.insert(id.to_ascii_uppercase(), row);
                }
            }
            for inst in missed {
                let okx_id = normalize_okx_inst_id(inst);
                if let Some(row) = okx_map.get(&okx_id)
                    && let Some(price) = row.get("last").and_then(json_f64).filter(|p| *p > 0.0)
                {
                    let open = row.get("open24h").and_then(json_f64).filter(|o| *o > 0.0);
                    let change_pct = open.map_or(0.0, |o| ((price - o) / o) * 100.0);
                    let bid = row.get("bidPx").and_then(json_f64).filter(|v| *v > 0.0);
                    let ask = row.get("askPx").and_then(json_f64).filter(|v| *v > 0.0);
                    let volume_24h = row
                        .get("volCcy24h")
                        .and_then(json_f64)
                        .unwrap_or(0.0)
                        .max(0.0);
                    let day_high = row.get("high24h").and_then(json_f64).filter(|v| *v > 0.0);
                    let day_low = row.get("low24h").and_then(json_f64).filter(|v| *v > 0.0);
                    let ts = row.get("ts").and_then(json_i64).unwrap_or_else(now_ms);
                    out.push(LiveMultiQuote {
                        instrument: inst.clone(),
                        symbol_key: inst.as_str().to_owned(),
                        price,
                        bid,
                        ask,
                        change_pct,
                        volume_24h,
                        day_high,
                        day_low,
                        session_label: "24/7".to_owned(),
                        venue: "okx".to_owned(),
                        timestamp_ms: ts,
                        live: true,
                    });
                }
            }
        }
    }

    out
}

fn fetch_tradfi_multi_quotes(instruments: &[InstrumentId]) -> Vec<LiveMultiQuote> {
    if instruments.is_empty() {
        return Vec::new();
    }
    let mut yf_syms = Vec::new();
    let mut seen_yf = BTreeSet::new();
    for inst in instruments {
        let yf = normalize_yahoo_symbol(inst);
        if seen_yf.insert(yf.clone()) {
            yf_syms.push(yf);
        }
    }

    // Tier 1: Yahoo v7/finance/quote (with cached cookie+crumb) for bid/ask/pre-post/marketState
    let mut yahoo_map = BTreeMap::new();
    for chunk in yf_syms.chunks(40) {
        let joined = chunk.join(",");
        let encoded = percent_encode_query_value(&joined);
        let url = format!("https://query1.finance.yahoo.com/v7/finance/quote?symbols={encoded}");
        if let Ok(v) = get_yahoo_authed_json(&url, "yahoo v7 batch quote") {
            yahoo_map.extend(parse_yahoo_v7_quotes(&v));
        }
    }

    // Tier 2: Yahoo v7/finance/spark (keyless, zero crumb needed!) for any missed tickers
    let missing_yf: Vec<String> = yf_syms
        .iter()
        .filter(|sym| !yahoo_map.contains_key(&sym.to_ascii_uppercase()))
        .cloned()
        .collect();
    if !missing_yf.is_empty() {
        let spark_map = fetch_yahoo_spark_batch(&missing_yf);
        for (k, v) in spark_map {
            yahoo_map.entry(k).or_insert(v);
        }
    }

    let mut out = Vec::with_capacity(instruments.len());
    let mut missed_fx = Vec::new();

    for inst in instruments {
        let yf_key = normalize_yahoo_symbol(inst).to_ascii_uppercase();
        if let Some(q) = yahoo_map.get(&yf_key) {
            out.push(LiveMultiQuote {
                instrument: inst.clone(),
                symbol_key: inst.as_str().to_owned(),
                price: q.price,
                bid: q.bid,
                ask: q.ask,
                change_pct: q.change_pct,
                volume_24h: q.volume,
                day_high: q.day_high,
                day_low: q.day_low,
                session_label: q.session_label.clone(),
                venue: "yahoo".to_owned(),
                timestamp_ms: q.timestamp_ms,
                live: true,
            });
        } else if classify_instrument_asset_class(inst) == "Forex" {
            missed_fx.push(inst.clone());
        }
    }

    // Tier 3: Open ER-API / Frankfurter fallback for any missed FX pairs
    if !missed_fx.is_empty() {
        let fx_rates = fetch_fx_spot_rates_fallback();
        let ts = now_ms();
        for inst in missed_fx {
            if let Some(rate) = compute_fx_cross_rate(inst.symbol_part(), &fx_rates) {
                out.push(LiveMultiQuote {
                    instrument: inst.clone(),
                    symbol_key: inst.as_str().to_owned(),
                    price: rate,
                    bid: None,
                    ask: None,
                    change_pct: 0.0,
                    volume_24h: 0.0,
                    day_high: None,
                    day_low: None,
                    session_label: "24/5".to_owned(),
                    venue: "fx-spot".to_owned(),
                    timestamp_ms: ts,
                    live: true,
                });
            }
        }
    }

    out
}

/// Fast batch hydration for Watchlist & Screener across Crypto (Binance/Coinbase/OKX batch) and
/// TradFi/FX/Commodities/Indices/Bonds (Yahoo v7 quote + spark + FX spot fallback) so every symbol
/// starts 100% live immediately and newly added tickers NEVER freeze at `100.0`.
pub fn fetch_live_multi_market_quotes(instruments: &[InstrumentId]) -> Vec<LiveMultiQuote> {
    if instruments.is_empty() {
        return Vec::new();
    }

    let mut crypto_list = Vec::new();
    let mut tradfi_list = Vec::new();
    for inst in instruments {
        if is_crypto_instrument(inst) {
            crypto_list.push(inst.clone());
        } else {
            tradfi_list.push(inst.clone());
        }
    }

    let mut crypto_quotes = Vec::new();
    let mut tradfi_quotes = Vec::new();

    std::thread::scope(|scope| {
        let h_crypto = scope.spawn(|| fetch_crypto_multi_quotes(&crypto_list));
        let h_tradfi = scope.spawn(|| fetch_tradfi_multi_quotes(&tradfi_list));

        if let Ok(v) = h_crypto.join() {
            crypto_quotes = v;
        }
        if let Ok(v) = h_tradfi.join() {
            tradfi_quotes = v;
        }
    });

    let mut combined = Vec::with_capacity(crypto_quotes.len() + tradfi_quotes.len());
    combined.extend(crypto_quotes);
    combined.extend(tradfi_quotes);
    combined
}

// ============================================================================
// 7. Safe Public WebFetch & Live WebSearch Helpers for AI Research Agents
// ============================================================================

#[derive(Debug, Clone)]
struct ParsedPublicHttpUrl {
    scheme: String,
    host: String,
    port: u16,
    canonical: String,
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    // 0.0.0.0/8 (unspecified / "this network")
    if a == 0 {
        return true;
    }
    // 10.0.0.0/8 (RFC 1918 private)
    if a == 10 {
        return true;
    }
    // 100.64.0.0/10 (CGNAT shared address space)
    if a == 100 && (64..=127).contains(&b) {
        return true;
    }
    // 127.0.0.0/8 (loopback)
    if a == 127 {
        return true;
    }
    // 169.254.0.0/16 (link-local & cloud metadata 169.254.169.254)
    if a == 169 && b == 254 {
        return true;
    }
    // 172.16.0.0/12 (RFC 1918 private)
    if a == 172 && (16..=31).contains(&b) {
        return true;
    }
    // 192.0.0.0/24, 192.0.2.0/24, 192.168.0.0/16
    if a == 192 && (b == 168 || (b == 0 && (c == 0 || c == 2))) {
        return true;
    }
    // 198.18.0.0/15 (benchmarking) & 198.51.100.0/24 (TEST-NET-2)
    if a == 198 && ((18..=19).contains(&b) || (b == 51 && c == 100)) {
        return true;
    }
    // 203.0.113.0/24 (TEST-NET-3)
    if a == 203 && b == 0 && c == 113 {
        return true;
    }
    // 224.0.0.0/4 multicast & 240.0.0.0/4 reserved / broadcast
    a >= 224
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    let segs = ip.segments();
    let s0 = segs.first().copied().unwrap_or(0);
    // fc00::/7 (unique local)
    if (s0 & 0xfe00) == 0xfc00 {
        return true;
    }
    // fe80::/10 (link-local)
    if (s0 & 0xffc0) == 0xfe80 {
        return true;
    }
    // fec0::/10 (deprecated site-local)
    (s0 & 0xffc0) == 0xfec0
}

pub(crate) fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

fn is_blocked_hostname(host: &str) -> bool {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
        || lower == "metadata"
        || lower == "metadata.google.internal"
    {
        return true;
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        return is_blocked_ip(ip);
    }
    false
}

fn parse_and_validate_http_url_syntax(raw_url: &str) -> Result<ParsedPublicHttpUrl, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_owned());
    }
    if trimmed.len() > 2_048 {
        return Err("URL exceeds maximum length of 2048 characters".to_owned());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains illegal whitespace or control characters".to_owned());
    }

    let (scheme_raw, after_scheme) = trimmed
        .split_once("://")
        .ok_or_else(|| "URL must start with http:// or https://".to_owned())?;
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "blocked URL scheme '{scheme}': only http:// and https:// are permitted"
        ));
    }

    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = after_scheme
        .get(..authority_end)
        .ok_or_else(|| "invalid URL authority".to_owned())?;
    if authority.is_empty() {
        return Err("URL is missing a hostname".to_owned());
    }
    if authority.contains('@') {
        return Err("URLs with embedded credentials (userinfo@) are blocked".to_owned());
    }

    let default_port: u16 = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (v6_host, after_bracket) = rest
            .split_once(']')
            .ok_or_else(|| "malformed IPv6 host in URL".to_owned())?;
        let port = if let Some(p_str) = after_bracket.strip_prefix(':') {
            p_str
                .parse::<u16>()
                .map_err(|_| format!("invalid port in URL: {p_str}"))?
        } else if after_bracket.is_empty() {
            default_port
        } else {
            return Err("malformed IPv6 authority in URL".to_owned());
        };
        (v6_host.to_owned(), port)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let port = p_str
            .parse::<u16>()
            .map_err(|_| format!("invalid port in URL: {p_str}"))?;
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), default_port)
    };

    if is_blocked_hostname(&host) {
        return Err(format!(
            "blocked host '{host}': private, loopback, link-local, or local network targets are forbidden"
        ));
    }

    Ok(ParsedPublicHttpUrl {
        scheme,
        host,
        port,
        canonical: trimmed.to_owned(),
    })
}

fn validate_public_http_url_with_dns(raw_url: &str) -> Result<ParsedPublicHttpUrl, String> {
    let parsed = parse_and_validate_http_url_syntax(raw_url)?;
    let addrs = (parsed.host.as_str(), parsed.port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for '{}': {e}", parsed.host))?;
    let mut resolved_any = false;
    for sock_addr in addrs {
        resolved_any = true;
        if is_blocked_ip(sock_addr.ip()) {
            return Err(format!(
                "blocked resolved IP {} for host '{}': private, loopback, or link-local address",
                sock_addr.ip(),
                parsed.host
            ));
        }
    }
    if !resolved_any {
        return Err(format!("DNS returned no addresses for '{}'", parsed.host));
    }
    Ok(parsed)
}

fn resolve_redirect_url(current: &ParsedPublicHttpUrl, location: &str) -> Result<String, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("empty redirect Location header".to_owned());
    }
    let lower = loc.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(loc.to_owned());
    }
    if loc.starts_with("//") {
        return Ok(format!("{}:{loc}", current.scheme));
    }
    let host_fmt = if current.host.contains(':') {
        format!("[{}]", current.host)
    } else {
        current.host.clone()
    };
    let port_suffix = match (current.scheme.as_str(), current.port) {
        ("http", 80) | ("https", 443) => String::new(),
        (_, p) => format!(":{p}"),
    };
    if loc.starts_with('/') {
        Ok(format!("{}://{host_fmt}{port_suffix}{loc}", current.scheme))
    } else {
        Ok(format!("{}://{host_fmt}{port_suffix}/{loc}", current.scheme))
    }
}

fn decode_html_numeric_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = input;
    while let Some((before, after)) = cursor.split_once("&#") {
        out.push_str(before);
        if let Some((code_part, rest)) = after.split_once(';')
            && !code_part.is_empty()
            && code_part.len() <= 8
        {
            let parsed = if let Some(hex) = code_part
                .strip_prefix('x')
                .or_else(|| code_part.strip_prefix('X'))
            {
                u32::from_str_radix(hex, 16).ok()
            } else {
                code_part.parse::<u32>().ok()
            };
            if let Some(ch) = parsed.and_then(char::from_u32) {
                out.push(ch);
                cursor = rest;
                continue;
            }
        }
        out.push_str("&#");
        cursor = after;
    }
    out.push_str(cursor);
    out
}

fn decode_html_entities(input: &str) -> String {
    let named = decode_xml_entities(input)
        .replace("&nbsp;", " ")
        .replace("&mdash;", " - ")
        .replace("&ndash;", "-")
        .replace("&rsquo;", "'")
        .replace("&lsquo;", "'")
        .replace("&rdquo;", "\"")
        .replace("&ldquo;", "\"")
        .replace("&hellip;", "...");
    decode_html_numeric_entities(&named)
}

fn strip_html_comments(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut cursor = html;
    while let Some((before, after)) = cursor.split_once("<!--") {
        out.push_str(before);
        if let Some((_, rest)) = after.split_once("-->") {
            cursor = rest;
        } else {
            return out;
        }
    }
    out.push_str(cursor);
    out
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start_idx = lower.find("<title")?;
    let after_open = html.get(start_idx..)?;
    let gt_rel = after_open.find('>')?;
    let body_start = after_open.get(gt_rel.saturating_add(1)..)?;
    let lower_body = body_start.to_ascii_lowercase();
    let end_rel = lower_body.find("</title>")?;
    let raw_title = body_start.get(..end_rel)?;
    let decoded = decode_html_entities(raw_title);
    let collapsed: String = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn strip_html_tag_block(html: &str, tag: &str) -> String {
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut cursor = html;

    loop {
        let lower = cursor.to_ascii_lowercase();
        let Some(open_pos) = lower.find(&open_pat) else {
            out.push_str(cursor);
            break;
        };
        let after_pat_idx = open_pos.saturating_add(open_pat.len());
        let next_ch = cursor
            .get(after_pat_idx..)
            .and_then(|s| s.chars().next());
        let valid_boundary = next_ch.is_some_and(|c| matches!(c, '>' | ' ' | '\t' | '\n' | '\r' | '/'));
        if !valid_boundary {
            if let Some(prefix) = cursor.get(..after_pat_idx) {
                out.push_str(prefix);
            }
            if let Some(rest) = cursor.get(after_pat_idx..) {
                cursor = rest;
                continue;
            }
            break;
        }

        if let Some(before) = cursor.get(..open_pos) {
            out.push_str(before);
        }
        let Some(from_open) = cursor.get(open_pos..) else {
            break;
        };
        let lower_from_open = from_open.to_ascii_lowercase();
        if let Some(close_rel) = lower_from_open.find(&close_pat) {
            let resume = close_rel.saturating_add(close_pat.len());
            if let Some(rest) = from_open.get(resume..) {
                cursor = rest;
                continue;
            }
            break;
        }
        // Unclosed skip block: drop remainder cleanly
        break;
    }
    out
}

fn is_block_break_tag(tag_name: &str) -> bool {
    matches!(
        tag_name,
        "p" | "div"
            | "br"
            | "hr"
            | "li"
            | "tr"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "article"
            | "section"
            | "header"
            | "footer"
            | "main"
            | "blockquote"
            | "pre"
            | "dd"
            | "dt"
    )
}

fn normalize_extracted_whitespace(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut blank_streak = 0_u8;
    for line in raw.lines() {
        let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            if !lines.is_empty() && blank_streak < 1 {
                lines.push(String::new());
                blank_streak = blank_streak.saturating_add(1);
            }
        } else {
            lines.push(collapsed);
            blank_streak = 0;
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// Extracts `(Option<title>, readable_text)` from raw HTML by stripping `<script>`, `<style>`,
/// `<noscript>`, `<svg>`, and HTML comments, preserving paragraph/heading breaks, and decoding
/// HTML entities without external crates.
pub fn extract_readable_text_from_html(html: &str) -> (Option<String>, String) {
    let without_comments = strip_html_comments(html);
    let title = extract_html_title(&without_comments);

    let mut stripped = without_comments;
    for skip_tag in ["script", "style", "noscript", "svg", "title"] {
        stripped = strip_html_tag_block(&stripped, skip_tag);
    }

    let mut raw_text = String::with_capacity(stripped.len() / 2);
    let mut chars = stripped.chars();

    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag_buf = String::new();
            for tc in chars.by_ref() {
                if tc == '>' {
                    break;
                }
                if tag_buf.len() < 128 {
                    tag_buf.push(tc);
                }
            }
            let trimmed_tag = tag_buf.trim();
            let name_part = trimmed_tag
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();

            if is_block_break_tag(&name_part) {
                raw_text.push('\n');
            } else if !raw_text.ends_with(|c: char| c.is_whitespace()) {
                raw_text.push(' ');
            }
        } else {
            raw_text.push(ch);
        }
    }

    let decoded = decode_html_entities(&raw_text);
    let cleaned = normalize_extracted_whitespace(&decoded);
    (title, cleaned)
}

fn truncate_chars_safe(input: &str, max_chars: usize) -> (String, bool) {
    let mut out = String::new();
    let mut count = 0_usize;
    let mut truncated = false;
    for ch in input.chars() {
        if count >= max_chars {
            truncated = true;
            break;
        }
        out.push(ch);
        count = count.saturating_add(1);
    }
    (out, truncated)
}

/// Fetches a public `http://` or `https://` URL with strict SSRF protection (blocking loopback,
/// private, link-local, metadata, and local hostnames/IPs before connecting AND on every redirect),
/// bounded 10s timeout + 512 KiB read cap, and clean HTML-to-readable-text extraction.
pub fn web_fetch_url(url: &str, max_chars: usize) -> Result<WebFetchResult, String> {
    let effective_max_chars = if max_chars == 0 {
        WEB_FETCH_DEFAULT_MAX_CHARS
    } else {
        max_chars.clamp(128, WEB_FETCH_HARD_MAX_CHARS)
    };

    let dur = Duration::from_secs(10);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(dur)
        .timeout_read(dur)
        .redirects(0)
        .user_agent(WEB_FETCH_USER_AGENT)
        .build();

    let mut current = validate_public_http_url_with_dns(url)?;
    let mut redirects_followed = 0_usize;

    let response = loop {
        let call_res = agent
            .get(&current.canonical)
            .set(
                "Accept",
                "text/html,application/xhtml+xml,application/json,text/plain,text/markdown,*/*;q=0.8",
            )
            .call();

        let resp = match call_res {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => {
                return Err(format!("HTTP request failed for {}: {e}", current.canonical));
            }
        };

        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if redirects_followed >= WEB_FETCH_MAX_REDIRECTS {
                return Err(format!(
                    "too many redirects (>{WEB_FETCH_MAX_REDIRECTS}) fetching {url}"
                ));
            }
            let loc = resp
                .header("Location")
                .ok_or_else(|| format!("HTTP {status} redirect missing Location header"))?;
            let next_url = resolve_redirect_url(&current, loc)?;
            current = validate_public_http_url_with_dns(&next_url)?;
            redirects_followed = redirects_followed.saturating_add(1);
            continue;
        }

        break resp;
    };

    let status = response.status();
    let content_type = response
        .header("Content-Type")
        .unwrap_or("text/plain")
        .to_owned();
    let final_url = current.canonical.clone();

    let mut raw_bytes = Vec::new();
    let mut limited = response.into_reader().take(WEB_FETCH_MAX_BYTES + 1);
    limited
        .read_to_end(&mut raw_bytes)
        .map_err(|e| format!("failed reading body from {final_url}: {e}"))?;

    let byte_truncated = (raw_bytes.len() as u64) > WEB_FETCH_MAX_BYTES;
    if byte_truncated {
        raw_bytes.truncate(WEB_FETCH_MAX_BYTES as usize);
    }

    let raw_body = String::from_utf8_lossy(&raw_bytes);
    let ct_lower = content_type.to_ascii_lowercase();
    let looks_html = ct_lower.contains("text/html")
        || ct_lower.contains("application/xhtml")
        || raw_body.trim_start().starts_with("<!DOCTYPE html")
        || raw_body.trim_start().starts_with("<!doctype html")
        || raw_body.trim_start().starts_with("<html");

    let (title, extracted) = if looks_html {
        extract_readable_text_from_html(&raw_body)
    } else {
        (None, raw_body.trim().to_owned())
    };

    let (text_excerpt, char_truncated) = truncate_chars_safe(&extracted, effective_max_chars);

    Ok(WebFetchResult {
        url: url.trim().to_owned(),
        final_url,
        status,
        content_type,
        title,
        text_excerpt,
        truncated: byte_truncated || char_truncated,
        fetched_at_ms: now_ms(),
    })
}

fn percent_decode_url(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0_usize;
    let hex_val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    while i < bytes.len() {
        let Some(&b) = bytes.get(i) else {
            break;
        };
        if b == b'%'
            && let Some(&h1) = bytes.get(i + 1)
            && let Some(&h2) = bytes.get(i + 2)
            && let Some(hi) = hex_val(h1)
            && let Some(lo) = hex_val(h2)
        {
            out.push((hi << 4) | lo);
            i = i.saturating_add(3);
            continue;
        }
        if b == b'+' {
            out.push(b' ');
        } else {
            out.push(b);
        }
        i = i.saturating_add(1);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn unwrap_redirect_param(raw_url: &str, param_key: &str) -> String {
    let decoded_entities = decode_html_entities(raw_url);
    let needle = format!("{param_key}=");
    if let Some((_, after)) = decoded_entities.split_once(&needle) {
        let encoded_val = after.split('&').next().unwrap_or(after);
        let decoded = percent_decode_url(encoded_val);
        if decoded.starts_with("http://") || decoded.starts_with("https://") {
            return decoded;
        }
    }
    if decoded_entities.starts_with("//") {
        return format!("https:{decoded_entities}");
    }
    decoded_entities
}

pub(crate) fn parse_duckduckgo_html_results(html: &str, limit: usize) -> Vec<WebSearchHit> {
    let mut out = Vec::new();
    let mut cursor = html;

    while let Some((_, after_class)) = cursor.split_once("class=\"result__a\"") {
        let Some((_, after_href)) = after_class.split_once("href=\"") else {
            break;
        };
        let Some((raw_href, after_url)) = after_href.split_once('"') else {
            break;
        };
        let Some((_, after_gt)) = after_url.split_once('>') else {
            break;
        };
        let Some((raw_title_html, rest)) = after_gt.split_once("</a>") else {
            break;
        };
        cursor = rest;

        let url = unwrap_redirect_param(raw_href, "uddg");
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let (_, title) = extract_readable_text_from_html(raw_title_html);
        if title.is_empty() {
            continue;
        }

        // Extract optional snippet before the next result__a block
        let next_chunk = rest.split("class=\"result__a\"").next().unwrap_or("");
        let snippet = if let Some((_, after_snip)) = next_chunk.split_once("class=\"result__snippet\"")
            && let Some((_, snip_gt)) = after_snip.split_once('>')
            && let Some((snip_html, _)) = snip_gt
                .split_once("</a>")
                .or_else(|| snip_gt.split_once("</div>"))
        {
            extract_readable_text_from_html(snip_html).1
        } else {
            String::new()
        };

        out.push(WebSearchHit {
            title,
            url,
            snippet,
            source: "DuckDuckGo".to_owned(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

pub(crate) fn parse_bing_news_rss_hits(xml: &str, limit: usize) -> Vec<WebSearchHit> {
    let mut out = Vec::new();
    let mut cursor = xml;
    while let Some((_, after_item)) = cursor.split_once("<item") {
        let Some((_, item_start)) = after_item.split_once('>') else {
            break;
        };
        let Some((body, rest)) = item_start.split_once("</item>") else {
            break;
        };
        cursor = rest;

        let Some(raw_title) = extract_xml_tag_value(body, "title") else {
            continue;
        };
        let title = decode_html_entities(strip_cdata(raw_title)).trim().to_owned();
        if title.is_empty() {
            continue;
        }
        let raw_link = extract_xml_tag_value(body, "link")
            .map(|s| strip_cdata(s).trim())
            .unwrap_or("");
        let url = unwrap_redirect_param(raw_link, "url");
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let snippet = extract_xml_tag_value(body, "description")
            .map(|s| extract_readable_text_from_html(strip_cdata(s)).1)
            .unwrap_or_default();
        let source = extract_xml_tag_value(body, "News:Source")
            .map(|s| decode_html_entities(strip_cdata(s)).trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Bing News".to_owned());

        out.push(WebSearchHit {
            title,
            url,
            snippet,
            source,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Performs live keyless web & market-news search across DuckDuckGo HTML, Yahoo Finance Search
/// News, Bing News RSS, and Google News RSS fallback, returning clean deduplicated [`WebSearchHit`]s.
pub fn web_search_live(query: &str, limit: usize) -> Result<Vec<WebSearchHit>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err("search query cannot be empty".to_owned());
    }
    let clamped_limit = limit.clamp(1, 20);
    let encoded = percent_encode_query_value(trimmed);

    let mut ddg_hits = Vec::new();
    let mut yahoo_hits = Vec::new();
    let mut bing_hits = Vec::new();

    std::thread::scope(|scope| {
        let h_ddg = scope.spawn(|| {
            let agent = browser_agent(6);
            let url = format!("https://html.duckduckgo.com/html/?q={encoded}");
            get_text_with_agent(&agent, &url, "duckduckgo html")
                .map(|html| parse_duckduckgo_html_results(&html, clamped_limit))
                .unwrap_or_default()
        });
        let h_yahoo = scope.spawn(|| {
            let agent = http_agent(5);
            let url = format!(
                "https://query1.finance.yahoo.com/v1/finance/search?q={encoded}&quotesCount=1&newsCount={clamped_limit}"
            );
            get_json_with_agent(&agent, &url, "yahoo web search news")
                .map(|payload| {
                    parse_yahoo_search_live_news(&payload, "Markets", now_ms() / 1_000)
                        .into_iter()
                        .filter(|n| !n.url.is_empty())
                        .map(|n| WebSearchHit {
                            title: n.title,
                            url: n.url,
                            snippet: format!("{} ({})", n.source, n.published_ago),
                            source: n.source,
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        });
        let h_bing = scope.spawn(|| {
            let agent = http_agent(5);
            let url = format!("https://www.bing.com/news/search?q={encoded}&format=rss");
            get_text_with_agent(&agent, &url, "bing news rss")
                .map(|xml| parse_bing_news_rss_hits(&xml, clamped_limit))
                .unwrap_or_default()
        });

        if let Ok(v) = h_ddg.join() {
            ddg_hits = v;
        }
        if let Ok(v) = h_yahoo.join() {
            yahoo_hits = v;
        }
        if let Ok(v) = h_bing.join() {
            bing_hits = v;
        }
    });

    let mut merged = Vec::with_capacity(clamped_limit);
    let mut seen_urls = BTreeSet::new();
    let mut seen_titles = BTreeSet::new();
    for hit in ddg_hits
        .into_iter()
        .chain(yahoo_hits)
        .chain(bing_hits)
    {
        let norm_title: String = hit
            .title
            .to_lowercase()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        if hit.url.is_empty() || norm_title.is_empty() {
            continue;
        }
        if seen_urls.insert(hit.url.clone()) && seen_titles.insert(norm_title) {
            merged.push(hit);
            if merged.len() >= clamped_limit {
                break;
            }
        }
    }

    // Google News RSS fallback if all primary engines returned 0 hits
    if merged.is_empty() {
        let agent = http_agent(5);
        let url = format!(
            "https://news.google.com/rss/search?q={encoded}&hl=en-US&gl=US&ceid=US:en"
        );
        if let Ok(xml) = get_text_with_agent(&agent, &url, "google news rss") {
            let now_secs = now_ms() / 1_000;
            for item in parse_rss_news_xml(&xml, "Google News", "News", &[], now_secs)
                .into_iter()
                .take(clamped_limit)
            {
                if !item.url.is_empty() {
                    merged.push(WebSearchHit {
                        title: item.title,
                        url: item.url,
                        snippet: format!("Google News ({})", item.published_ago),
                        source: "Google News".to_owned(),
                    });
                }
            }
        }
    }

    Ok(merged)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_all_seven_asset_classes_cleanly() {
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("BINANCE:BTCUSDT").unwrap()),
            "Crypto"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("BINANCE_PERP:ETHUSDT.P").unwrap()),
            "Crypto"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("NASDAQ:NVDA").unwrap()),
            "Stocks"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("NYSE:SPY").unwrap()),
            "ETFs"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("INDEX:SPX").unwrap()),
            "Indices"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("INDEX:DXY").unwrap()),
            "Indices"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("FX:EURUSD").unwrap()),
            "Forex"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("FX:USDIDR").unwrap()),
            "Forex"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("COMMODITY:XAUUSD").unwrap()),
            "Commodities"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("COMMODITY:COPPER").unwrap()),
            "Commodities"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("BOND:US10Y").unwrap()),
            "Bonds"
        );
        assert_eq!(
            classify_instrument_asset_class(&InstrumentId::new("BOND:US13W").unwrap()),
            "Bonds"
        );
    }

    #[test]
    fn parses_coinbase_and_bybit_crypto_catalogs_and_matches_queries() {
        let cb_payload = json!([
            { "id": "BTC-USD", "base_currency": "BTC", "quote_currency": "USD", "status": "online", "trading_disabled": false },
            { "id": "SOL-USDT", "base_currency": "SOL", "quote_currency": "USDT", "status": "online", "trading_disabled": false },
            { "id": "DEAD-USD", "base_currency": "DEAD", "quote_currency": "USD", "status": "delisted", "trading_disabled": true }
        ]);
        let cb = parse_coinbase_products_json(&cb_payload);
        assert_eq!(cb.len(), 2);
        assert_eq!(cb.first().unwrap().ticker, "BTCUSD");
        assert_eq!(cb.get(1).unwrap().ticker, "SOLUSDT");

        let bybit_payload = json!({
            "retCode": 0,
            "result": {
                "list": [
                    { "symbol": "SUIUSDT", "lastPrice": "3.42" },
                    { "symbol": "SOLUSDT", "lastPrice": "182.5" }
                ]
            }
        });
        let bybit = parse_bybit_tickers_catalog_json(&bybit_payload);
        assert_eq!(bybit.len(), 2);

        let mut all = cb;
        all.extend(bybit);
        let matches = match_crypto_catalog(&all, "SOL", 10);
        assert_eq!(matches.len(), 2);
        assert_eq!(matches.first().unwrap().instrument.as_str(), "COINBASE:SOLUSDT");
        assert_eq!(matches.get(1).unwrap().instrument.as_str(), "BYBIT:SOLUSDT");
        assert!(matches.get(1).unwrap().price.is_some());
    }

    #[test]
    fn parses_yahoo_live_symbol_matches_across_all_asset_classes() {
        let payload = json!({
            "quotes": [
                { "symbol": "PLTR", "longname": "Palantir Technologies Inc.", "exchDisp": "NASDAQ", "quoteType": "EQUITY", "sectorDisp": "Technology" },
                { "symbol": "BBRI.JK", "longname": "PT Bank Rakyat Indonesia", "exchDisp": "JKT", "quoteType": "EQUITY" },
                { "symbol": "7203.T", "longname": "Toyota Motor Corporation", "exchDisp": "JPX", "quoteType": "EQUITY" },
                { "symbol": "^GSPC", "shortname": "S&P 500", "quoteType": "INDEX" },
                { "symbol": "^TNX", "shortname": "10-Year Yield", "quoteType": "INDEX" },
                { "symbol": "EURJPY=X", "shortname": "EUR/JPY", "quoteType": "CURRENCY" },
                { "symbol": "HG=F", "shortname": "Copper Futures", "quoteType": "FUTURE" }
            ]
        });
        let results = parse_yahoo_live_symbol_matches(&payload);
        assert_eq!(results.len(), 7);
        assert_eq!(results.first().unwrap().instrument.as_str(), "NASDAQ:PLTR");
        assert_eq!(results.first().unwrap().sector.as_deref(), Some("Technology"));
        assert_eq!(results.get(1).unwrap().instrument.as_str(), "IDX:BBRI.JK");
        assert_eq!(results.get(2).unwrap().instrument.as_str(), "TSE:7203.T");
        assert_eq!(results.get(3).unwrap().instrument.as_str(), "INDEX:SPX");
        assert_eq!(results.get(3).unwrap().asset_class, "Indices");
        assert_eq!(results.get(4).unwrap().instrument.as_str(), "BOND:US10Y");
        assert_eq!(results.get(4).unwrap().asset_class, "Bonds");
        assert_eq!(results.get(5).unwrap().instrument.as_str(), "FX:EURJPY");
        assert_eq!(results.get(5).unwrap().asset_class, "Forex");
        assert_eq!(results.get(6).unwrap().instrument.as_str(), "COMMODITY:COPPER");
        assert_eq!(results.get(6).unwrap().asset_class, "Commodities");
    }

    #[test]
    fn parses_rss_xml_with_cdata_entities_and_rfc2822_dates() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0"><channel>
          <item>
            <title><![CDATA[Bitcoin surges &amp; breaks resistance as ETF inflows rally]]></title>
            <link>https://www.coindesk.com/markets/btc-surges</link>
            <guid isPermaLink="false">cd-101</guid>
            <pubDate>Sat, 19 Dec 2026 13:00:00 +0000</pubDate>
          </item>
          <item>
            <title>Tech stocks slump on tariff warning &amp; rate fears</title>
            <link><![CDATA[https://example.com/news/2]]></link>
            <pubDate>Fri, 18 Dec 2026 22:00:00 +0000</pubDate>
          </item>
        </channel></rss>"#;

        let now_secs = parse_rfc2822_timestamp_ms("Sat, 19 Dec 2026 13:30:00 +0000").unwrap() / 1_000;
        let items = parse_rss_news_xml(xml, "CoinDesk", "Crypto", &["BTC".to_owned()], now_secs);
        assert_eq!(items.len(), 2);

        let first = items.first().unwrap();
        assert_eq!(first.id, "cd-101");
        assert_eq!(first.title, "Bitcoin surges & breaks resistance as ETF inflows rally");
        assert_eq!(first.url, "https://www.coindesk.com/markets/btc-surges");
        assert_eq!(first.published_ago, "30m ago");
        assert_eq!(first.sentiment, "Bullish");
        assert!(first.live);

        let second = items.get(1).unwrap();
        assert_eq!(second.title, "Tech stocks slump on tariff warning & rate fears");
        assert_eq!(second.url, "https://example.com/news/2");
        assert_eq!(second.sentiment, "Bearish");
        assert_eq!(second.published_ago, "15h ago");
    }

    #[test]
    fn parses_cryptocompare_and_deduplicates_news() {
        let now_secs = 1_797_687_000_i64;
        let cc_json = json!({
            "Data": [
                {
                    "id": "555",
                    "title": "Ethereum surges to breakout high",
                    "url": "https://example.com/eth",
                    "source_info": { "name": "Decrypt" },
                    "published_on": now_secs - 120,
                    "categories": "ETH|Market"
                }
            ]
        });
        let mut items = parse_cryptocompare_news_json(&cc_json, now_secs);
        // Add duplicate title with older timestamp
        items.push(LiveNewsItem {
            id: "dup".to_owned(),
            title: "Ethereum surges to breakout high!".to_owned(),
            source: "Other".to_owned(),
            url: "https://other.example.com/eth".to_owned(),
            published_at_ms: (now_secs - 600) * 1_000,
            published_ago: "10m ago".to_owned(),
            sentiment: "Bullish".to_owned(),
            category: "Crypto".to_owned(),
            symbols: vec![],
            live: true,
        });
        let deduped = deduplicate_and_sort_news(items, 10);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped.first().unwrap().source, "Decrypt");
        assert_eq!(deduped.first().unwrap().published_ago, "2m ago");
    }

    #[test]
    fn parses_economic_calendar_with_rfc3339_offsets() {
        let payload = json!([
            {
                "title": "FOMC Statement",
                "country": "USD",
                "date": "2026-12-16T14:00:00-05:00",
                "impact": "High",
                "forecast": "4.25%",
                "previous": "4.50%"
            },
            {
                "title": "CPI m/m",
                "country": "CAD",
                "date": "2026-12-14T08:30:00-05:00",
                "impact": "High",
                "forecast": "-0.4%",
                "previous": "0.2%",
                "actual": "-0.3%"
            }
        ]);
        let events = parse_economic_calendar_json(&payload);
        assert_eq!(events.len(), 2);
        // Sorted chronologically: Dec 14 before Dec 16
        let first = events.first().unwrap();
        assert_eq!(first.title, "CPI m/m");
        assert_eq!(first.country, "CAD");
        assert_eq!(first.impact, "High");
        assert_eq!(first.date_display, "2026-12-14 13:30 UTC");
        assert_eq!(first.actual.as_deref(), Some("-0.3%"));
        assert!(first.live);

        let second = events.get(1).unwrap();
        assert_eq!(second.title, "FOMC Statement");
        assert_eq!(second.date_display, "2026-12-16 19:00 UTC");
        assert!(second.actual.is_none());
    }

    #[test]
    fn parses_yahoo_fundamentals_spark_v7_and_fx_rates() {
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        let summary_json = json!({
            "quoteSummary": {
                "result": [{
                    "price": {
                        "longName": "NVIDIA Corporation",
                        "currency": "USD",
                        "regularMarketPrice": { "raw": 141.22 },
                        "regularMarketChangePercent": { "raw": 0.02504 },
                        "marketCap": { "raw": 3389279961088.0 },
                        "regularMarketVolume": { "raw": 375444553.0 }
                    },
                    "summaryDetail": {
                        "trailingPE": { "raw": 14.80 },
                        "forwardPE": { "raw": 8.50 },
                        "dividendYield": { "raw": 0.0073 },
                        "beta": { "raw": 2.318 },
                        "fiftyTwoWeekHigh": { "raw": 243.37 },
                        "fiftyTwoWeekLow": { "raw": 118.25 },
                        "dayHigh": { "raw": 141.715 },
                        "dayLow": { "raw": 134.57 },
                        "averageVolume": { "raw": 224278453.0 }
                    },
                    "defaultKeyStatistics": {
                        "trailingEps": { "raw": 9.54 }
                    },
                    "assetProfile": {
                        "sector": "Technology",
                        "industry": "Semiconductors"
                    }
                }]
            }
        });
        let fund = parse_yahoo_quote_summary_fundamentals(&nvda, &summary_json, 1_797_687_000_000)
            .unwrap();
        assert!(fund.live);
        assert_eq!(fund.name, "NVIDIA Corporation");
        assert_eq!(fund.sector.as_deref(), Some("Technology"));
        assert!((fund.pe_ratio.unwrap() - 14.80).abs() < 1e-6);
        assert!((fund.eps_ttm.unwrap() - 9.54).abs() < 1e-6);
        assert!((fund.dividend_yield_pct.unwrap() - 0.73).abs() < 1e-6);
        assert!((fund.market_cap.unwrap() - 3_389_279_961_088.0).abs() < 1.0);

        let spark_json = json!({
            "spark": {
                "result": [{
                    "symbol": "^TNX",
                    "response": [{
                        "meta": {
                            "symbol": "^TNX",
                            "regularMarketPrice": 4.979,
                            "chartPreviousClose": 4.971,
                            "regularMarketVolume": 0,
                            "regularMarketTime": 1_797_623_994_i64
                        }
                    }]
                }]
            }
        });
        let spark = parse_yahoo_spark_quotes(&spark_json);
        let tnx = spark.get("^TNX").unwrap();
        assert!((tnx.price - 4.979).abs() < 1e-6);
        assert!(tnx.change_pct > 0.15);

        let fx_json = json!({
            "rates": { "EUR": 0.93423, "JPY": 161.5, "GBP": 0.78146, "IDR": 18420.0 }
        });
        let rates = parse_fx_rates_json(&fx_json);
        let eurusd = compute_fx_cross_rate("EURUSD", &rates).unwrap();
        assert!((eurusd - (1.0 / 0.93423)).abs() < 1e-6);
        let eurjpy = compute_fx_cross_rate("EURJPY", &rates).unwrap();
        assert!((eurjpy - (161.5 / 0.93423)).abs() < 1e-6);
        let usdidr = compute_fx_cross_rate("USDIDR", &rates).unwrap();
        assert!((usdidr - 18420.0).abs() < 1e-6);
    }

    #[test]
    fn caches_enforce_ttl_cleanly() {
        let inst = InstrumentId::new("NASDAQ:TESTCACHE").unwrap();
        let entry = LiveFundamentals {
            instrument: inst.clone(),
            name: "Cached Corp".to_owned(),
            asset_class: "Stocks".to_owned(),
            sector: Some("Tech".to_owned()),
            industry: None,
            currency: "USD".to_owned(),
            price: Some(123.45),
            change_pct: Some(1.2),
            market_cap: Some(1_000_000_000.0),
            pe_ratio: Some(20.0),
            forward_pe: None,
            eps_ttm: Some(6.17),
            dividend_yield_pct: None,
            beta: Some(1.1),
            high_52w: Some(150.0),
            low_52w: Some(90.0),
            day_high: Some(125.0),
            day_low: Some(121.0),
            volume: Some(5_000_000.0),
            avg_volume: Some(4_500_000.0),
            volume_24h_usd: None,
            funding_rate: None,
            open_interest_usd: None,
            btc_dominance_pct: None,
            fear_greed_index: None,
            fear_greed_label: None,
            circulating_supply: None,
            source: "UnitTest".to_owned(),
            live: true,
            fetched_at_ms: 1_797_687_000_000,
        };
        let cache = FUNDAMENTALS_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
        cache
            .lock()
            .unwrap()
            .insert(inst.as_str().to_owned(), (Instant::now(), entry.clone()));

        let hit = fetch_live_fundamentals(&inst);
        assert_eq!(hit.name, "Cached Corp");
        assert_eq!(hit.source, "UnitTest");
        assert!(hit.live);
    }

    #[test]
    fn ssrf_guard_blocks_loopback_private_link_local_metadata_and_non_http_schemes() {
        for bad_url in [
            "http://127.0.0.1/admin",
            "https://127.0.0.1:8080/secret",
            "http://localhost:3000/",
            "http://LOCALHOST./status",
            "http://sub.localhost/api",
            "http://printer.local/",
            "http://169.254.169.254/latest/meta-data/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://192.168.1.1/router",
            "http://10.0.0.1/internal",
            "http://172.16.5.10/db",
            "http://0.0.0.0/",
            "http://[::1]/loopback",
            "http://[fc00::1]/ula",
            "http://[fe80::1]/link-local",
            "file:///etc/passwd",
            "ftp://example.com/file.txt",
            "javascript:alert(1)",
            "https://user:pass@example.com/",
            "",
        ] {
            let res = web_fetch_url(bad_url, 2_000);
            assert!(res.is_err(), "SSRF guard must block URL: {bad_url}");
        }

        // Public IPv4 / IPv6 syntax validation succeeds (no DNS needed for syntax check)
        assert!(parse_and_validate_http_url_syntax("https://example.com/research").is_ok());
        assert!(parse_and_validate_http_url_syntax("https://1.1.1.1/").is_ok());
        assert!(is_blocked_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
        assert!(is_blocked_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
        assert!(!is_blocked_ip(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
    }

    #[test]
    fn html_extractor_strips_scripts_styles_decodes_entities_and_truncates_utf8_safely() {
        let html = r#"<!doctype html>
        <html>
          <head>
            <title>NVIDIA &amp; AI Earnings &#8212; Q4 Update</title>
            <style>body { color: red; }</style>
            <script>for (let i = 0; i < 10; i++) { const secret = "ignore me"; }</script>
          </head>
          <body>
            <!-- hidden comment -->
            <noscript>Enable JS</noscript>
            <svg><path d="M0 0"/></svg>
            <h1>Revenue Surges 94%</h1>
            <p>Data center revenue reached $39.4B &amp; beat estimates &gt; consensus.</p>
            <p>Emoji test: 🚀📈 日本語テスト &nbsp; &#39;quoted&#39;.</p>
          </body>
        </html>"#;

        let (title, text) = extract_readable_text_from_html(html);
        assert_eq!(title.as_deref(), Some("NVIDIA & AI Earnings - Q4 Update"));
        assert!(text.contains("Revenue Surges 94%"));
        assert!(text.contains("Data center revenue reached $39.4B & beat estimates > consensus."));
        assert!(text.contains("'quoted'"));
        assert!(!text.contains("ignore me"));
        assert!(!text.contains("color: red"));
        assert!(!text.contains("hidden comment"));
        assert!(!text.contains("Enable JS"));
        assert!(!text.contains("M0 0"));

        // UTF-8 safe char-boundary truncation on multi-byte emoji / CJK text
        let multi = "🚀📈日本語テストABC";
        let (cut, was_trunc) = truncate_chars_safe(multi, 5);
        assert!(was_trunc);
        assert_eq!(cut, "🚀📈日本語");
        let (full, not_trunc) = truncate_chars_safe(multi, 50);
        assert!(!not_trunc);
        assert_eq!(full, multi);
    }

    #[test]
    fn parses_duckduckgo_html_and_bing_news_rss_search_hits() {
        let ddg = r##"
          <h2 class="result__title">
            <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Finvestor.nvidia.com%2Freports&amp;rut=abc">NVIDIA &amp; Reports</a>
          </h2>
          <a class="result__snippet" href="#">Quarterly financial reports &amp; 10-Q filings.</a>
        "##;
        let ddg_hits = parse_duckduckgo_html_results(ddg, 5);
        assert_eq!(ddg_hits.len(), 1);
        let h0 = ddg_hits.first().unwrap();
        assert_eq!(h0.title, "NVIDIA & Reports");
        assert_eq!(h0.url, "https://investor.nvidia.com/reports");
        assert!(h0.snippet.contains("10-Q filings"));

        let bing = r#"<rss><channel><item>
          <title>Bitcoin rallies past resistance</title>
          <link>http://www.bing.com/news/apiclick.aspx?url=https%3a%2f%2fwww.coindesk.com%2fbtc&amp;mkt=en-us</link>
          <description>Spot inflows lift BTC.</description>
          <News:Source>CoinDesk</News:Source>
        </item></channel></rss>"#;
        let bing_hits = parse_bing_news_rss_hits(bing, 5);
        assert_eq!(bing_hits.len(), 1);
        let b0 = bing_hits.first().unwrap();
        assert_eq!(b0.title, "Bitcoin rallies past resistance");
        assert_eq!(b0.url, "https://www.coindesk.com/btc");
        assert_eq!(b0.source, "CoinDesk");
        assert_eq!(b0.snippet, "Spot inflows lift BTC.");
    }

    #[test]
    fn live_multi_quote_converts_cleanly_to_live_ticker_quote() {
        let q = LiveMultiQuote {
            instrument: InstrumentId::new("NASDAQ:NVDA").unwrap(),
            symbol_key: "NASDAQ:NVDA".to_owned(),
            price: 141.22,
            bid: Some(141.20),
            ask: Some(141.24),
            change_pct: 2.50,
            volume_24h: 100_000_000.0,
            day_high: Some(142.0),
            day_low: Some(138.0),
            session_label: "PRE".to_owned(),
            venue: "yahoo".to_owned(),
            timestamp_ms: 1_797_687_000_000,
            live: true,
        };
        let tq = q.to_live_ticker_quote();
        assert_eq!(tq.instrument, q.instrument);
        assert_eq!(tq.session, MarketSession::PreMarket);
        assert!((tq.price - 141.22).abs() < 1e-6);
    }

    #[test]
    fn live_global_market_apis_and_webfetch_smoke_is_graceful() {
        let quotes = fetch_live_multi_market_quotes(&[
            InstrumentId::new("BINANCE:BTCUSDT").unwrap(),
            InstrumentId::new("COINBASE:BTCUSD").unwrap(),
            InstrumentId::new("NASDAQ:NVDA").unwrap(),
            InstrumentId::new("INDEX:SPX").unwrap(),
            InstrumentId::new("FX:EURUSD").unwrap(),
            InstrumentId::new("COMMODITY:XAUUSD").unwrap(),
            InstrumentId::new("BOND:US10Y").unwrap(),
        ]);
        eprintln!("[live-markets] batch quotes count={}", quotes.len());
        for q in &quotes {
            assert!(q.price > 0.0);
            assert!(q.live);
        }

        let nvda_fund = fetch_live_fundamentals(&InstrumentId::new("NASDAQ:NVDA").unwrap());
        eprintln!(
            "[live-markets] NVDA fund live={} source={} mcap={:?} pe={:?} eps={:?}",
            nvda_fund.live, nvda_fund.source, nvda_fund.market_cap, nvda_fund.pe_ratio, nvda_fund.eps_ttm
        );

        let macro_snap = fetch_live_macro_snapshot();
        eprintln!(
            "[live-markets] macro live={} source={} dxy={:?} us10y={:?} btc_dom={:?} fng={:?}",
            macro_snap.live,
            macro_snap.source,
            macro_snap.dxy.as_ref().map(|p| p.value),
            macro_snap.us10y.as_ref().map(|p| p.value),
            macro_snap.btc_dominance_pct,
            macro_snap.fear_greed_value,
        );

        let cal = fetch_live_economic_calendar();
        eprintln!("[live-markets] calendar events={}", cal.len());

        let news = fetch_live_market_news(None, 8);
        eprintln!(
            "[live-markets] global news count={} first={:?}",
            news.len(),
            news.first().map(|n| (&n.source, &n.title, &n.url))
        );

        let search = search_live_symbols("AMD");
        eprintln!("[live-markets] search AMD count={}", search.len());

        if let Ok(fetched) = web_fetch_url("https://example.com", 1_500) {
            assert_eq!(fetched.status, 200);
            assert_eq!(fetched.title.as_deref(), Some("Example Domain"));
            assert!(!fetched.text_excerpt.is_empty());
            assert!(fetched.text_excerpt.to_lowercase().contains("domain"));
            eprintln!(
                "[live-markets] web_fetch example.com OK len={} excerpt={:?}",
                fetched.text_excerpt.len(),
                fetched.text_excerpt.chars().take(80).collect::<String>()
            );
        }

        if let Ok(hits) = web_search_live("NVIDIA earnings", 4) {
            eprintln!(
                "[live-markets] web_search count={} first={:?}",
                hits.len(),
                hits.first().map(|h| (&h.source, &h.title, &h.url))
            );
        }
    }
}
