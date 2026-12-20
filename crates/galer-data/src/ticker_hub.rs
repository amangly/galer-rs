use crate::stream::{
    MarketSession, WS_CONNECT_TIMEOUT, configure_low_latency_socket, connect_ws_with_timeout,
    is_crypto_or_perp_instrument, stream_normalize_binance_symbol,
};
use crate::yahoo_ws::{
    YAHOO_WS_URLS, YahooPricingData, decode_yahoo_pricing_protobuf, decode_yahoo_ws_message,
    from_yahoo_ws_ticker, to_yahoo_ws_ticker,
};
use crate::{default_symbol_directory, json_f64, json_i64, now_ms};
use galer_types::InstrumentId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::Message;

const BINANCE_MINI_TICKER_URLS: [&str; 4] = [
    "wss://data-stream.binance.vision:443/ws/!miniTicker@arr",
    "wss://data-stream.binance.vision:9443/ws/!miniTicker@arr",
    "wss://stream.binance.com:9443/ws/!miniTicker@arr",
    "wss://stream.binance.com:443/ws/!miniTicker@arr",
];
static PREFERRED_MINI_TICKER_HOST: AtomicUsize = AtomicUsize::new(0);

const RECONNECT_SLICE_MS: u64 = 50;
const INITIAL_BACKOFF_MS: u64 = 150;
const MAX_BACKOFF_MS: u64 = 2_500;
const MAX_DRAIN_QUOTES: usize = 8_192;
const PING_INTERVAL: Duration = Duration::from_secs(20);

/// Unified real-time quote tick emitted by [`MarketTickerHub`] across all global asset classes:
/// Crypto (Binance `!miniTicker@arr`) and Stocks / ETFs / Indices / Forex / Commodities / Bonds
/// (Yahoo Finance Live Protobuf WS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveTickerQuote {
    pub instrument: InstrumentId,
    pub symbol_key: String,
    pub price: f64,
    pub change_pct: f64,
    pub volume: f64,
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    pub session: MarketSession,
    pub venue: String,
    pub ts_ms: i64,
}

/// Lock-free operational telemetry for [`MarketTickerHub`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickerHubStats {
    pub binance_connected: bool,
    pub yahoo_connected: bool,
    pub total_quotes: u64,
    pub watched_symbol_count: usize,
}

#[derive(Debug, Default, Clone)]
struct WatchedRegistry {
    /// Uppercase Binance symbol (e.g. `BTCUSDT`) -> watched GALER `InstrumentId`s.
    crypto_by_binance_sym: BTreeMap<String, Vec<InstrumentId>>,
    /// Uppercase Yahoo WS ticker (e.g. `NVDA`, `^GSPC`, `EURUSD=X`, `GC=F`) -> watched `InstrumentId`s.
    tradfi_by_yahoo_ticker: BTreeMap<String, Vec<InstrumentId>>,
    /// Deduplicated sorted list of active Yahoo WS tickers.
    yahoo_tickers: Vec<String>,
    /// Total deduplicated watched symbols.
    total_watched: usize,
}

impl WatchedRegistry {
    fn from_instruments(symbols: &[InstrumentId]) -> Self {
        let mut reg = Self::default();
        let mut seen = BTreeSet::new();

        for inst in symbols {
            if !seen.insert(inst.as_str().to_owned()) {
                continue;
            }
            if is_crypto_or_perp_instrument(inst) {
                let bin_sym = stream_normalize_binance_symbol(inst);
                if !bin_sym.is_empty() {
                    reg.crypto_by_binance_sym
                        .entry(bin_sym)
                        .or_default()
                        .push(inst.clone());
                }
            } else if let Some(yh) = to_yahoo_ws_ticker(inst) {
                let key = yh.to_ascii_uppercase();
                reg.tradfi_by_yahoo_ticker
                    .entry(key)
                    .or_default()
                    .push(inst.clone());
            }
        }

        reg.yahoo_tickers = reg.tradfi_by_yahoo_ticker.keys().cloned().collect();
        reg.total_watched = seen.len();
        reg
    }
}

/// Pure parser for Binance `!miniTicker@arr` WebSocket frames.
///
/// When `watched_crypto` is non-empty, only emits quotes for watched instruments (preserving exact
/// caller `InstrumentId` keys such as `BINANCE:BTCUSDT`, `BYBIT:BTCUSDT`, `COINBASE:BTCUSD`).
/// When `watched_crypto` is empty, emits `BINANCE:<SYM>` quotes for all USDT spot pairs.
pub fn parse_binance_mini_ticker_arr(
    raw: &str,
    watched_crypto: &BTreeMap<String, Vec<InstrumentId>>,
) -> Vec<LiveTickerQuote> {
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(items) = root.as_array() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in items {
        let Some(sym_raw) = item.get("s").and_then(Value::as_str) else {
            continue;
        };
        let sym = sym_raw.trim().to_ascii_uppercase();
        if sym.is_empty() {
            continue;
        }
        let Some(price) = item.get("c").and_then(json_f64).filter(|p| *p > 0.0) else {
            continue;
        };
        let open_24h = item.get("o").and_then(json_f64).filter(|o| *o > 0.0);
        let change_pct = open_24h.map_or(0.0, |o| ((price - o) / o) * 100.0);
        let volume = item
            .get("q")
            .and_then(json_f64)
            .or_else(|| item.get("v").and_then(json_f64))
            .unwrap_or(0.0)
            .max(0.0);
        let ts_ms = item.get("E").and_then(json_i64).unwrap_or_else(now_ms);

        if watched_crypto.is_empty() {
            if sym.ends_with("USDT")
                && let Ok(inst) = InstrumentId::new(format!("BINANCE:{sym}"))
            {
                let symbol_key = inst.as_str().to_owned();
                out.push(LiveTickerQuote {
                    instrument: inst,
                    symbol_key,
                    price,
                    change_pct,
                    volume,
                    bid: None,
                    ask: None,
                    session: MarketSession::Crypto24x7,
                    venue: "binance".to_owned(),
                    ts_ms,
                });
            }
        } else if let Some(targets) = watched_crypto.get(&sym) {
            for inst in targets {
                let venue = inst
                    .exchange_part()
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_else(|| "binance".to_owned());
                out.push(LiveTickerQuote {
                    instrument: inst.clone(),
                    symbol_key: inst.as_str().to_owned(),
                    price,
                    change_pct,
                    volume,
                    bid: None,
                    ask: None,
                    session: MarketSession::Crypto24x7,
                    venue,
                    ts_ms,
                });
            }
        }
    }
    out
}

/// Converts a decoded [`YahooPricingData`] tick into [`LiveTickerQuote`] entries matching every
/// watched GALER [`InstrumentId`] mapped to that Yahoo ticker.
pub fn yahoo_pricing_to_ticker_quotes(
    pricing: &YahooPricingData,
    watched_tradfi: &BTreeMap<String, Vec<InstrumentId>>,
) -> Vec<LiveTickerQuote> {
    let key = pricing.id.trim().to_ascii_uppercase();
    if key.is_empty() || !pricing.price.is_finite() || pricing.price <= 0.0 {
        return Vec::new();
    }

    let change_pct = pricing
        .change_percent
        .filter(|v| v.is_finite())
        .or_else(|| {
            let chg = pricing.change?;
            let prev = pricing
                .previous_close
                .filter(|p| *p > 0.0)
                .or_else(|| {
                    let implied = pricing.price - chg;
                    (implied > 0.0).then_some(implied)
                })?;
            Some((chg / prev) * 100.0)
        })
        .unwrap_or(0.0);
    let volume = pricing.day_volume.unwrap_or(0).max(0) as f64;
    let venue = pricing
        .exchange
        .as_deref()
        .filter(|e| !e.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "yahoo".to_owned());

    let targets: Vec<InstrumentId> = if let Some(list) = watched_tradfi.get(&key) {
        list.clone()
    } else if let Some(fallback) = from_yahoo_ws_ticker(&key) {
        vec![fallback]
    } else {
        return Vec::new();
    };

    targets
        .into_iter()
        .map(|inst| LiveTickerQuote {
            symbol_key: inst.as_str().to_owned(),
            instrument: inst,
            price: pricing.price,
            change_pct,
            volume,
            bid: pricing.bid,
            ask: pricing.ask,
            session: pricing.session,
            venue: venue.clone(),
            ts_ms: pricing.time_ms,
        })
        .collect()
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

fn spawn_binance_mini_ticker_worker(
    tx: Sender<LiveTickerQuote>,
    stop: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    total_quotes: Arc<AtomicU64>,
    registry: Arc<Mutex<WatchedRegistry>>,
) {
    let _ = std::thread::Builder::new()
        .name("galer-hub-binance".to_owned())
        .spawn(move || {
            let mut host_idx: usize =
                PREFERRED_MINI_TICKER_HOST.load(Ordering::Relaxed) % BINANCE_MINI_TICKER_URLS.len();
            let mut backoff_ms = INITIAL_BACKOFF_MS;

            while !stop.load(Ordering::Acquire) {
                let active_idx = host_idx % BINANCE_MINI_TICKER_URLS.len();
                let url = BINANCE_MINI_TICKER_URLS
                    .get(active_idx)
                    .copied()
                    .unwrap_or("wss://data-stream.binance.vision:443/ws/!miniTicker@arr");

                match connect_ws_with_timeout(url, &stop, WS_CONNECT_TIMEOUT) {
                    Ok((mut socket, _)) => {
                        PREFERRED_MINI_TICKER_HOST.store(active_idx, Ordering::Relaxed);
                        configure_low_latency_socket(socket.get_mut());
                        backoff_ms = INITIAL_BACKOFF_MS;
                        connected.store(true, Ordering::Release);
                        let mut last_ping = Instant::now();

                        while !stop.load(Ordering::Acquire) {
                            if last_ping.elapsed() >= PING_INTERVAL {
                                last_ping = Instant::now();
                                if socket.send(Message::Ping(b"galer-mt".to_vec().into())).is_err()
                                {
                                    break;
                                }
                            }
                            match socket.read() {
                                Ok(Message::Text(txt)) => {
                                    let watched_snapshot = registry
                                        .lock()
                                        .map(|g| g.crypto_by_binance_sym.clone())
                                        .unwrap_or_default();
                                    let quotes =
                                        parse_binance_mini_ticker_arr(&txt, &watched_snapshot);
                                    for quote in quotes {
                                        total_quotes.fetch_add(1, Ordering::Relaxed);
                                        if tx.send(quote).is_err() {
                                            stop.store(true, Ordering::Release);
                                            connected.store(false, Ordering::Release);
                                            let _ = socket.close(None);
                                            return;
                                        }
                                    }
                                }
                                Ok(Message::Ping(p)) => {
                                    if socket.send(Message::Pong(p)).is_err() {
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

                        connected.store(false, Ordering::Release);
                        let _ = socket.close(None);
                    }
                    Err(_) => {
                        connected.store(false, Ordering::Release);
                    }
                }

                host_idx = host_idx.wrapping_add(1);
                if sleep_interruptible(&stop, backoff_ms) {
                    break;
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
            connected.store(false, Ordering::Release);
        });
}

fn spawn_yahoo_hub_worker(
    tx: Sender<LiveTickerQuote>,
    stop: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    total_quotes: Arc<AtomicU64>,
    registry: Arc<Mutex<WatchedRegistry>>,
    yahoo_gen: Arc<AtomicU64>,
) {
    let _ = std::thread::Builder::new()
        .name("galer-hub-yahoo".to_owned())
        .spawn(move || {
            let mut host_idx: usize = 0;
            let mut backoff_ms = INITIAL_BACKOFF_MS;

            while !stop.load(Ordering::Acquire) {
                let desired = registry
                    .lock()
                    .map(|g| g.yahoo_tickers.clone())
                    .unwrap_or_default();
                if desired.is_empty() {
                    connected.store(false, Ordering::Release);
                    if sleep_interruptible(&stop, 200) {
                        break;
                    }
                    continue;
                }

                let url = YAHOO_WS_URLS
                    .get(host_idx % YAHOO_WS_URLS.len())
                    .copied()
                    .unwrap_or("wss://streamer.finance.yahoo.com/");

                match connect_ws_with_timeout(url, &stop, WS_CONNECT_TIMEOUT) {
                    Ok((mut socket, _)) => {
                        configure_low_latency_socket(socket.get_mut());
                        backoff_ms = INITIAL_BACKOFF_MS;

                        let mut applied_gen = yahoo_gen.load(Ordering::Acquire);
                        let mut active_set: BTreeSet<String> = desired.iter().cloned().collect();
                        let sub_msg = json!({ "subscribe": desired }).to_string();
                        if socket.send(Message::Text(sub_msg.into())).is_err() {
                            let _ = socket.close(None);
                            host_idx = host_idx.wrapping_add(1);
                            continue;
                        }

                        connected.store(true, Ordering::Release);
                        let mut last_ping = Instant::now();

                        while !stop.load(Ordering::Acquire) {
                            let cur_gen = yahoo_gen.load(Ordering::Acquire);
                            if cur_gen != applied_gen {
                                applied_gen = cur_gen;
                                let next_list = registry
                                    .lock()
                                    .map(|g| g.yahoo_tickers.clone())
                                    .unwrap_or_default();
                                let next_set: BTreeSet<String> = next_list.into_iter().collect();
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

                            if last_ping.elapsed() >= PING_INTERVAL {
                                last_ping = Instant::now();
                                if socket.send(Message::Ping(b"galer-yh".to_vec().into())).is_err()
                                {
                                    break;
                                }
                            }

                            match socket.read() {
                                Ok(Message::Text(txt)) => {
                                    if let Some(pricing) = decode_yahoo_ws_message(&txt) {
                                        let tradfi_map = registry
                                            .lock()
                                            .map(|g| g.tradfi_by_yahoo_ticker.clone())
                                            .unwrap_or_default();
                                        let quotes =
                                            yahoo_pricing_to_ticker_quotes(&pricing, &tradfi_map);
                                        for quote in quotes {
                                            total_quotes.fetch_add(1, Ordering::Relaxed);
                                            if tx.send(quote).is_err() {
                                                stop.store(true, Ordering::Release);
                                                connected.store(false, Ordering::Release);
                                                let _ = socket.close(None);
                                                return;
                                            }
                                        }
                                    }
                                }
                                Ok(Message::Binary(bin)) => {
                                    if let Some(pricing) = decode_yahoo_pricing_protobuf(&bin) {
                                        let tradfi_map = registry
                                            .lock()
                                            .map(|g| g.tradfi_by_yahoo_ticker.clone())
                                            .unwrap_or_default();
                                        let quotes =
                                            yahoo_pricing_to_ticker_quotes(&pricing, &tradfi_map);
                                        for quote in quotes {
                                            total_quotes.fetch_add(1, Ordering::Relaxed);
                                            if tx.send(quote).is_err() {
                                                stop.store(true, Ordering::Release);
                                                connected.store(false, Ordering::Release);
                                                let _ = socket.close(None);
                                                return;
                                            }
                                        }
                                    }
                                }
                                Ok(Message::Ping(p)) => {
                                    if socket.send(Message::Pong(p)).is_err() {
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

                        connected.store(false, Ordering::Release);
                        let _ = socket.close(None);
                    }
                    Err(_) => {
                        connected.store(false, Ordering::Release);
                    }
                }

                host_idx = host_idx.wrapping_add(1);
                if sleep_interruptible(&stop, backoff_ms) {
                    break;
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
            connected.store(false, Ordering::Release);
        });
}

/// Unified background multi-market real-time ticker hub powering live Watchlists, Screeners,
/// and secondary multi-pane charts across all 6 global asset classes.
///
/// Runs two lightweight WebSocket connections concurrently:
/// 1. Binance `!miniTicker@arr` — streams all crypto pairs simultaneously over one socket.
/// 2. Yahoo Finance Live Protobuf WS — dynamically tracks every watched Stock, ETF, Index,
///    Forex, Commodity, and Bond symbol via [`Self::update_watched_symbols`].
///
/// Dropping the hub cleanly signals all background threads to exit within `<=50ms`.
#[derive(Debug)]
pub struct MarketTickerHub {
    stop: Arc<AtomicBool>,
    binance_connected: Arc<AtomicBool>,
    yahoo_connected: Arc<AtomicBool>,
    total_quotes: Arc<AtomicU64>,
    watched_count: Arc<AtomicUsize>,
    registry: Arc<Mutex<WatchedRegistry>>,
    yahoo_gen: Arc<AtomicU64>,
    rx: Receiver<LiveTickerQuote>,
}

impl MarketTickerHub {
    /// Starts the unified all-market background ticker hub with an initial watched symbol list.
    pub fn start(initial_symbols: &[InstrumentId]) -> Self {
        let initial_reg = WatchedRegistry::from_instruments(initial_symbols);
        let initial_count = initial_reg.total_watched;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let binance_connected = Arc::new(AtomicBool::new(false));
        let yahoo_connected = Arc::new(AtomicBool::new(false));
        let total_quotes = Arc::new(AtomicU64::new(0));
        let watched_count = Arc::new(AtomicUsize::new(initial_count));
        let registry = Arc::new(Mutex::new(initial_reg));
        let yahoo_gen = Arc::new(AtomicU64::new(1));

        spawn_binance_mini_ticker_worker(
            tx.clone(),
            Arc::clone(&stop),
            Arc::clone(&binance_connected),
            Arc::clone(&total_quotes),
            Arc::clone(&registry),
        );
        spawn_yahoo_hub_worker(
            tx,
            Arc::clone(&stop),
            Arc::clone(&yahoo_connected),
            Arc::clone(&total_quotes),
            Arc::clone(&registry),
            Arc::clone(&yahoo_gen),
        );

        Self {
            stop,
            binance_connected,
            yahoo_connected,
            total_quotes,
            watched_count,
            registry,
            yahoo_gen,
            rx,
        }
    }

    /// Starts the ticker hub pre-subscribed to GALER's built-in multi-asset directory plus core
    /// global macro indices and Treasury yields.
    pub fn start_default() -> Self {
        let mut symbols: Vec<InstrumentId> = default_symbol_directory()
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.id)
            .collect();
        for extra in [
            "INDEX:SPX",
            "INDEX:NDX",
            "INDEX:DJI",
            "INDEX:VIX",
            "INDEX:DXY",
            "COMMODITY:WTI",
            "BOND:US10Y",
        ] {
            if let Ok(id) = InstrumentId::new(extra) {
                symbols.push(id);
            }
        }
        Self::start(&symbols)
    }

    /// Dynamically updates the watched symbol universe (Watchlist + Screener + Multi-Pane symbols).
    ///
    /// Immediately updates crypto filtering and sends live `subscribe`/`unsubscribe` diffs over the
    /// open Yahoo Finance WebSocket without dropping the connection.
    pub fn update_watched_symbols(&self, symbols: &[InstrumentId]) {
        let next_reg = WatchedRegistry::from_instruments(symbols);
        let next_count = next_reg.total_watched;
        if let Ok(mut guard) = self.registry.lock() {
            let yahoo_changed = guard.yahoo_tickers != next_reg.yahoo_tickers;
            *guard = next_reg;
            self.watched_count.store(next_count, Ordering::Release);
            if yahoo_changed {
                self.yahoo_gen.fetch_add(1, Ordering::Release);
            }
        }
    }

    /// Drains all pending real-time quotes without blocking, coalescing duplicates per `symbol_key`
    /// so callers always receive the freshest tick per symbol at 60 FPS with zero backlog.
    pub fn drain_quotes(&self) -> Vec<LiveTickerQuote> {
        let mut latest_by_key: BTreeMap<String, LiveTickerQuote> = BTreeMap::new();
        for _ in 0..MAX_DRAIN_QUOTES {
            match self.rx.try_recv() {
                Ok(quote) => {
                    latest_by_key.insert(quote.symbol_key.clone(), quote);
                }
                Err(_) => break,
            }
        }
        latest_by_key.into_values().collect()
    }

    /// Returns a lock-free snapshot of connection health and throughput across both sockets.
    pub fn stats(&self) -> TickerHubStats {
        TickerHubStats {
            binance_connected: self.binance_connected.load(Ordering::Acquire),
            yahoo_connected: self.yahoo_connected.load(Ordering::Acquire),
            total_quotes: self.total_quotes.load(Ordering::Relaxed),
            watched_symbol_count: self.watched_count.load(Ordering::Acquire),
        }
    }

    /// Signals all background WebSocket worker threads to terminate cleanly.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for MarketTickerHub {
    fn drop(&mut self) {
        self.stop();
    }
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

    #[test]
    fn parses_real_binance_mini_ticker_arr_and_filters_to_watched_instruments() {
        let watched = [
            InstrumentId::new("BINANCE:BTCUSDT").unwrap(),
            InstrumentId::new("BYBIT:BTCUSDT").unwrap(),
            InstrumentId::new("BINANCE:ETHUSDT").unwrap(),
            InstrumentId::new("NASDAQ:NVDA").unwrap(),
        ];
        let reg = WatchedRegistry::from_instruments(&watched);
        assert_eq!(reg.crypto_by_binance_sym.get("BTCUSDT").unwrap().len(), 2);
        assert_eq!(reg.yahoo_tickers, vec!["NVDA".to_owned()]);

        // Real captured payload format from wss://stream.binance.com:9443/ws/!miniTicker@arr
        let raw = r#"[
            {"e":"24hrMiniTicker","E":1797687699017,"s":"BTCUSDT","c":"47207.51000000","o":"43913.47000000","h":"47478.00000000","l":"43874.26000000","v":"25954.53932000","q":"1195627549.58728500"},
            {"e":"24hrMiniTicker","E":1797687699017,"s":"ETHUSDT","c":"1558.84000000","o":"1424.97000000","h":"1589.97000000","l":"1419.53000000","v":"90000.00","q":"140295600.00"},
            {"e":"24hrMiniTicker","E":1797687699017,"s":"UNWATCHEDUSDT","c":"1.23","o":"1.00","h":"1.30","l":"0.99","v":"100.0","q":"123.0"}
        ]"#;

        let quotes = parse_binance_mini_ticker_arr(raw, &reg.crypto_by_binance_sym);
        assert_eq!(quotes.len(), 3);
        let btc_bin = quotes
            .iter()
            .find(|q| q.symbol_key == "BINANCE:BTCUSDT")
            .expect("BINANCE:BTCUSDT quote");
        assert!((btc_bin.price - 47_207.51).abs() < 1e-4);
        let expected_pct = ((47_207.51 - 43_913.47) / 43_913.47) * 100.0;
        assert!((btc_bin.change_pct - expected_pct).abs() < 1e-4);
        assert!((btc_bin.volume - 1_195_627_549.587_285).abs() < 1.0);
        assert_eq!(btc_bin.session, MarketSession::Crypto24x7);
        assert_eq!(btc_bin.venue, "binance");
        assert_eq!(btc_bin.ts_ms, 1_797_687_699_017);

        let btc_bybit = quotes
            .iter()
            .find(|q| q.symbol_key == "BYBIT:BTCUSDT")
            .expect("BYBIT:BTCUSDT quote");
        assert_eq!(btc_bybit.venue, "bybit");
        assert!(quotes.iter().all(|q| q.symbol_key != "BINANCE:UNWATCHEDUSDT"));
    }

    #[test]
    fn converts_yahoo_pricing_to_multiple_watched_alias_instruments() {
        let watched = [
            InstrumentId::new("COMMODITY:WTI").unwrap(),
            InstrumentId::new("COMMODITY:USOIL").unwrap(),
            InstrumentId::new("INDEX:SPX").unwrap(),
            InstrumentId::new("BOND:US10Y").unwrap(),
        ];
        let reg = WatchedRegistry::from_instruments(&watched);
        assert_eq!(reg.tradfi_by_yahoo_ticker.get("CL=F").unwrap().len(), 2);

        let pricing = YahooPricingData {
            id: "CL=F".to_owned(),
            price: 72.45,
            time_ms: 1_797_687_700_000,
            currency: Some("USD".to_owned()),
            exchange: Some("NYM".to_owned()),
            quote_type: Some(17),
            market_hours: Some(1),
            session: MarketSession::Regular,
            change_percent: Some(1.62),
            day_volume: Some(310_500),
            day_high: Some(73.10),
            day_low: Some(71.20),
            change: Some(1.15),
            open_price: Some(71.50),
            previous_close: Some(71.30),
            bid: Some(72.44),
            ask: Some(72.46),
            short_name: None,
        };

        let quotes = yahoo_pricing_to_ticker_quotes(&pricing, &reg.tradfi_by_yahoo_ticker);
        assert_eq!(quotes.len(), 2);
        assert!(quotes.iter().any(|q| q.symbol_key == "COMMODITY:WTI"));
        assert!(quotes.iter().any(|q| q.symbol_key == "COMMODITY:USOIL"));
        for q in &quotes {
            assert!((q.price - 72.45).abs() < 1e-6);
            assert!((q.change_pct - 1.62).abs() < 1e-6);
            assert_eq!(q.session, MarketSession::Regular);
            assert_eq!(q.venue, "nym");
            assert_eq!(q.bid, Some(72.44));
            assert_eq!(q.ask, Some(72.46));
        }
    }

    #[test]
    fn drain_quotes_coalesces_duplicates_and_drop_sets_stop() {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let observer = Arc::clone(&stop);
        let hub = MarketTickerHub {
            stop,
            binance_connected: Arc::new(AtomicBool::new(true)),
            yahoo_connected: Arc::new(AtomicBool::new(true)),
            total_quotes: Arc::new(AtomicU64::new(2)),
            watched_count: Arc::new(AtomicUsize::new(1)),
            registry: Arc::new(Mutex::new(WatchedRegistry::default())),
            yahoo_gen: Arc::new(AtomicU64::new(1)),
            rx,
        };
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        tx.send(LiveTickerQuote {
            instrument: nvda.clone(),
            symbol_key: "NASDAQ:NVDA".to_owned(),
            price: 140.0,
            change_pct: 1.0,
            volume: 1000.0,
            bid: Some(139.99),
            ask: Some(140.01),
            session: MarketSession::Regular,
            venue: "nms".to_owned(),
            ts_ms: 1000,
        })
        .unwrap();
        tx.send(LiveTickerQuote {
            instrument: nvda,
            symbol_key: "NASDAQ:NVDA".to_owned(),
            price: 141.5,
            change_pct: 2.1,
            volume: 1200.0,
            bid: Some(141.49),
            ask: Some(141.51),
            session: MarketSession::Regular,
            venue: "nms".to_owned(),
            ts_ms: 2000,
        })
        .unwrap();

        let drained = hub.drain_quotes();
        assert_eq!(drained.len(), 1);
        assert!((drained[0].price - 141.5).abs() < 1e-6);
        assert_eq!(drained[0].ts_ms, 2000);
        assert!(hub.drain_quotes().is_empty());

        let stats = hub.stats();
        assert!(stats.binance_connected);
        assert!(stats.yahoo_connected);
        assert_eq!(stats.total_quotes, 2);

        assert!(!observer.load(Ordering::Acquire));
        drop(hub);
        assert!(observer.load(Ordering::Acquire));
    }

    #[test]
    fn live_multi_market_ws_streams_smoke_is_graceful() {
        use crate::stream::{
            LiveStreamEvent, StreamVenue, start_live_ws_stream, start_venue_ws_stream,
        };
        use crate::yahoo_ws::start_yahoo_ws;
        use galer_types::Timeframe;

        // Launch all 4 live Rust WS streams concurrently with a bounded 4s probe budget.
        let hub = MarketTickerHub::start(&[
            InstrumentId::new("BINANCE:BTCUSDT").unwrap(),
            InstrumentId::new("BINANCE:ETHUSDT").unwrap(),
            InstrumentId::new("NASDAQ:NVDA").unwrap(),
            InstrumentId::new("FX:EURUSD").unwrap(),
            InstrumentId::new("COMMODITY:XAUUSD").unwrap(),
        ]);
        let yh = start_yahoo_ws(vec!["BTC-USD".to_owned(), "ETH-USD".to_owned()]);
        let cb = start_venue_ws_stream(
            StreamVenue::Coinbase,
            InstrumentId::new("COINBASE:BTCUSD").unwrap(),
            Timeframe::M1,
        );
        let perp = start_live_ws_stream(
            InstrumentId::new("BINANCE_PERP:BTCUSDT").unwrap(),
            Timeframe::M1,
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut hub_quotes = 0_usize;
        let mut yh_ticks = 0_usize;
        let mut yh_first = None;
        let mut cb_depths = 0_usize;
        let mut cb_quotes = 0_usize;
        let mut perp_events = 0_usize;

        while Instant::now() < deadline {
            hub_quotes += hub.drain_quotes().len();
            if let Some(ref y) = yh {
                let batch = y.try_recv_batch(32);
                if yh_first.is_none()
                    && let Some(first) = batch.first()
                {
                    yh_first = Some((first.id.clone(), first.price, first.session));
                }
                yh_ticks += batch.len();
            }
            if let Some(ref c) = cb {
                for ev in c.try_recv_batch(64) {
                    match ev {
                        LiveStreamEvent::Depth { .. } => cb_depths += 1,
                        LiveStreamEvent::LiveQuote { .. } => cb_quotes += 1,
                        _ => {}
                    }
                }
            }
            if let Some(ref p) = perp {
                for ev in p.try_recv_batch(64) {
                    if matches!(
                        ev,
                        LiveStreamEvent::BookTicker { .. }
                            | LiveStreamEvent::Depth { .. }
                            | LiveStreamEvent::Trade { .. }
                    ) {
                        perp_events += 1;
                    }
                }
            }
            if hub_quotes > 0 && yh_ticks > 0 && cb_depths > 0 && perp_events > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        let hub_stats = hub.stats();
        eprintln!(
            "[live-streams] hub_quotes={hub_quotes} binance_conn={} yahoo_conn={} yh_ticks={yh_ticks} yh_first={yh_first:?} cb_depths={cb_depths} cb_quotes={cb_quotes} perp_events={perp_events}",
            hub_stats.binance_connected, hub_stats.yahoo_connected
        );

        drop(hub);
        drop(yh);
        drop(cb);
        drop(perp);
    }
}
