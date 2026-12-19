use crate::{
    LiveTradeTick, binance_interval, crypto_base_quote, is_crypto_instrument, json_f64, json_i64,
    normalize_binance_symbol, normalize_okx_inst_id, now_ms, parse_price_levels_array,
};
use galer_liquidity::{PriceLevel, VenueBook};
use galer_types::{Bar, InstrumentId, Timeframe, VenueId};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const SOCKET_READ_TIMEOUT: Duration = Duration::from_millis(50);
const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const RECONNECT_SLICE_MS: u64 = 50;
const INITIAL_BACKOFF_MS: u64 = 150;
const MAX_BACKOFF_MS: u64 = 2_500;
const MAX_DRAIN_EVENTS: usize = 4_096;
const MAX_COALESCED_TAPE_TRADES: usize = 32;

const BINANCE_WS_HOSTS: [&str; 3] = [
    "wss://stream.binance.com:9443/stream?streams=",
    "wss://stream.binance.com:443/stream?streams=",
    "wss://data-stream.binance.vision:9443/stream?streams=",
];
const BYBIT_SPOT_WS_URL: &str = "wss://stream.bybit.com/v5/public/spot";
const OKX_PUBLIC_WS_URL: &str = "wss://ws.okx.com:8443/ws/v5/public";
const KRAKEN_V2_WS_URL: &str = "wss://ws.kraken.com/v2";

/// Exchange venue supported by real live WebSocket streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamVenue {
    Binance,
    Bybit,
    Okx,
    Kraken,
}

impl StreamVenue {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Binance => "binance",
            Self::Bybit => "bybit",
            Self::Okx => "okx",
            Self::Kraken => "kraken",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Binance => "Binance",
            Self::Bybit => "Bybit",
            Self::Okx => "OKX",
            Self::Kraken => "Kraken",
        }
    }

    pub const fn default_fee_bps(self) -> f64 {
        match self {
            Self::Binance | Self::Bybit => 2.0,
            Self::Okx => 2.5,
            Self::Kraken => 3.5,
        }
    }

    pub const fn default_latency_ms(self) -> u32 {
        match self {
            Self::Binance => 8,
            Self::Bybit => 14,
            Self::Okx => 16,
            Self::Kraken => 22,
        }
    }
}

/// Incremental L2 orderbook accumulator handling both `snapshot` and `delta`/`update`
/// WebSocket frames for Bybit, OKX, and Kraken v2.
#[derive(Debug, Clone, Default)]
pub struct LocalBookState {
    bids: BTreeMap<i64, (f64, f64)>,
    asks: BTreeMap<i64, (f64, f64)>,
}

impl LocalBookState {
    fn price_key(price: f64) -> i64 {
        (price * 100_000_000.0).round() as i64
    }

    pub fn clear(&mut self) {
        self.bids.clear();
        self.asks.clear();
    }

    pub fn apply_bid(&mut self, price: f64, qty: f64) {
        if !price.is_finite() || price <= 0.0 || !qty.is_finite() || qty < 0.0 {
            return;
        }
        let key = Self::price_key(price);
        if qty <= 1e-12 {
            self.bids.remove(&key);
        } else {
            self.bids.insert(key, (price, qty));
        }
    }

    pub fn apply_ask(&mut self, price: f64, qty: f64) {
        if !price.is_finite() || price <= 0.0 || !qty.is_finite() || qty < 0.0 {
            return;
        }
        let key = Self::price_key(price);
        if qty <= 1e-12 {
            self.asks.remove(&key);
        } else {
            self.asks.insert(key, (price, qty));
        }
    }

    pub fn to_venue_book(
        &self,
        venue: StreamVenue,
        instrument: &InstrumentId,
        quote_currency: &str,
        timestamp_ms: i64,
        max_levels: usize,
    ) -> Option<VenueBook> {
        let cap = max_levels.clamp(1, 50);
        let bids: Vec<PriceLevel> = self
            .bids
            .values()
            .rev()
            .take(cap)
            .filter_map(|&(px, qty)| PriceLevel::new(px, qty).ok())
            .collect();
        let asks: Vec<PriceLevel> = self
            .asks
            .values()
            .take(cap)
            .filter_map(|&(px, qty)| PriceLevel::new(px, qty).ok())
            .collect();
        if bids.is_empty() || asks.is_empty() {
            return None;
        }
        let venue_id = VenueId::new(venue.as_str()).ok()?;
        VenueBook::new(
            venue_id,
            instrument.clone(),
            bids,
            asks,
            venue.default_fee_bps(),
            venue.default_latency_ms(),
            timestamp_ms,
        )
        .ok()
        .map(|b| b.with_quote_currency(quote_currency))
    }
}

/// Real-time market event pushed from a live exchange WebSocket stream.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveStreamEvent {
    BookTicker {
        instrument: InstrumentId,
        best_bid: f64,
        best_bid_qty: f64,
        best_ask: f64,
        best_ask_qty: f64,
        timestamp_ms: i64,
    },
    Kline {
        instrument: InstrumentId,
        timeframe: Timeframe,
        bar: Bar,
        is_closed: bool,
    },
    Trade {
        instrument: InstrumentId,
        trade: LiveTradeTick,
    },
    Depth {
        instrument: InstrumentId,
        book: VenueBook,
    },
    Connected(String),
    Disconnected(String),
}

/// Lock-free real-time socket health & throughput snapshot for the UI topbar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveStreamStats {
    pub connected: bool,
    pub wire_latency_ms: u32,
    pub msgs_per_sec: u32,
    pub total_messages: u64,
    pub last_msg_ms: i64,
}

/// Exact OHLCV extrema aggregated across every trade drained in one 60fps frame,
/// ensuring zero dropped wicks or missed volume even under 5,000+ msg/sec bursts.
#[derive(Debug, Clone, PartialEq)]
pub struct TradeBatchSummary {
    pub instrument: InstrumentId,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub total_volume: f64,
    pub last_timestamp_ms: i64,
    pub trade_count: usize,
}

/// Coalesced per-frame batch drained without backlog from [`LiveStreamHandle`].
#[derive(Debug, Default)]
pub struct CoalescedStreamBatch {
    pub drained_count: usize,
    pub connected: Option<String>,
    pub disconnected: Option<String>,
    pub closed_klines: Vec<(InstrumentId, Timeframe, Bar)>,
    pub latest_kline: Option<(InstrumentId, Timeframe, Bar)>,
    pub latest_book_ticker: Option<(InstrumentId, f64, f64, f64, f64, i64)>,
    pub latest_depth: Option<(InstrumentId, VenueBook)>,
    /// Freshest depth snapshot per `(instrument, venue)` so multi-venue WS updates never overwrite each other.
    pub latest_depths: Vec<(InstrumentId, VenueBook)>,
    pub trades: Vec<(InstrumentId, LiveTradeTick)>,
    pub trade_summary: Option<TradeBatchSummary>,
}

impl CoalescedStreamBatch {
    pub fn is_empty(&self) -> bool {
        self.drained_count == 0
    }
}

#[derive(Debug)]
struct StreamTelemetry {
    connected: AtomicBool,
    wire_latency_ms: AtomicU32,
    msgs_per_sec: AtomicU32,
    window_messages: AtomicU32,
    window_start_ms: AtomicI64,
    total_messages: AtomicU64,
    last_msg_ms: AtomicI64,
}

impl StreamTelemetry {
    fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            wire_latency_ms: AtomicU32::new(0),
            msgs_per_sec: AtomicU32::new(0),
            window_messages: AtomicU32::new(0),
            window_start_ms: AtomicI64::new(now_ms()),
            total_messages: AtomicU64::new(0),
            last_msg_ms: AtomicI64::new(0),
        }
    }

    fn set_connected(&self, on: bool, handshake_rtt_ms: Option<u32>) {
        self.connected.store(on, Ordering::Release);
        if on {
            if let Some(rtt) = handshake_rtt_ms
                && self.wire_latency_ms.load(Ordering::Acquire) == 0
            {
                self.wire_latency_ms.store(rtt.clamp(1, 2_000), Ordering::Release);
            }
        } else {
            self.msgs_per_sec.store(0, Ordering::Release);
        }
    }

    fn record_ping_rtt(&self, rtt_ms: u32) {
        let sample = rtt_ms.clamp(1, 5_000);
        let prev = self.wire_latency_ms.load(Ordering::Relaxed);
        let smoothed = if prev == 0 {
            sample
        } else {
            (prev.saturating_mul(2).saturating_add(sample)) / 3
        };
        self.wire_latency_ms.store(smoothed.max(1), Ordering::Relaxed);
    }

    fn record_message(&self) {
        let now = now_ms();
        self.last_msg_ms.store(now, Ordering::Relaxed);
        self.total_messages.fetch_add(1, Ordering::Relaxed);

        // Update 1-second rolling message rate counter
        let win_start = self.window_start_ms.load(Ordering::Relaxed);
        let elapsed = now.saturating_sub(win_start);
        if elapsed >= 1_000 {
            let prev_count = self.window_messages.swap(1, Ordering::AcqRel);
            let scaled = if elapsed > 0 {
                ((u64::from(prev_count) * 1_000) / (elapsed as u64)).min(u64::from(u32::MAX)) as u32
            } else {
                prev_count
            };
            self.msgs_per_sec.store(scaled, Ordering::Release);
            self.window_start_ms.store(now, Ordering::Relaxed);
        } else {
            let cur = self.window_messages.fetch_add(1, Ordering::Relaxed).saturating_add(1);
            // Immediately reflect live traffic during the first second after connecting
            if self.msgs_per_sec.load(Ordering::Relaxed) == 0 {
                self.msgs_per_sec.store(cur, Ordering::Relaxed);
            }
        }
    }

    fn snapshot(&self) -> LiveStreamStats {
        let now = now_ms();
        let last = self.last_msg_ms.load(Ordering::Relaxed);
        let stale = last > 0 && now.saturating_sub(last) > 4_000;
        LiveStreamStats {
            connected: self.connected.load(Ordering::Acquire),
            wire_latency_ms: self.wire_latency_ms.load(Ordering::Relaxed),
            msgs_per_sec: if stale {
                0
            } else {
                self.msgs_per_sec.load(Ordering::Relaxed)
            },
            total_messages: self.total_messages.load(Ordering::Relaxed),
            last_msg_ms: last,
        }
    }
}

/// Handle to an active background low-latency WebSocket stream thread.
///
/// Dropping the handle automatically signals the worker thread to stop within <=50ms.
#[derive(Debug)]
pub struct LiveStreamHandle {
    stop: Arc<AtomicBool>,
    rx: Receiver<LiveStreamEvent>,
    telemetry: Arc<StreamTelemetry>,
}

impl LiveStreamHandle {
    /// Drains up to `max` raw pending stream events without blocking.
    pub fn try_recv_batch(&self, max: usize) -> Vec<LiveStreamEvent> {
        let mut out = Vec::with_capacity(max.min(256));
        for _ in 0..max {
            match self.rx.try_recv() {
                Ok(event) => out.push(event),
                Err(_) => break,
            }
        }
        out
    }

    /// Drains ALL pending socket events in one non-blocking pass and coalesces redundant
    /// intermediate depth / bookTicker / forming-kline ticks so UI latency stays sub-frame
    /// with zero backlog even during 5,000+ msg/sec bursts.
    pub fn drain_coalesced(&self) -> CoalescedStreamBatch {
        let mut batch = CoalescedStreamBatch::default();
        let mut recent_trades: VecDeque<(InstrumentId, LiveTradeTick)> =
            VecDeque::with_capacity(MAX_COALESCED_TAPE_TRADES + 1);
        let mut depths_by_venue: BTreeMap<(String, String), (InstrumentId, VenueBook)> =
            BTreeMap::new();

        for _ in 0..MAX_DRAIN_EVENTS {
            let Ok(ev) = self.rx.try_recv() else {
                break;
            };
            batch.drained_count = batch.drained_count.saturating_add(1);
            match ev {
                LiveStreamEvent::BookTicker {
                    instrument,
                    best_bid,
                    best_bid_qty,
                    best_ask,
                    best_ask_qty,
                    timestamp_ms,
                } => {
                    batch.latest_book_ticker = Some((
                        instrument,
                        best_bid,
                        best_bid_qty,
                        best_ask,
                        best_ask_qty,
                        timestamp_ms,
                    ));
                }
                LiveStreamEvent::Kline {
                    instrument,
                    timeframe,
                    bar,
                    is_closed,
                } => {
                    if is_closed {
                        batch.closed_klines.push((instrument.clone(), timeframe, bar));
                    }
                    batch.latest_kline = Some((instrument, timeframe, bar));
                }
                LiveStreamEvent::Trade { instrument, trade } => {
                    if let Some(ref mut summary) = batch.trade_summary {
                        summary.high = summary.high.max(trade.price);
                        summary.low = summary.low.min(trade.price);
                        summary.close = trade.price;
                        summary.total_volume += trade.quantity;
                        summary.last_timestamp_ms = summary.last_timestamp_ms.max(trade.timestamp_ms);
                        summary.trade_count = summary.trade_count.saturating_add(1);
                    } else {
                        batch.trade_summary = Some(TradeBatchSummary {
                            instrument: instrument.clone(),
                            high: trade.price,
                            low: trade.price,
                            close: trade.price,
                            total_volume: trade.quantity,
                            last_timestamp_ms: trade.timestamp_ms,
                            trade_count: 1,
                        });
                    }
                    if recent_trades.len() >= MAX_COALESCED_TAPE_TRADES {
                        let _ = recent_trades.pop_front();
                    }
                    recent_trades.push_back((instrument, trade));
                }
                LiveStreamEvent::Depth { instrument, book } => {
                    let vkey = (
                        instrument.as_str().to_owned(),
                        book.venue.as_str().to_owned(),
                    );
                    depths_by_venue.insert(vkey, (instrument.clone(), book.clone()));
                    batch.latest_depth = Some((instrument, book));
                }
                LiveStreamEvent::Connected(lbl) => {
                    batch.connected = Some(lbl);
                    batch.disconnected = None;
                }
                LiveStreamEvent::Disconnected(lbl) => {
                    batch.disconnected = Some(lbl);
                }
            }
        }

        batch.latest_depths = depths_by_venue.into_values().collect();
        batch.trades = recent_trades.into_iter().collect();
        batch
    }

    /// Returns a lock-free snapshot of live WebSocket connection status, latency, and msg/s.
    pub fn stats(&self) -> LiveStreamStats {
        self.telemetry.snapshot()
    }

    /// Signals the background WebSocket worker thread to terminate cleanly.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for LiveStreamHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn binance_stream_channels(instrument: &InstrumentId, timeframe: Timeframe) -> Option<(String, String)> {
    if !is_crypto_instrument(instrument) {
        return None;
    }
    let sym_upper = normalize_binance_symbol(instrument);
    if sym_upper.is_empty() {
        return None;
    }
    let sym_lower = sym_upper.to_lowercase();
    let iv = binance_interval(timeframe);
    let streams = format!(
        "{sym_lower}@bookTicker/{sym_lower}@aggTrade/{sym_lower}@kline_{iv}/{sym_lower}@depth20@100ms"
    );
    Some((sym_upper, streams))
}

/// Returns the primary Binance low-latency combined WebSocket URL (`@bookTicker`, `@aggTrade`,
/// `@kline_`, `@depth20@100ms`) for a crypto instrument.
pub fn binance_combined_stream_url(
    instrument: &InstrumentId,
    timeframe: Timeframe,
) -> Option<(String, String)> {
    let (sym_upper, streams) = binance_stream_channels(instrument, timeframe)?;
    let primary_host = BINANCE_WS_HOSTS.first().copied().unwrap_or_default();
    Some((sym_upper, format!("{primary_host}{streams}")))
}

fn configure_low_latency_socket(stream: &mut MaybeTlsStream<TcpStream>) {
    let apply = |tcp: &TcpStream| {
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_read_timeout(Some(SOCKET_READ_TIMEOUT));
        let _ = tcp.set_write_timeout(Some(SOCKET_WRITE_TIMEOUT));
    };
    match stream {
        MaybeTlsStream::Plain(tcp) => apply(tcp),
        MaybeTlsStream::Rustls(tls) => apply(&tls.sock),
        _ => {}
    }
}

fn run_socket_read_loop(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    instrument: &InstrumentId,
    timeframe: Timeframe,
    tx: &Sender<LiveStreamEvent>,
    stop: &AtomicBool,
    telemetry: &StreamTelemetry,
) -> String {
    let mut ping_sent_at: Option<Instant> = None;
    let mut last_ping_at = Instant::now();
    // Send immediate initial Ping to measure true monotonic WebSocket RTT (immune to clock skew)
    if socket.send(Message::Ping(b"galer-rtt".to_vec().into())).is_ok() {
        ping_sent_at = Some(Instant::now());
    }

    while !stop.load(Ordering::Acquire) {
        if ping_sent_at.is_none() && last_ping_at.elapsed() >= Duration::from_secs(5) {
            last_ping_at = Instant::now();
            if socket.send(Message::Ping(b"galer-rtt".to_vec().into())).is_ok() {
                ping_sent_at = Some(Instant::now());
            }
        }
        match socket.read() {
            Ok(Message::Text(txt)) => {
                if let Some(event) = parse_binance_stream_message(&txt, instrument, timeframe) {
                    telemetry.record_message();
                    if tx.send(event).is_err() {
                        stop.store(true, Ordering::Release);
                        return "receiver dropped".to_owned();
                    }
                }
            }
            Ok(Message::Ping(payload)) => {
                if let Err(err) = socket.send(Message::Pong(payload)) {
                    return format!("pong failed: {err}");
                }
            }
            Ok(Message::Pong(_)) => {
                if let Some(sent) = ping_sent_at.take() {
                    let rtt = sent.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
                    telemetry.record_ping_rtt(rtt.max(1));
                }
            }
            Ok(Message::Binary(_) | Message::Frame(_)) => {}
            Ok(Message::Close(_)) => {
                return "closed by remote".to_owned();
            }
            Err(tungstenite::Error::Io(ref io_err))
                if matches!(
                    io_err.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(err) => {
                return format!("{err}");
            }
        }
    }
    "stopped".to_owned()
}

/// Starts a background low-latency Binance combined WebSocket stream for a crypto instrument.
///
/// Subscribes simultaneously to:
/// - `@bookTicker` (0ms instant top-of-book NBBO push)
/// - `@aggTrade` (real-time tick-by-tick trade prints & live candle updates)
/// - `@kline_{iv}` (authoritative OHLCV candle open/close sync)
/// - `@depth20@100ms` (10 Hz 20-level L2 order book stream)
///
/// Uses `TCP_NODELAY`, multi-host failover, and fast exponential reconnect backoff.
/// Returns `None` for non-crypto instruments (equities, ETFs, FX, and commodities use HTTP/Yahoo feeds).
pub fn start_live_ws_stream(
    instrument: InstrumentId,
    timeframe: Timeframe,
) -> Option<LiveStreamHandle> {
    let (sym_upper, streams) = binance_stream_channels(&instrument, timeframe)?;
    let urls: Vec<String> = BINANCE_WS_HOSTS
        .iter()
        .map(|host| format!("{host}{streams}"))
        .collect();
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let telemetry = Arc::new(StreamTelemetry::new());
    let worker_telemetry = Arc::clone(&telemetry);

    let spawn_res = std::thread::Builder::new()
        .name("galer-ws-rt".to_owned())
        .spawn(move || {
            let mut host_idx = 0_usize;
            let mut backoff_ms = INITIAL_BACKOFF_MS;
            while !worker_stop.load(Ordering::Acquire) {
                let url = urls
                    .get(host_idx % urls.len().max(1))
                    .map(String::as_str)
                    .unwrap_or_default();
                match tungstenite::connect(url) {
                    Ok((mut socket, _response)) => {
                        configure_low_latency_socket(socket.get_mut());
                        backoff_ms = INITIAL_BACKOFF_MS;
                        worker_telemetry.set_connected(true, None);
                        if tx
                            .send(LiveStreamEvent::Connected(format!(
                                "WS · Binance ({sym_upper})"
                            )))
                            .is_err()
                        {
                            break;
                        }
                        let reason = run_socket_read_loop(
                            &mut socket,
                            &instrument,
                            timeframe,
                            &tx,
                            &worker_stop,
                            &worker_telemetry,
                        );
                        worker_telemetry.set_connected(false, None);
                        let _ = socket.close(None);
                        if worker_stop.load(Ordering::Acquire) {
                            break;
                        }
                        if tx
                            .send(LiveStreamEvent::Disconnected(format!(
                                "WS · Binance ({sym_upper}): {reason}"
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(err) => {
                        worker_telemetry.set_connected(false, None);
                        if worker_stop.load(Ordering::Acquire) {
                            break;
                        }
                        if tx
                            .send(LiveStreamEvent::Disconnected(format!(
                                "WS · Binance ({sym_upper}): {err}"
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                }

                host_idx = host_idx.wrapping_add(1);
                let slices = (backoff_ms / RECONNECT_SLICE_MS).max(1);
                for _ in 0..slices {
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(RECONNECT_SLICE_MS));
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
        });

    if spawn_res.is_err() {
        return None;
    }

    Some(LiveStreamHandle {
        stop,
        rx,
        telemetry,
    })
}

fn parse_book_ticker_event(data: &Value, instrument: &InstrumentId) -> Option<LiveStreamEvent> {
    let best_bid = data.get("b").and_then(json_f64).filter(|v| *v > 0.0)?;
    let best_bid_qty = data.get("B").and_then(json_f64).unwrap_or(0.0).max(0.0);
    let best_ask = data.get("a").and_then(json_f64).filter(|v| *v > 0.0)?;
    let best_ask_qty = data.get("A").and_then(json_f64).unwrap_or(0.0).max(0.0);
    let timestamp_ms = data
        .get("E")
        .and_then(json_i64)
        .or_else(|| data.get("T").and_then(json_i64))
        .unwrap_or_else(now_ms);
    Some(LiveStreamEvent::BookTicker {
        instrument: instrument.clone(),
        best_bid,
        best_bid_qty,
        best_ask,
        best_ask_qty,
        timestamp_ms,
    })
}

fn parse_kline_event(
    data: &Value,
    instrument: &InstrumentId,
    timeframe: Timeframe,
) -> Option<LiveStreamEvent> {
    let k = data.get("k")?;
    let time_ms = k.get("t").and_then(json_i64)?;
    let open = k.get("o").and_then(json_f64).filter(|v| *v > 0.0)?;
    let high = k.get("h").and_then(json_f64).filter(|v| *v > 0.0)?;
    let low = k.get("l").and_then(json_f64).filter(|v| *v > 0.0)?;
    let close = k.get("c").and_then(json_f64).filter(|v| *v > 0.0)?;
    let volume = k.get("v").and_then(json_f64).unwrap_or(0.0).max(0.0);
    let is_closed = k.get("x").and_then(Value::as_bool).unwrap_or(false);

    let safe_high = high.max(low).max(open).max(close);
    let safe_low = low.min(high).min(open).min(close);
    let bar = Bar::new(time_ms, open, safe_high, safe_low, close, volume).ok()?;
    Some(LiveStreamEvent::Kline {
        instrument: instrument.clone(),
        timeframe,
        bar,
        is_closed,
    })
}

fn parse_agg_trade_event(data: &Value, instrument: &InstrumentId) -> Option<LiveStreamEvent> {
    let id_val = data.get("a")?;
    let id = if let Some(n) = id_val.as_i64() {
        n.to_string()
    } else if let Some(n) = id_val.as_u64() {
        n.to_string()
    } else {
        id_val.as_str()?.to_owned()
    };
    let price = data.get("p").and_then(json_f64).filter(|p| *p > 0.0)?;
    let quantity = data.get("q").and_then(json_f64).filter(|q| *q >= 0.0)?;
    let is_buyer_maker = data.get("m").and_then(Value::as_bool).unwrap_or(false);
    let timestamp_ms = data
        .get("T")
        .and_then(json_i64)
        .or_else(|| data.get("E").and_then(json_i64))?;

    Some(LiveStreamEvent::Trade {
        instrument: instrument.clone(),
        trade: LiveTradeTick {
            id,
            price,
            quantity,
            is_buyer_maker,
            timestamp_ms,
            venue: "binance".to_owned(),
        },
    })
}

fn parse_depth_event(data: &Value, instrument: &InstrumentId) -> Option<LiveStreamEvent> {
    let bids_raw = data
        .get("bids")
        .or_else(|| data.get("b"))
        .and_then(Value::as_array)?;
    let asks_raw = data
        .get("asks")
        .or_else(|| data.get("a"))
        .and_then(Value::as_array)?;
    let bids = parse_price_levels_array(bids_raw);
    let asks = parse_price_levels_array(asks_raw);
    if bids.is_empty() || asks.is_empty() {
        return None;
    }
    let timestamp_ms = data.get("E").and_then(json_i64).unwrap_or_else(now_ms);
    let venue = VenueId::new("binance").ok()?;
    let binance_sym = normalize_binance_symbol(instrument);
    let book_quote = if binance_sym.ends_with("USDC") {
        "USDC"
    } else {
        "USDT"
    };
    let book = VenueBook::new(
        venue,
        instrument.clone(),
        bids,
        asks,
        2.0,
        8,
        timestamp_ms,
    )
    .ok()?
    .with_quote_currency(book_quote);
    Some(LiveStreamEvent::Depth {
        instrument: instrument.clone(),
        book,
    })
}

/// Pure parser for Binance combined WebSocket stream messages (`@bookTicker`, `@aggTrade`, `@kline_`, `@depth20@100ms`).
pub fn parse_binance_stream_message(
    raw: &str,
    instrument: &InstrumentId,
    timeframe: Timeframe,
) -> Option<LiveStreamEvent> {
    let root: Value = serde_json::from_str(raw).ok()?;
    let stream_name = root.get("stream").and_then(Value::as_str);
    let data = root.get("data").unwrap_or(&root);
    let event_type = data.get("e").and_then(Value::as_str);

    if stream_name.is_some_and(|s| s.contains("@bookTicker"))
        || event_type == Some("bookTicker")
        || (data.get("u").is_some()
            && data.get("b").and_then(Value::as_str).is_some()
            && data.get("a").and_then(Value::as_str).is_some()
            && data.get("B").is_some()
            && data.get("A").is_some())
    {
        parse_book_ticker_event(data, instrument)
    } else if stream_name.is_some_and(|s| s.contains("@kline_")) || event_type == Some("kline") {
        parse_kline_event(data, instrument, timeframe)
    } else if stream_name.is_some_and(|s| s.contains("@aggTrade"))
        || event_type == Some("aggTrade")
    {
        parse_agg_trade_event(data, instrument)
    } else if stream_name.is_some_and(|s| s.contains("@depth"))
        || event_type == Some("depthUpdate")
        || (data.get("bids").is_some() && data.get("asks").is_some())
    {
        parse_depth_event(data, instrument)
    } else {
        None
    }
}

fn kraken_v2_symbol(instrument: &InstrumentId) -> String {
    let (base, quote) = crypto_base_quote(instrument);
    format!("{base}/{quote}")
}

fn parse_rfc3339_or_epoch_ms(val: &Value) -> Option<i64> {
    if let Some(n) = json_i64(val) {
        return Some(if n < 10_000_000_000 {
            n.saturating_mul(1_000)
        } else {
            n
        });
    }
    let s = val.as_str()?.trim();
    // Parse ISO-8601 `YYYY-MM-DDTHH:MM:SS(.frac)?Z` without extra crates
    let (date_part, time_part) = s.split_once('T')?;
    let mut d_it = date_part.split('-');
    let year: i64 = d_it.next()?.parse().ok()?;
    let month: i64 = d_it.next()?.parse().ok()?;
    let day: i64 = d_it.next()?.parse().ok()?;
    let clean_time = time_part.trim_end_matches('Z');
    let (hms, frac_ms) = match clean_time.split_once('.') {
        Some((hms, frac)) => {
            let digits: String = frac.chars().take(3).collect();
            let padded = format!("{digits:0<3}");
            (hms, padded.parse::<i64>().unwrap_or(0))
        }
        None => (clean_time, 0_i64),
    };
    let mut t_it = hms.split(':');
    let hour: i64 = t_it.next()?.parse().ok()?;
    let min: i64 = t_it.next()?.parse().ok()?;
    let sec: i64 = t_it.next()?.parse().ok()?;
    // Howard Hinnant civil-from-days inverse (UTC days since 1970-01-01)
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let total_secs = days * 86_400 + hour * 3_600 + min * 60 + sec;
    Some(total_secs.saturating_mul(1_000).saturating_add(frac_ms))
}

/// Pure parser for Bybit Spot public WebSocket frames (`orderbook.50.<SYM>` and `publicTrade.<SYM>`).
pub fn parse_bybit_stream_message(
    raw: &str,
    instrument: &InstrumentId,
    book_state: &mut LocalBookState,
) -> Vec<LiveStreamEvent> {
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(topic) = root.get("topic").and_then(Value::as_str) else {
        return Vec::new();
    };
    let (_, quote) = crypto_base_quote(instrument);
    let book_quote = if quote == "USDC" { "USDC" } else { "USDT" };
    let msg_ts = root.get("ts").and_then(json_i64).unwrap_or_else(now_ms);
    let mut events = Vec::new();

    if topic.starts_with("orderbook.") {
        if let Some(data) = root.get("data") {
            let is_snapshot = root
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.eq_ignore_ascii_case("snapshot"));
            if is_snapshot {
                book_state.clear();
            }
            if let Some(bids) = data.get("b").and_then(Value::as_array) {
                for row in bids {
                    if let Some(arr) = row.as_array()
                        && let (Some(px), Some(qty)) = (
                            arr.first().and_then(json_f64),
                            arr.get(1).and_then(json_f64),
                        )
                    {
                        book_state.apply_bid(px, qty);
                    }
                }
            }
            if let Some(asks) = data.get("a").and_then(Value::as_array) {
                for row in asks {
                    if let Some(arr) = row.as_array()
                        && let (Some(px), Some(qty)) = (
                            arr.first().and_then(json_f64),
                            arr.get(1).and_then(json_f64),
                        )
                    {
                        book_state.apply_ask(px, qty);
                    }
                }
            }
            if let Some(book) = book_state.to_venue_book(
                StreamVenue::Bybit,
                instrument,
                book_quote,
                msg_ts,
                20,
            ) {
                events.push(LiveStreamEvent::Depth {
                    instrument: instrument.clone(),
                    book,
                });
            }
        }
    } else if topic.starts_with("publicTrade.")
        && let Some(rows) = root.get("data").and_then(Value::as_array)
    {
        for row in rows {
            let Some(price) = row.get("p").and_then(json_f64).filter(|p| *p > 0.0) else {
                continue;
            };
            let Some(quantity) = row.get("v").and_then(json_f64).filter(|q| *q > 0.0) else {
                continue;
            };
            let side = row.get("S").and_then(Value::as_str).unwrap_or("Buy");
            let is_buyer_maker = side.eq_ignore_ascii_case("sell");
            let timestamp_ms = row.get("T").and_then(json_i64).unwrap_or(msg_ts);
            let id = row
                .get("i")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("bybit-{timestamp_ms}"));
            events.push(LiveStreamEvent::Trade {
                instrument: instrument.clone(),
                trade: LiveTradeTick {
                    id,
                    price,
                    quantity,
                    is_buyer_maker,
                    timestamp_ms,
                    venue: "bybit".to_owned(),
                },
            });
        }
    }
    events
}

/// Pure parser for OKX public WebSocket v5 frames (`books5`/`books` and `trades`).
pub fn parse_okx_stream_message(
    raw: &str,
    instrument: &InstrumentId,
    book_state: &mut LocalBookState,
) -> Vec<LiveStreamEvent> {
    if raw.trim().eq_ignore_ascii_case("pong") {
        return Vec::new();
    }
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(channel) = root
        .get("arg")
        .and_then(|a| a.get("channel"))
        .and_then(Value::as_str)
    else {
        return Vec::new();
    };
    let Some(rows) = root.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let (_, quote) = crypto_base_quote(instrument);
    let book_quote = if quote == "USDC" { "USDC" } else { "USDT" };
    let mut events = Vec::new();

    if channel == "books5" || channel == "books" {
        let is_snapshot = channel == "books5"
            || root
                .get("action")
                .and_then(Value::as_str)
                .is_none_or(|a| a.eq_ignore_ascii_case("snapshot"));
        for entry in rows {
            if is_snapshot {
                book_state.clear();
            }
            if let Some(bids) = entry.get("bids").and_then(Value::as_array) {
                for row in bids {
                    if let Some(arr) = row.as_array()
                        && let (Some(px), Some(qty)) = (
                            arr.first().and_then(json_f64),
                            arr.get(1).and_then(json_f64),
                        )
                    {
                        book_state.apply_bid(px, qty);
                    }
                }
            }
            if let Some(asks) = entry.get("asks").and_then(Value::as_array) {
                for row in asks {
                    if let Some(arr) = row.as_array()
                        && let (Some(px), Some(qty)) = (
                            arr.first().and_then(json_f64),
                            arr.get(1).and_then(json_f64),
                        )
                    {
                        book_state.apply_ask(px, qty);
                    }
                }
            }
            let ts = entry.get("ts").and_then(json_i64).unwrap_or_else(now_ms);
            if let Some(book) = book_state.to_venue_book(
                StreamVenue::Okx,
                instrument,
                book_quote,
                ts,
                20,
            ) {
                events.push(LiveStreamEvent::Depth {
                    instrument: instrument.clone(),
                    book,
                });
            }
        }
    } else if channel == "trades" {
        for row in rows {
            let Some(price) = row.get("px").and_then(json_f64).filter(|p| *p > 0.0) else {
                continue;
            };
            let Some(quantity) = row.get("sz").and_then(json_f64).filter(|q| *q > 0.0) else {
                continue;
            };
            let side = row.get("side").and_then(Value::as_str).unwrap_or("buy");
            let is_buyer_maker = side.eq_ignore_ascii_case("sell");
            let timestamp_ms = row.get("ts").and_then(json_i64).unwrap_or_else(now_ms);
            let id = row
                .get("tradeId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("okx-{timestamp_ms}"));
            events.push(LiveStreamEvent::Trade {
                instrument: instrument.clone(),
                trade: LiveTradeTick {
                    id,
                    price,
                    quantity,
                    is_buyer_maker,
                    timestamp_ms,
                    venue: "okx".to_owned(),
                },
            });
        }
    }
    events
}

/// Pure parser for Kraken public WebSocket v2 frames (`book` and `trade`), strictly verifying
/// quote currency separation (`BTC/USDT` vs `BTC/USD`).
pub fn parse_kraken_v2_stream_message(
    raw: &str,
    instrument: &InstrumentId,
    book_state: &mut LocalBookState,
) -> Vec<LiveStreamEvent> {
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(channel) = root.get("channel").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(rows) = root.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let (_, expected_quote) = crypto_base_quote(instrument);
    let mut events = Vec::new();

    if channel == "book" {
        let is_snapshot = root
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("snapshot"));
        for entry in rows {
            if let Some(sym) = entry.get("symbol").and_then(Value::as_str)
                && let Some((_, sym_quote)) = sym.split_once('/')
                && !sym_quote.trim().eq_ignore_ascii_case(&expected_quote)
            {
                // Strictly reject mismatched quote currencies (never mix USD into USDT).
                continue;
            }
            if is_snapshot {
                book_state.clear();
            }
            if let Some(bids) = entry.get("bids").and_then(Value::as_array) {
                for lvl in bids {
                    if let (Some(px), Some(qty)) = (
                        lvl.get("price").and_then(json_f64),
                        lvl.get("qty").and_then(json_f64),
                    ) {
                        book_state.apply_bid(px, qty);
                    }
                }
            }
            if let Some(asks) = entry.get("asks").and_then(Value::as_array) {
                for lvl in asks {
                    if let (Some(px), Some(qty)) = (
                        lvl.get("price").and_then(json_f64),
                        lvl.get("qty").and_then(json_f64),
                    ) {
                        book_state.apply_ask(px, qty);
                    }
                }
            }
            let ts = entry
                .get("timestamp")
                .and_then(parse_rfc3339_or_epoch_ms)
                .unwrap_or_else(now_ms);
            if let Some(book) = book_state.to_venue_book(
                StreamVenue::Kraken,
                instrument,
                &expected_quote,
                ts,
                20,
            ) {
                events.push(LiveStreamEvent::Depth {
                    instrument: instrument.clone(),
                    book,
                });
            }
        }
    } else if channel == "trade" {
        for row in rows {
            if let Some(sym) = row.get("symbol").and_then(Value::as_str)
                && let Some((_, sym_quote)) = sym.split_once('/')
                && !sym_quote.trim().eq_ignore_ascii_case(&expected_quote)
            {
                continue;
            }
            let Some(price) = row.get("price").and_then(json_f64).filter(|p| *p > 0.0) else {
                continue;
            };
            let Some(quantity) = row.get("qty").and_then(json_f64).filter(|q| *q > 0.0) else {
                continue;
            };
            let side = row.get("side").and_then(Value::as_str).unwrap_or("buy");
            let is_buyer_maker = side.eq_ignore_ascii_case("sell");
            let timestamp_ms = row
                .get("timestamp")
                .and_then(parse_rfc3339_or_epoch_ms)
                .unwrap_or_else(now_ms);
            let id = row
                .get("trade_id")
                .and_then(json_i64)
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("kraken-{timestamp_ms}"));
            events.push(LiveStreamEvent::Trade {
                instrument: instrument.clone(),
                trade: LiveTradeTick {
                    id,
                    price,
                    quantity,
                    is_buyer_maker,
                    timestamp_ms,
                    venue: "kraken".to_owned(),
                },
            });
        }
    }
    events
}

fn spawn_secondary_venue_worker(
    venue: StreamVenue,
    instrument: InstrumentId,
    tx: Sender<LiveStreamEvent>,
    stop: Arc<AtomicBool>,
    telemetry: Arc<StreamTelemetry>,
    emit_connection_status: bool,
) -> bool {
    let (_, quote) = crypto_base_quote(&instrument);
    let is_stablecoin = quote == "USDT" || quote == "USDC";
    let (ws_url, subscribe_payloads, ping_text): (&'static str, Vec<String>, &'static str) =
        match venue {
            StreamVenue::Binance => return false,
            StreamVenue::Bybit => {
                if !is_stablecoin {
                    return false;
                }
                let sym = normalize_binance_symbol(&instrument);
                let sub = json!({
                    "op": "subscribe",
                    "args": [
                        format!("orderbook.50.{sym}"),
                        format!("publicTrade.{sym}")
                    ]
                })
                .to_string();
                (BYBIT_SPOT_WS_URL, vec![sub], r#"{"op":"ping"}"#)
            }
            StreamVenue::Okx => {
                if !is_stablecoin {
                    return false;
                }
                let inst_id = normalize_okx_inst_id(&instrument);
                let sub = json!({
                    "op": "subscribe",
                    "args": [
                        { "channel": "books5", "instId": inst_id },
                        { "channel": "trades", "instId": inst_id }
                    ]
                })
                .to_string();
                (OKX_PUBLIC_WS_URL, vec![sub], "ping")
            }
            StreamVenue::Kraken => {
                let pair = kraken_v2_symbol(&instrument);
                let sub_book = json!({
                    "method": "subscribe",
                    "params": { "channel": "book", "symbol": [pair], "depth": 10 }
                })
                .to_string();
                let sub_trade = json!({
                    "method": "subscribe",
                    "params": { "channel": "trade", "symbol": [pair] }
                })
                .to_string();
                (KRAKEN_V2_WS_URL, vec![sub_book, sub_trade], r#"{"method":"ping"}"#)
            }
        };

    let thread_name = format!("galer-ws-{}", venue.as_str());
    std::thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            let mut backoff_ms = INITIAL_BACKOFF_MS;
            while !stop.load(Ordering::Acquire) {
                if let Ok((mut socket, _)) = tungstenite::connect(ws_url) {
                    configure_low_latency_socket(socket.get_mut());
                    backoff_ms = INITIAL_BACKOFF_MS;
                    let mut sub_ok = true;
                    for payload in &subscribe_payloads {
                        if socket.send(Message::Text(payload.clone().into())).is_err() {
                            sub_ok = false;
                            break;
                        }
                    }
                    if !sub_ok {
                        let _ = socket.close(None);
                        continue;
                    }
                    if emit_connection_status {
                        telemetry.set_connected(true, None);
                        let _ = tx.send(LiveStreamEvent::Connected(format!(
                            "WS · {} ({})",
                            venue.display_name(),
                            instrument.symbol_part()
                        )));
                    }
                    let mut book_state = LocalBookState::default();
                    let mut last_ping = Instant::now();
                    while !stop.load(Ordering::Acquire) {
                        if last_ping.elapsed() >= Duration::from_secs(18) {
                            last_ping = Instant::now();
                            if socket.send(Message::Text(ping_text.into())).is_err() {
                                break;
                            }
                        }
                        match socket.read() {
                            Ok(Message::Text(txt)) => {
                                let parsed = match venue {
                                    StreamVenue::Bybit => parse_bybit_stream_message(
                                        &txt,
                                        &instrument,
                                        &mut book_state,
                                    ),
                                    StreamVenue::Okx => parse_okx_stream_message(
                                        &txt,
                                        &instrument,
                                        &mut book_state,
                                    ),
                                    StreamVenue::Kraken => parse_kraken_v2_stream_message(
                                        &txt,
                                        &instrument,
                                        &mut book_state,
                                    ),
                                    StreamVenue::Binance => Vec::new(),
                                };
                                for ev in parsed {
                                    telemetry.record_message();
                                    if tx.send(ev).is_err() {
                                        stop.store(true, Ordering::Release);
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
                    let _ = socket.close(None);
                    if emit_connection_status && !stop.load(Ordering::Acquire) {
                        telemetry.set_connected(false, None);
                        let _ = tx.send(LiveStreamEvent::Disconnected(format!(
                            "WS · {} disconnected",
                            venue.display_name()
                        )));
                    }
                }
                let slices = (backoff_ms / RECONNECT_SLICE_MS).max(1);
                for _ in 0..slices {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(RECONNECT_SLICE_MS));
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
        })
        .is_ok()
}

/// Starts a single-venue live WebSocket stream (`Binance`, `Bybit`, `Okx`, or `Kraken` v2).
pub fn start_venue_ws_stream(
    venue: StreamVenue,
    instrument: InstrumentId,
    timeframe: Timeframe,
) -> Option<LiveStreamHandle> {
    if !is_crypto_instrument(&instrument) {
        return None;
    }
    if venue == StreamVenue::Binance {
        return start_live_ws_stream(instrument, timeframe);
    }
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let telemetry = Arc::new(StreamTelemetry::new());
    if !spawn_secondary_venue_worker(
        venue,
        instrument,
        tx,
        Arc::clone(&stop),
        Arc::clone(&telemetry),
        true,
    ) {
        return None;
    }
    Some(LiveStreamHandle {
        stop,
        rx,
        telemetry,
    })
}

/// Starts simultaneous real multi-venue live WebSocket streams across **Binance**, **Bybit**,
/// **OKX**, and **Kraken v2** (respecting quote currency separation so fiat `USD` symbols stream
/// Kraken `BTC/USD` without mixing `USDT` books). Dropping the returned handle stops all workers.
pub fn start_multi_venue_ws_stream(
    instrument: InstrumentId,
    timeframe: Timeframe,
) -> Option<LiveStreamHandle> {
    if !is_crypto_instrument(&instrument) {
        return None;
    }
    let (_, quote) = crypto_base_quote(&instrument);
    if quote == "USD" {
        return start_venue_ws_stream(StreamVenue::Kraken, instrument, timeframe);
    }

    let (sym_upper, streams) = binance_stream_channels(&instrument, timeframe)?;
    let urls: Vec<String> = BINANCE_WS_HOSTS
        .iter()
        .map(|host| format!("{host}{streams}"))
        .collect();
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let telemetry = Arc::new(StreamTelemetry::new());

    // 1. Primary Binance combined stream (bookTicker, aggTrade, kline, depth20@100ms)
    let b_tx = tx.clone();
    let b_stop = Arc::clone(&stop);
    let b_tel = Arc::clone(&telemetry);
    let b_inst = instrument.clone();
    let spawn_res = std::thread::Builder::new()
        .name("galer-ws-binance".to_owned())
        .spawn(move || {
            let mut host_idx = 0_usize;
            let mut backoff_ms = INITIAL_BACKOFF_MS;
            while !b_stop.load(Ordering::Acquire) {
                let url = urls
                    .get(host_idx % urls.len().max(1))
                    .map(String::as_str)
                    .unwrap_or_default();
                match tungstenite::connect(url) {
                    Ok((mut socket, _)) => {
                        configure_low_latency_socket(socket.get_mut());
                        backoff_ms = INITIAL_BACKOFF_MS;
                        b_tel.set_connected(true, None);
                        if b_tx
                            .send(LiveStreamEvent::Connected(format!(
                                "WS · Binance + Bybit + OKX + Kraken ({sym_upper})"
                            )))
                            .is_err()
                        {
                            break;
                        }
                        let reason = run_socket_read_loop(
                            &mut socket,
                            &b_inst,
                            timeframe,
                            &b_tx,
                            &b_stop,
                            &b_tel,
                        );
                        b_tel.set_connected(false, None);
                        let _ = socket.close(None);
                        if b_stop.load(Ordering::Acquire) {
                            break;
                        }
                        if b_tx
                            .send(LiveStreamEvent::Disconnected(format!(
                                "WS · Binance ({sym_upper}): {reason}"
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(err) => {
                        b_tel.set_connected(false, None);
                        if b_stop.load(Ordering::Acquire) {
                            break;
                        }
                        if b_tx
                            .send(LiveStreamEvent::Disconnected(format!(
                                "WS · Binance ({sym_upper}): {err}"
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                host_idx = host_idx.wrapping_add(1);
                let slices = (backoff_ms / RECONNECT_SLICE_MS).max(1);
                for _ in 0..slices {
                    if b_stop.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(RECONNECT_SLICE_MS));
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
        });

    if spawn_res.is_err() {
        return None;
    }

    // 2. Real Bybit, OKX, and Kraken v2 L2 depth + live trade streams on true venue tags
    for sec_venue in [StreamVenue::Bybit, StreamVenue::Okx, StreamVenue::Kraken] {
        let _ = spawn_secondary_venue_worker(
            sec_venue,
            instrument.clone(),
            tx.clone(),
            Arc::clone(&stop),
            Arc::clone(&telemetry),
            false,
        );
    }

    Some(LiveStreamHandle {
        stop,
        rx,
        telemetry,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn builds_low_latency_combined_url_for_crypto_and_rejects_tradfi() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let (sym, url) = binance_combined_stream_url(&btc, Timeframe::M15).unwrap();
        assert_eq!(sym, "BTCUSDT");
        assert_eq!(
            url,
            "wss://stream.binance.com:9443/stream?streams=btcusdt@bookTicker/btcusdt@aggTrade/btcusdt@kline_15m/btcusdt@depth20@100ms"
        );

        // Custom intervals subscribe to their largest exact divisor base interval (never hardcoded 15m)
        let tf_22m = Timeframe::parse("22m").unwrap();
        let (_, url_22m) = binance_combined_stream_url(&btc, tf_22m).unwrap();
        assert!(url_22m.contains("btcusdt@kline_1m/"));
        let tf_3h = Timeframe::parse("3h").unwrap();
        let (_, url_3h) = binance_combined_stream_url(&btc, tf_3h).unwrap();
        assert!(url_3h.contains("btcusdt@kline_1h/"));
        let tf_2d = Timeframe::parse("2D").unwrap();
        let (_, url_2d) = binance_combined_stream_url(&btc, tf_2d).unwrap();
        assert!(url_2d.contains("btcusdt@kline_1d/"));

        let sui = InstrumentId::new("COINBASE:SUI-USD").unwrap();
        let (sui_sym, sui_url) = binance_combined_stream_url(&sui, Timeframe::H1).unwrap();
        assert_eq!(sui_sym, "SUIUSDT");
        assert!(sui_url.contains("suiusdt@bookTicker/suiusdt@aggTrade/suiusdt@kline_1h/suiusdt@depth20@100ms"));

        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        assert!(binance_combined_stream_url(&nvda, Timeframe::M15).is_none());
        assert!(start_live_ws_stream(nvda, Timeframe::M15).is_none());

        let fx = InstrumentId::new("FX:EURUSD").unwrap();
        assert!(start_live_ws_stream(fx, Timeframe::M15).is_none());
    }

    #[test]
    fn parses_binance_stream_book_ticker_kline_trade_and_depth_fixtures() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        let ticker_raw = r#"{
            "stream": "btcusdt@bookTicker",
            "data": {
                "u": 400900217,
                "s": "BTCUSDT",
                "b": "94410.20",
                "B": "3.125",
                "a": "94410.30",
                "A": "1.840"
            }
        }"#;
        let ticker_ev = parse_binance_stream_message(ticker_raw, &btc, Timeframe::M15).unwrap();
        assert!(matches!(ticker_ev, LiveStreamEvent::BookTicker { .. }));
        if let LiveStreamEvent::BookTicker {
            instrument,
            best_bid,
            best_bid_qty,
            best_ask,
            best_ask_qty,
            ..
        } = ticker_ev
        {
            assert_eq!(instrument, btc);
            assert!((best_bid - 94_410.20).abs() < 1e-6);
            assert!((best_bid_qty - 3.125).abs() < 1e-6);
            assert!((best_ask - 94_410.30).abs() < 1e-6);
            assert!((best_ask_qty - 1.840).abs() < 1e-6);
        }

        let kline_raw = r#"{
            "stream": "btcusdt@kline_15m",
            "data": {
                "e": "kline",
                "E": 1700000100000,
                "s": "BTCUSDT",
                "k": {
                    "t": 1700000000000,
                    "T": 1700000899999,
                    "s": "BTCUSDT",
                    "i": "15m",
                    "o": "94250.00",
                    "c": "94410.50",
                    "h": "94480.00",
                    "l": "94200.00",
                    "v": "82.375",
                    "x": true
                }
            }
        }"#;
        let kline_ev = parse_binance_stream_message(kline_raw, &btc, Timeframe::M15).unwrap();
        assert!(matches!(kline_ev, LiveStreamEvent::Kline { .. }));
        if let LiveStreamEvent::Kline {
            instrument,
            timeframe,
            bar,
            is_closed,
        } = kline_ev
        {
            assert_eq!(instrument, btc);
            assert_eq!(timeframe, Timeframe::M15);
            assert_eq!(bar.time_ms, 1_700_000_000_000);
            assert!((bar.open - 94_250.0).abs() < 1e-6);
            assert!((bar.high - 94_480.0).abs() < 1e-6);
            assert!((bar.low - 94_200.0).abs() < 1e-6);
            assert!((bar.close - 94_410.5).abs() < 1e-6);
            assert!((bar.volume - 82.375).abs() < 1e-6);
            assert!(is_closed);
        }

        let trade_raw = r#"{
            "stream": "btcusdt@aggTrade",
            "data": {
                "e": "aggTrade",
                "E": 1700000100125,
                "s": "BTCUSDT",
                "a": 55123456,
                "p": "94412.25",
                "q": "0.31500",
                "T": 1700000100120,
                "m": true
            }
        }"#;
        let trade_ev = parse_binance_stream_message(trade_raw, &btc, Timeframe::M15).unwrap();
        assert!(matches!(trade_ev, LiveStreamEvent::Trade { .. }));
        if let LiveStreamEvent::Trade { instrument, trade } = trade_ev {
            assert_eq!(instrument, btc);
            assert_eq!(trade.id, "55123456");
            assert!((trade.price - 94_412.25).abs() < 1e-6);
            assert!((trade.quantity - 0.315).abs() < 1e-6);
            assert!(trade.is_buyer_maker);
            assert_eq!(trade.timestamp_ms, 1_700_000_100_120);
            assert_eq!(trade.venue, "binance");
        }

        let depth_raw = r#"{
            "stream": "btcusdt@depth20@100ms",
            "data": {
                "lastUpdateId": 99001234,
                "bids": [
                    ["94410.00", "1.50"],
                    ["94409.50", "2.75"]
                ],
                "asks": [
                    ["94411.00", "0.90"],
                    ["94412.00", "3.10"]
                ]
            }
        }"#;
        let depth_ev = parse_binance_stream_message(depth_raw, &btc, Timeframe::M15).unwrap();
        assert!(matches!(depth_ev, LiveStreamEvent::Depth { .. }));
        if let LiveStreamEvent::Depth { instrument, book } = depth_ev {
            assert_eq!(instrument, btc);
            assert_eq!(book.venue.as_str(), "binance");
            assert!((book.fee_bps - 2.0).abs() < 1e-6);
            assert_eq!(book.latency_ms, 8);
            assert_eq!(book.bids.len(), 2);
            assert_eq!(book.asks.len(), 2);
            assert!((book.best_bid().unwrap().price - 94_410.0).abs() < 1e-6);
            assert!((book.best_ask().unwrap().price - 94_411.0).abs() < 1e-6);
        }

        assert!(parse_binance_stream_message("not-json", &btc, Timeframe::M15).is_none());
        assert!(
            parse_binance_stream_message(r#"{"stream":"unknown","data":{}}"#, &btc, Timeframe::M15)
                .is_none()
        );
    }

    #[test]
    fn drain_coalesced_collapses_bursts_preserving_extrema_and_drop_sets_stop() {
        let btc = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_observer = Arc::clone(&stop);
        let telemetry = Arc::new(StreamTelemetry::new());
        telemetry.set_connected(true, Some(18));
        telemetry.record_message();
        let handle = LiveStreamHandle {
            stop,
            rx,
            telemetry,
        };

        // Flood 80 trades + 3 bookTickers -> coalesced drain preserves exact H/L/Vol & caps tape to 32
        for i in 0..80_u32 {
            let px = 90_000.0 + f64::from(i) * 2.5;
            tx.send(LiveStreamEvent::Trade {
                instrument: btc.clone(),
                trade: LiveTradeTick {
                    id: format!("t-{i}"),
                    price: px,
                    quantity: 0.25,
                    is_buyer_maker: i % 2 == 0,
                    timestamp_ms: 1_700_000_000_000 + i64::from(i) * 5,
                    venue: "binance".to_owned(),
                },
            })
            .unwrap();
        }
        tx.send(LiveStreamEvent::BookTicker {
            instrument: btc.clone(),
            best_bid: 90_195.0,
            best_bid_qty: 1.0,
            best_ask: 90_195.5,
            best_ask_qty: 1.0,
            timestamp_ms: 1_700_000_001_000,
        })
        .unwrap();
        tx.send(LiveStreamEvent::BookTicker {
            instrument: btc.clone(),
            best_bid: 90_197.0,
            best_bid_qty: 2.0,
            best_ask: 90_197.5,
            best_ask_qty: 1.5,
            timestamp_ms: 1_700_000_001_050,
        })
        .unwrap();

        let batch = handle.drain_coalesced();
        assert_eq!(batch.drained_count, 82);
        assert_eq!(batch.trades.len(), MAX_COALESCED_TAPE_TRADES);
        assert_eq!(batch.trades.last().unwrap().1.id, "t-79");
        let summary = batch.trade_summary.expect("expected trade summary");
        assert_eq!(summary.trade_count, 80);
        assert!((summary.low - 90_000.0).abs() < 1e-6);
        assert!((summary.high - (90_000.0 + 79.0 * 2.5)).abs() < 1e-6);
        assert!((summary.close - (90_000.0 + 79.0 * 2.5)).abs() < 1e-6);
        assert!((summary.total_volume - 20.0).abs() < 1e-6);
        let (_, bid, _, ask, _, _) = batch.latest_book_ticker.expect("expected latest ticker");
        assert!((bid - 90_197.0).abs() < 1e-6);
        assert!((ask - 90_197.5).abs() < 1e-6);
        assert!(handle.drain_coalesced().is_empty());

        let stats = handle.stats();
        assert!(stats.connected);
        assert_eq!(stats.wire_latency_ms, 18);
        assert_eq!(stats.total_messages, 1);

        assert!(!stop_observer.load(Ordering::Acquire));
        drop(handle);
        assert!(stop_observer.load(Ordering::Acquire));
    }

    #[test]
    fn parses_real_bybit_okx_and_kraken_v2_ws_frames_with_true_venue_tags() {
        let btc_usdt = InstrumentId::new("BINANCE:BTCUSDT").unwrap();

        // 1. Bybit snapshot + delta + publicTrade
        let mut bybit_book = LocalBookState::default();
        let bybit_snap = r#"{
            "topic": "orderbook.50.BTCUSDT",
            "type": "snapshot",
            "ts": 1700000001000,
            "data": {
                "s": "BTCUSDT",
                "b": [["95000.0", "1.50"], ["94999.0", "2.00"]],
                "a": [["95001.0", "0.80"], ["95002.0", "1.20"]]
            }
        }"#;
        let evs = parse_bybit_stream_message(bybit_snap, &btc_usdt, &mut bybit_book);
        assert_eq!(evs.len(), 1);
        if let Some(LiveStreamEvent::Depth { book, .. }) = evs.first() {
            assert_eq!(book.venue.as_str(), "bybit");
            assert_eq!(book.quote_currency.as_deref(), Some("USDT"));
            assert!((book.best_bid().unwrap().price - 95_000.0).abs() < 1e-6);
            assert!((book.best_ask().unwrap().price - 95_001.0).abs() < 1e-6);
        } else {
            panic!("expected Bybit depth snapshot");
        }
        // Delta deletes 95000.0 bid and adds 95000.5 bid
        let bybit_delta = r#"{
            "topic": "orderbook.50.BTCUSDT",
            "type": "delta",
            "ts": 1700000001100,
            "data": { "b": [["95000.0", "0"], ["95000.5", "0.90"]], "a": [] }
        }"#;
        let evs2 = parse_bybit_stream_message(bybit_delta, &btc_usdt, &mut bybit_book);
        if let Some(LiveStreamEvent::Depth { book, .. }) = evs2.first() {
            assert!((book.best_bid().unwrap().price - 95_000.5).abs() < 1e-6);
            assert_eq!(book.bids.len(), 2);
        } else {
            panic!("expected Bybit delta depth");
        }
        let bybit_trade = r#"{
            "topic": "publicTrade.BTCUSDT",
            "ts": 1700000001200,
            "data": [{"T": 1700000001190, "s": "BTCUSDT", "S": "Sell", "v": "0.42", "p": "95000.5", "i": "bb-1"}]
        }"#;
        let tev = parse_bybit_stream_message(bybit_trade, &btc_usdt, &mut bybit_book);
        assert_eq!(tev.len(), 1);
        if let Some(LiveStreamEvent::Trade { trade, .. }) = tev.first() {
            assert_eq!(trade.venue, "bybit");
            assert!(trade.is_buyer_maker);
            assert!((trade.quantity - 0.42).abs() < 1e-6);
        } else {
            panic!("expected Bybit trade");
        }

        // 2. OKX books5 + trades
        let mut okx_book = LocalBookState::default();
        let okx_msg = r#"{
            "arg": { "channel": "books5", "instId": "BTC-USDT" },
            "data": [{
                "bids": [["95000.2", "1.10", "0", "2"]],
                "asks": [["95001.2", "0.75", "0", "1"]],
                "ts": "1700000002000"
            }]
        }"#;
        let okx_evs = parse_okx_stream_message(okx_msg, &btc_usdt, &mut okx_book);
        assert_eq!(okx_evs.len(), 1);
        if let Some(LiveStreamEvent::Depth { book, .. }) = okx_evs.first() {
            assert_eq!(book.venue.as_str(), "okx");
            assert_eq!(book.quote_currency.as_deref(), Some("USDT"));
            assert!((book.best_bid().unwrap().price - 95_000.2).abs() < 1e-6);
        } else {
            panic!("expected OKX depth");
        }
        let okx_trade = r#"{
            "arg": { "channel": "trades", "instId": "BTC-USDT" },
            "data": [{ "tradeId": "okx-7", "px": "95001.0", "sz": "0.18", "side": "buy", "ts": "1700000002100" }]
        }"#;
        let okx_tevs = parse_okx_stream_message(okx_trade, &btc_usdt, &mut okx_book);
        if let Some(LiveStreamEvent::Trade { trade, .. }) = okx_tevs.first() {
            assert_eq!(trade.venue, "okx");
            assert!(!trade.is_buyer_maker);
        } else {
            panic!("expected OKX trade");
        }

        // 3. Kraken v2 book + trade (enforcing USDT vs USD quote separation!)
        let mut kraken_book = LocalBookState::default();
        let kraken_wrong_quote = r#"{
            "channel": "book",
            "type": "snapshot",
            "data": [{
                "symbol": "BTC/USD",
                "bids": [{ "price": 94950.0, "qty": 1.0 }],
                "asks": [{ "price": 94960.0, "qty": 1.0 }]
            }]
        }"#;
        assert!(
            parse_kraken_v2_stream_message(kraken_wrong_quote, &btc_usdt, &mut kraken_book).is_empty(),
            "Kraken BTC/USD must be rejected on BINANCE:BTCUSDT"
        );
        let kraken_ok = r#"{
            "channel": "book",
            "type": "snapshot",
            "data": [{
                "symbol": "BTC/USDT",
                "bids": [{ "price": 95000.1, "qty": 0.65 }],
                "asks": [{ "price": 95001.5, "qty": 0.90 }],
                "timestamp": "2026-12-19T12:00:00.250Z"
            }]
        }"#;
        let k_evs = parse_kraken_v2_stream_message(kraken_ok, &btc_usdt, &mut kraken_book);
        assert_eq!(k_evs.len(), 1);
        if let Some(LiveStreamEvent::Depth { book, .. }) = k_evs.first() {
            assert_eq!(book.venue.as_str(), "kraken");
            assert_eq!(book.quote_currency.as_deref(), Some("USDT"));
            assert!((book.best_bid().unwrap().price - 95_000.1).abs() < 1e-6);
        } else {
            panic!("expected Kraken v2 depth");
        }
        let kraken_trade = r#"{
            "channel": "trade",
            "type": "update",
            "data": [{
                "symbol": "BTC/USDT",
                "side": "sell",
                "price": 95000.1,
                "qty": 0.33,
                "trade_id": 445566,
                "timestamp": "2026-12-19T12:00:01.000Z"
            }]
        }"#;
        let k_tevs = parse_kraken_v2_stream_message(kraken_trade, &btc_usdt, &mut kraken_book);
        if let Some(LiveStreamEvent::Trade { trade, .. }) = k_tevs.first() {
            assert_eq!(trade.venue, "kraken");
            assert!(trade.is_buyer_maker);
            assert_eq!(trade.id, "445566");
        } else {
            panic!("expected Kraken v2 trade");
        }
    }
}
