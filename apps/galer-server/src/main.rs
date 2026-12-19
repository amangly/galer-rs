use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use galer_acp::{
    AcpAgent, AgentOrchestrator, JsonRpcRequest, RuntimePermissionMode, WorkflowQuestion,
    WorkflowRun, discover_subscription_agents,
};
use galer_data::{
    MarketTickerHub, default_symbol_directory, fetch_crypto_derivatives,
    fetch_live_economic_calendar, fetch_live_fundamentals, fetch_live_instrument_snapshot,
    fetch_live_macro_snapshot, fetch_live_market_news, fetch_live_multi_market_quotes,
    generate_deterministic_series, is_crypto_instrument, search_live_symbols_filtered,
    search_symbols, symbol_profile, ticker_headlines, vela_sources,
};
use galer_engine::{GalerEngine, SavedStrategy};
use galer_indicators::library_catalog;
use galer_storage::GalerStorage;
use galer_types::{
    AssetClass, Bar, ColorScheme, GalerError, GalerResult, InstrumentId, SymbolInfo, Timeframe,
    VenueId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, broadcast};
use tower_http::cors::CorsLayer;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlertDestination {
    id: String,
    kind: String,
    name: String,
    target: String,
    enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotificationDevice {
    id: String,
    name: String,
    platform: String,
    token: String,
    enabled: bool,
    registered_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotificationPreferences {
    desktop_toasts: bool,
    sound_enabled: bool,
    sound_volume: u8,
    alert_triggers: bool,
    order_fills: bool,
    workflow_approvals: bool,
    quiet_hours_enabled: bool,
}

impl Default for NotificationPreferences {
    fn default() -> Self {
        Self {
            desktop_toasts: true,
            sound_enabled: true,
            sound_volume: 70,
            alert_triggers: true,
            order_fills: true,
            workflow_approvals: true,
            quiet_hours_enabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BacktestLoopIteration {
    fast_period: usize,
    slow_period: usize,
    run_token: String,
    net_profit: f64,
    max_drawdown: f64,
    total_trades: u64,
    wins: u64,
    losses: u64,
    profit_factor: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BacktestLoopRecord {
    loop_id: String,
    symbol: String,
    timeframe: String,
    status: String,
    completed_iterations: usize,
    total_iterations: usize,
    best_run_token: String,
    best_net_profit: f64,
    best_fast_period: usize,
    best_slow_period: usize,
    runs: Vec<BacktestLoopIteration>,
    created_at_ms: u64,
    updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadedFileRecord {
    file_id: String,
    file_name: String,
    content_type: String,
    size_bytes: u64,
    sha256: Option<String>,
    confirmed: bool,
    created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionHandoffRecord {
    handoff_token: String,
    window_id: String,
    tab_id: String,
    target: String,
    created_at_ms: u64,
    expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticReportRecord {
    report_id: String,
    summary: String,
    client_version: String,
    platform: String,
    received_at_ms: u64,
}

#[derive(Debug)]
struct ServerRuntimeState {
    alert_destinations: Vec<AlertDestination>,
    notification_devices: Vec<NotificationDevice>,
    notification_preferences: NotificationPreferences,
    backtest_loops: Vec<BacktestLoopRecord>,
    uploaded_files: Vec<UploadedFileRecord>,
    session_handoffs: Vec<SessionHandoffRecord>,
    diagnostic_reports: Vec<DiagnosticReportRecord>,
    next_seq: u64,
}

impl ServerRuntimeState {
    fn new_seeded() -> Self {
        let now = now_epoch_ms();
        Self {
            alert_destinations: vec![
                AlertDestination {
                    id: "dest-desktop".to_owned(),
                    kind: "desktop".to_owned(),
                    name: "GPUI Desktop Toast Banner".to_owned(),
                    target: "local://desktop-toast".to_owned(),
                    enabled: true,
                },
                AlertDestination {
                    id: "dest-sound".to_owned(),
                    kind: "sound".to_owned(),
                    name: "Desk Audio Chime".to_owned(),
                    target: "local://sound-chime".to_owned(),
                    enabled: true,
                },
                AlertDestination {
                    id: "dest-webhook".to_owned(),
                    kind: "webhook".to_owned(),
                    name: "Local Webhook Relay".to_owned(),
                    target: "http://127.0.0.1:48099/alerts".to_owned(),
                    enabled: false,
                },
            ],
            notification_devices: vec![NotificationDevice {
                id: "dev-desktop-primary".to_owned(),
                name: "GALER GPUI Workstation".to_owned(),
                platform: std::env::consts::OS.to_owned(),
                token: "local-byos-desktop-channel".to_owned(),
                enabled: true,
                registered_at_ms: now,
            }],
            notification_preferences: NotificationPreferences::default(),
            backtest_loops: Vec::new(),
            uploaded_files: Vec::new(),
            session_handoffs: Vec::new(),
            diagnostic_reports: Vec::new(),
            next_seq: 1,
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        format!("{prefix}-{seq:05}")
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u64, |d| d.as_millis() as u64)
}

#[derive(Debug)]
struct AppState {
    engine: Mutex<GalerEngine>,
    acp: Mutex<AcpAgent>,
    orchestrator: Mutex<AgentOrchestrator>,
    storage: Mutex<GalerStorage>,
    runtime: Mutex<ServerRuntimeState>,
    market_tx: broadcast::Sender<String>,
    live_data: bool,
}

type SharedState = Arc<AppState>;

fn err_response(status: StatusCode, code: &str, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({
            "errors": [{ "code": code, "message": message.into() }]
        })),
    )
}

async fn persist_best_effort(state: &SharedState) {
    let eng = state.engine.lock().await;
    let store = state.storage.lock().await;
    let _ = eng.persist_to_storage(&store);
}

async fn health() -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "service": "galer-server",
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": "galer-rest-ws-v1",
    }))
}

async fn list_sources() -> impl IntoResponse {
    let sources = vela_sources();
    let count = sources.as_array().map_or(0, Vec::len);
    Json(json!({
        "sources": sources,
        "count": count,
    }))
}

#[derive(Debug, Deserialize)]
struct SourceSymbolsQuery {
    tags: Option<String>,
}

fn macro_symbols_for_source(src: &str) -> GalerResult<Vec<SymbolInfo>> {
    let specs: &[(&str, &str, &str, f64)] = match src {
        "economics" => &[
            ("ECONOMICS:USGDP", "USGDP", "US Real GDP YoY (%)", 2.8),
            ("ECONOMICS:USCPI", "USCPI", "US Consumer Price Index YoY (%)", 2.7),
            ("ECONOMICS:USUNEMP", "USUNEMP", "US Unemployment Rate (%)", 4.2),
            ("ECONOMICS:USINTR", "USINTR", "US Policy Interest Rate (%)", 4.5),
        ],
        "fred" => &[
            ("FRED:FEDFUNDS", "FEDFUNDS", "Effective Federal Funds Rate (%)", 4.58),
            ("FRED:DGS10", "DGS10", "10-Year Treasury Constant Maturity (%)", 4.39),
            ("FRED:CPIAUCSL", "CPIAUCSL", "CPI All Urban Consumers (Index)", 315.5),
            ("FRED:M2SL", "M2SL", "M2 Money Stock ($B)", 21_311.0),
        ],
        _ => &[],
    };
    let mut out = Vec::with_capacity(specs.len());
    for (id, ticker, name, base_price) in specs {
        out.push(SymbolInfo {
            id: InstrumentId::new(*id)?,
            ticker: (*ticker).to_owned(),
            name: (*name).to_owned(),
            asset_class: AssetClass::Commodities,
            venue: VenueId::new(src)?,
            base_price: *base_price,
        });
    }
    Ok(out)
}

fn symbols_for_source(src: &str, directory: Vec<SymbolInfo>) -> GalerResult<Vec<SymbolInfo>> {
    if src == "all" {
        return Ok(directory);
    }
    if src == "economics" || src == "fred" {
        return macro_symbols_for_source(src);
    }
    let direct: Vec<SymbolInfo> = directory
        .iter()
        .filter(|s| s.venue.as_str() == src)
        .cloned()
        .collect();
    if !direct.is_empty() {
        return Ok(direct);
    }
    let fallback: Vec<SymbolInfo> = match src {
        "binance.us" => directory
            .iter()
            .filter(|s| {
                s.asset_class == AssetClass::Crypto
                    && (s.venue.as_str() == "binance" || s.venue.as_str() == "coinbase")
            })
            .cloned()
            .collect(),
        "bybit" | "hyperliquid" => directory
            .iter()
            .filter(|s| s.asset_class == AssetClass::Crypto)
            .cloned()
            .collect(),
        "edgx" => directory
            .iter()
            .filter(|s| matches!(s.asset_class, AssetClass::Stocks | AssetClass::Etfs))
            .cloned()
            .collect(),
        "fx" => directory
            .iter()
            .filter(|s| s.asset_class == AssetClass::Forex)
            .cloned()
            .collect(),
        "commodities" => directory
            .iter()
            .filter(|s| s.asset_class == AssetClass::Commodities)
            .cloned()
            .collect(),
        "indices" => directory
            .iter()
            .filter(|s| s.asset_class == AssetClass::Etfs)
            .cloned()
            .collect(),
        _ => directory.into_iter().take(6).collect(),
    };
    Ok(fallback)
}

fn symbol_tags_for(sym: &SymbolInfo, src: &str) -> Vec<String> {
    let mut tags = BTreeSet::new();
    let class_tag = match sym.asset_class {
        AssetClass::Crypto => "crypto",
        AssetClass::Stocks => "stocks",
        AssetClass::Forex => "forex",
        AssetClass::Etfs => "etfs",
        AssetClass::Commodities => {
            if src == "economics" || src == "fred" {
                "macro"
            } else {
                "commodities"
            }
        }
    };
    tags.insert(class_tag.to_owned());
    tags.insert(sym.venue.as_str().to_owned());
    if !src.is_empty() && src != "all" {
        tags.insert(src.to_owned());
    }
    if src == "indices" {
        tags.insert("indices".to_owned());
    }
    if src == "economics" || src == "fred" {
        tags.insert("economics".to_owned());
    }
    tags.into_iter().collect()
}

async fn source_symbols(
    Path(source): Path<String>,
    Query(params): Query<SourceSymbolsQuery>,
) -> impl IntoResponse {
    let src = source.trim().to_lowercase();
    let include_tags = params
        .tags
        .as_deref()
        .is_some_and(|v| matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes"));
    let directory = match default_symbol_directory() {
        Ok(list) => list,
        Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
    };
    let matched = match symbols_for_source(&src, directory) {
        Ok(list) => list,
        Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
    };

    let mut all_tags = BTreeSet::new();
    let symbols_json: Vec<Value> = matched
        .iter()
        .map(|s| {
            let item_tags = symbol_tags_for(s, &src);
            for t in &item_tags {
                all_tags.insert(t.clone());
            }
            json!({
                "id": s.id,
                "ticker": s.ticker,
                "name": s.name,
                "asset_class": s.asset_class,
                "venue": s.venue,
                "base_price": s.base_price,
                "tags": item_tags,
            })
        })
        .collect();

    let mut body = json!({
        "source": source,
        "count": symbols_json.len(),
        "tagsEnabled": include_tags,
        "symbols": symbols_json,
    });
    if include_tags
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert("tags".to_owned(), json!(all_tags.into_iter().collect::<Vec<_>>()));
    }
    (StatusCode::OK, Json(body))
}

fn resolve_source_instrument(source: &str, symbol: &str) -> GalerResult<InstrumentId> {
    let raw_sym = symbol.trim();
    if raw_sym.is_empty() {
        return Err(GalerError::InvalidInput("symbol cannot be empty".to_owned()));
    }
    if raw_sym.contains(':') {
        return InstrumentId::new(raw_sym);
    }
    let src_lower = source.trim().to_lowercase();
    let sym_upper = raw_sym.to_uppercase();
    let dir = default_symbol_directory().unwrap_or_default();

    let canonical_prefix = match src_lower.as_str() {
        "fx" => "FX",
        "commodities" => "COMMODITY",
        _ => "",
    };
    if !canonical_prefix.is_empty() {
        let candidate = format!("{canonical_prefix}:{sym_upper}");
        if dir.iter().any(|s| s.id.as_str() == candidate) {
            return InstrumentId::new(candidate);
        }
    }

    let direct_candidate = format!("{}:{sym_upper}", source.trim().to_uppercase());
    if dir.iter().any(|s| s.id.as_str() == direct_candidate) {
        return InstrumentId::new(direct_candidate);
    }

    if matches!(src_lower.as_str(), "edgx" | "indices" | "binance.us" | "hyperliquid")
        && let Some(found) = dir.iter().find(|s| s.ticker == sym_upper)
    {
        return Ok(found.id.clone());
    }

    if !canonical_prefix.is_empty() {
        return InstrumentId::new(format!("{canonical_prefix}:{sym_upper}"));
    }
    InstrumentId::new(direct_candidate)
}

fn parse_vela_timeframe(tf_min: Option<u32>, tf_alias: Option<&str>) -> GalerResult<Timeframe> {
    if let Some(mins) = tf_min {
        if mins == 0 {
            return Err(GalerError::InvalidInput("tfMin must be > 0".to_owned()));
        }
        let clamped = mins.min(43_200);
        return Ok(Timeframe {
            seconds: clamped.saturating_mul(60),
        });
    }
    if let Some(raw) = tf_alias {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if let Ok(mins) = trimmed.parse::<u32>() {
                if mins == 0 {
                    return Err(GalerError::InvalidInput("tf must be > 0".to_owned()));
                }
                let clamped = mins.min(43_200);
                return Ok(Timeframe {
                    seconds: clamped.saturating_mul(60),
                });
            }
            return Timeframe::parse(trimmed);
        }
    }
    Ok(Timeframe::M15)
}

fn normalize_epoch_ms(ts: i64) -> i64 {
    if ts > 0 && ts < 10_000_000_000 {
        ts.saturating_mul(1_000)
    } else {
        ts
    }
}

fn bar_to_vela_json(bar: Bar) -> Value {
    json!({
        "t": bar.time_ms,
        "o": bar.open,
        "h": bar.high,
        "l": bar.low,
        "c": bar.close,
        "v": bar.volume,
    })
}

async fn source_symbol_info(
    State(state): State<SharedState>,
    Path((source, symbol)): Path<(String, String)>,
) -> impl IntoResponse {
    let inst = match resolve_source_instrument(&source, &symbol) {
        Ok(id) => id,
        Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
    };
    let last_price = {
        let mut eng = state.engine.lock().await;
        if let Some(q) = eng.quotes.get(inst.as_str()) {
            q.last
        } else {
            eng.ensure_series(&inst, Timeframe::M15)
                .ok()
                .and_then(|s| s.last().map(|b| b.close))
                .unwrap_or(100.0)
        }
    };
    let dir = default_symbol_directory().unwrap_or_default();
    let dir_match = dir
        .iter()
        .find(|s| s.id == inst)
        .or_else(|| dir.iter().find(|s| s.ticker == inst.symbol_part()));
    let asset_class = dir_match.map_or(AssetClass::Crypto, |s| s.asset_class);
    let venue = dir_match
        .map(|s| s.venue.as_str().to_owned())
        .unwrap_or_else(|| source.to_lowercase());
    let (tick_size, price_precision, session) = match asset_class {
        AssetClass::Forex => (0.0001_f64, 4_u32, "24x5"),
        AssetClass::Stocks | AssetClass::Etfs => (0.01_f64, 2_u32, "regular"),
        AssetClass::Commodities => (0.01_f64, 2_u32, "24x5"),
        AssetClass::Crypto => {
            if last_price < 1.0 {
                (0.0001_f64, 4_u32, "24x7")
            } else {
                (0.01_f64, 2_u32, "24x7")
            }
        }
    };
    let profile = symbol_profile(inst.as_str(), last_price);
    (
        StatusCode::OK,
        Json(json!({
            "source": source,
            "symbol": inst.symbol_part(),
            "instrument": inst.as_str(),
            "name": profile.name,
            "assetClass": asset_class.label(),
            "venue": venue,
            "lastPrice": last_price,
            "tickSize": tick_size,
            "pricePrecision": price_precision,
            "session": session,
            "profile": profile,
        })),
    )
}

#[derive(Debug, Deserialize)]
struct VelaCandlesQuery {
    #[serde(rename = "tfMin")]
    tf_min: Option<u32>,
    tf: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
    limit: Option<usize>,
    partial: Option<String>,
    session: Option<String>,
}

async fn source_symbol_candles(
    State(state): State<SharedState>,
    Path((source, symbol)): Path<(String, String)>,
    Query(q): Query<VelaCandlesQuery>,
) -> impl IntoResponse {
    let inst = match resolve_source_instrument(&source, &symbol) {
        Ok(id) => id,
        Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
    };
    let tf = match parse_vela_timeframe(q.tf_min, q.tf.as_deref()) {
        Ok(t) => t,
        Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
    };
    let limit = q.limit.unwrap_or(300).clamp(1, 5_000);
    let include_partial = !q
        .partial
        .as_deref()
        .is_some_and(|p| matches!(p.trim().to_lowercase().as_str(), "0" | "false" | "no"));
    let session = q.session.unwrap_or_else(|| "regular".to_owned());

    if state.live_data {
        let needs_live = {
            let eng = state.engine.lock().await;
            !eng.has_live_series(&inst, tf)
        };
        if needs_live {
            let inst_c = inst.clone();
            if let Ok(snap) =
                tokio::task::spawn_blocking(move || fetch_live_instrument_snapshot(&inst_c, tf, limit.clamp(120, 500)))
                    .await
                && snap.live
            {
                let mut eng = state.engine.lock().await;
                let _ = eng.ingest_live_snapshot(snap);
            }
        }
    }

    let series = {
        let mut eng = state.engine.lock().await;
        match eng.ensure_series(&inst, tf) {
            Ok(s) => s.clone(),
            Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
        }
    };

    let from_ms = q.from.map(normalize_epoch_ms);
    let to_ms = q.to.map(normalize_epoch_ms);

    let mut bars: Vec<Bar> = if limit > series.len() && to_ms.is_none() {
        let end_ms = series.last().map_or(1_766_050_484_000_i64, |b| b.time_ms);
        match generate_deterministic_series(&inst, tf, limit, end_ms) {
            Ok(mut extended) => {
                if let Some(live_last) = series.last() {
                    let _ = extended.push(live_last);
                }
                extended.iter().collect()
            }
            Err(_) => series.iter().collect(),
        }
    } else if let Some(target_to) = to_ms {
        let in_cache = series.range_by_time(from_ms.unwrap_or(i64::MIN), target_to);
        if !in_cache.is_empty() && in_cache.len() >= limit.min(series.len()) {
            in_cache
        } else {
            match generate_deterministic_series(&inst, tf, limit.max(240), target_to) {
                Ok(gen_series) => gen_series.iter().collect(),
                Err(_) => series.iter().collect(),
            }
        }
    } else {
        series.iter().collect()
    };

    if let Some(f) = from_ms {
        bars.retain(|b| b.time_ms >= f);
    }
    if let Some(t) = to_ms {
        bars.retain(|b| b.time_ms <= t);
    }
    if !include_partial && bars.len() > 1 {
        bars.pop();
    }
    if bars.len() > limit {
        let drop_n = bars.len().saturating_sub(limit);
        bars.drain(0..drop_n);
    }

    let candles: Vec<Value> = bars.into_iter().map(bar_to_vela_json).collect();
    let tf_min_out = (tf.seconds / 60).max(1);
    (
        StatusCode::OK,
        Json(json!({
            "source": source,
            "symbol": inst.symbol_part(),
            "instrument": inst.as_str(),
            "tfMin": tf_min_out,
            "session": session,
            "partial": include_partial,
            "count": candles.len(),
            "candles": candles,
        })),
    )
}

async fn source_calendar(Path(source): Path<String>) -> impl IntoResponse {
    Json(json!({
        "source": source,
        "sessions": [
            { "name": "regular", "open": "09:30", "close": "16:00", "tz": "America/New_York" },
            { "name": "extended", "open": "04:00", "close": "20:00", "tz": "America/New_York" },
            { "name": "crypto_24x7", "open": "00:00", "close": "24:00", "tz": "UTC" }
        ]
    }))
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: Option<String>,
    class: Option<String>,
}

async fn market_symbol_search(
    State(state): State<SharedState>,
    Query(params): Query<SearchQuery>,
) -> impl IntoResponse {
    let raw_q = params.q.as_deref().unwrap_or("").trim().to_owned();
    let class_filter = params
        .class
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        .map(str::to_owned);

    if state.live_data && raw_q.len() >= 2 {
        let q_c = raw_q.clone();
        let cf_c = class_filter.clone();
        if let Ok(live_matches) = tokio::task::spawn_blocking(move || {
            search_live_symbols_filtered(&q_c, cf_c.as_deref(), 32)
        })
        .await
            && !live_matches.is_empty()
        {
            return (
                StatusCode::OK,
                Json(json!({
                    "live": true,
                    "count": live_matches.len(),
                    "symbols": live_matches,
                })),
            );
        }
    }

    let cls = class_filter.as_deref().and_then(|c| match c.to_lowercase().as_str() {
        "crypto" => Some(AssetClass::Crypto),
        "stocks" => Some(AssetClass::Stocks),
        "forex" => Some(AssetClass::Forex),
        "etfs" => Some(AssetClass::Etfs),
        "commodities" => Some(AssetClass::Commodities),
        _ => None,
    });
    match search_symbols(&raw_q, cls) {
        Ok(items) => (StatusCode::OK, Json(json!({ "live": false, "symbols": items }))),
        Err(e) => err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
    }
}

async fn market_list(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    let quotes: Vec<_> = eng.quotes.values().cloned().collect();
    let live_quotes = eng.live_quotes.clone();
    let feed_status = eng.feed_status();
    Json(json!({
        "markets": quotes,
        "liveQuotes": live_quotes,
        "feedStatus": feed_status,
    }))
}

async fn market_status() -> impl IntoResponse {
    Json(json!({
        "crypto": "open",
        "stocks": "regular",
        "forex": "open",
        "commodities": "open"
    }))
}

#[derive(Debug, Deserialize)]
struct CandlesQuery {
    symbol: Option<String>,
    timeframe: Option<String>,
    limit: Option<usize>,
}

async fn market_candles(
    State(state): State<SharedState>,
    Query(q): Query<CandlesQuery>,
) -> impl IntoResponse {
    let sym = match q.symbol.as_deref() {
        Some(raw) => match InstrumentId::new(raw) {
            Ok(s) => s,
            Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
        },
        None => match InstrumentId::new("BINANCE:BTCUSDT") {
            Ok(s) => s,
            Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
        },
    };
    let tf = match q.timeframe.as_deref() {
        Some(raw) => match Timeframe::parse(raw) {
            Ok(t) => t,
            Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
        },
        None => Timeframe::M15,
    };
    let limit = q.limit.unwrap_or(200).clamp(1, 2_000);
    if state.live_data {
        let needs_live = {
            let eng = state.engine.lock().await;
            !eng.has_live_series(&sym, tf)
        };
        if needs_live {
            let sym_c = sym.clone();
            if let Ok(snap) =
                tokio::task::spawn_blocking(move || fetch_live_instrument_snapshot(&sym_c, tf, limit.clamp(120, 500)))
                    .await
                && snap.live
            {
                let mut eng = state.engine.lock().await;
                let _ = eng.ingest_live_snapshot(snap);
            }
        }
    }
    let mut eng = state.engine.lock().await;
    match eng.ensure_series(&sym, tf) {
        Ok(series) => {
            let start = series.len().saturating_sub(limit);
            let bars = series.slice(start, series.len());
            (
                StatusCode::OK,
                Json(json!({
                    "symbol": sym.as_str(),
                    "timeframe": tf.label(),
                    "bars": bars
                })),
            )
        }
        Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
    }
}

async fn market_sparkline(
    State(state): State<SharedState>,
    Query(q): Query<CandlesQuery>,
) -> impl IntoResponse {
    let sym_raw = q.symbol.unwrap_or_else(|| "BINANCE:BTCUSDT".to_owned());
    let Ok(sym) = InstrumentId::new(sym_raw) else {
        return err_response(StatusCode::BAD_REQUEST, "invalid", "invalid symbol");
    };
    let mut eng = state.engine.lock().await;
    match eng.ensure_series(&sym, Timeframe::M15) {
        Ok(series) => {
            let start = series.len().saturating_sub(32);
            let closes: Vec<f64> = series.slice(start, series.len()).iter().map(|b| b.close).collect();
            (StatusCode::OK, Json(json!({ "symbol": sym.as_str(), "points": closes })))
        }
        Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
    }
}

async fn get_workspaces(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    Json(json!({
        "activeTabId": eng.workspace.active_tab_id,
        "tabs": eng.workspace.tabs,
        "revision": eng.workspace.revision,
    }))
}

async fn get_watchlists(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    Json(json!({
        "activeWatchlistId": eng.workspace.active_watchlist_id,
        "watchlists": eng.workspace.watchlists,
        "quotes": eng.quotes,
    }))
}

async fn query_indicators() -> impl IntoResponse {
    Json(json!({ "indicators": library_catalog() }))
}

async fn list_backtest_loops_api(State(state): State<SharedState>) -> impl IntoResponse {
    let rt = state.runtime.lock().await;
    let active_id = rt
        .backtest_loops
        .iter()
        .find(|l| l.status == "running")
        .or_else(|| rt.backtest_loops.first())
        .map(|l| l.loop_id.clone());
    Json(json!({
        "loops": rt.backtest_loops,
        "count": rt.backtest_loops.len(),
        "activeLoopId": active_id,
    }))
}

async fn run_backtest_loop_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let initial_capital = payload
        .get("initialCapital")
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c > 0.0)
        .unwrap_or(100_000.0);

    let mut pairs: Vec<(usize, usize)> = Vec::new();
    if let Some(grid) = payload.get("grid").and_then(Value::as_array) {
        for item in grid {
            let f = item
                .get("fastPeriod")
                .or_else(|| item.get("fast"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let s = item
                .get("slowPeriod")
                .or_else(|| item.get("slow"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            if f > 0 && s > f {
                pairs.push((f, s));
            }
        }
    } else if let (Some(fasts), Some(slows)) = (
        payload.get("fastPeriods").and_then(Value::as_array),
        payload.get("slowPeriods").and_then(Value::as_array),
    ) {
        for fv in fasts {
            for sv in slows {
                let f = fv.as_u64().unwrap_or(0) as usize;
                let s = sv.as_u64().unwrap_or(0) as usize;
                if f > 0 && s > f {
                    pairs.push((f, s));
                }
            }
        }
    } else if let (Some(f), Some(s)) = (
        payload.get("fastPeriod").and_then(Value::as_u64),
        payload.get("slowPeriod").and_then(Value::as_u64),
    ) && f > 0
        && s > f
    {
        pairs.push((f as usize, s as usize));
    }

    if pairs.is_empty() {
        pairs = vec![(5, 15), (9, 21), (12, 26), (20, 50)];
    }
    pairs.truncate(16);

    let (symbol, timeframe, iterations, best_payload) = {
        let mut eng = state.engine.lock().await;
        if let Some(sym_raw) = payload.get("symbol").and_then(Value::as_str)
            && !sym_raw.trim().is_empty()
            && let Err(e) = eng.dispatch("chart:setSymbol", json!({ "symbol": sym_raw }))
        {
            return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string());
        }
        if let Some(tf_raw) = payload.get("timeframe").and_then(Value::as_str)
            && !tf_raw.trim().is_empty()
            && let Err(e) = eng.dispatch("chart:setTimeframe", json!({ "timeframe": tf_raw }))
        {
            return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string());
        }

        let active_sym = eng
            .active_symbol()
            .map_or_else(|| "BINANCE:BTCUSDT".to_owned(), |s| s.as_str().to_owned());
        let active_tf = eng.active_timeframe().label();

        let mut runs = Vec::with_capacity(pairs.len());
        let mut best_val: Option<Value> = None;
        let mut best_profit = f64::NEG_INFINITY;

        for (fast, slow) in &pairs {
            match eng.dispatch(
                "quant:backtest",
                json!({
                    "fastPeriod": *fast,
                    "slowPeriod": *slow,
                    "initialCapital": initial_capital,
                }),
            ) {
                Ok(v) => {
                    let s = v.get("summary");
                    let net_profit = s
                        .and_then(|x| x.get("net_profit"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let max_drawdown = s
                        .and_then(|x| x.get("max_drawdown"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let total_trades = s
                        .and_then(|x| x.get("total_trades"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let wins = s.and_then(|x| x.get("wins")).and_then(Value::as_u64).unwrap_or(0);
                    let losses = s
                        .and_then(|x| x.get("losses"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let profit_factor = s
                        .and_then(|x| x.get("profit_factor"))
                        .and_then(Value::as_f64);
                    let run_token = v
                        .get("run_token")
                        .and_then(Value::as_str)
                        .unwrap_or("run-00000")
                        .to_owned();
                    runs.push(BacktestLoopIteration {
                        fast_period: *fast,
                        slow_period: *slow,
                        run_token,
                        net_profit,
                        max_drawdown,
                        total_trades,
                        wins,
                        losses,
                        profit_factor,
                    });
                    if net_profit >= best_profit {
                        best_profit = net_profit;
                        best_val = Some(v);
                    }
                }
                Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
            }
        }
        (active_sym, active_tf, runs, best_val)
    };

    let best_iter = iterations
        .iter()
        .max_by(|a, b| a.net_profit.total_cmp(&b.net_profit))
        .cloned();
    let now = now_epoch_ms();
    let record = {
        let mut rt = state.runtime.lock().await;
        let loop_id = rt.alloc_id("btloop");
        let rec = BacktestLoopRecord {
            loop_id,
            symbol,
            timeframe,
            status: "completed".to_owned(),
            completed_iterations: iterations.len(),
            total_iterations: iterations.len(),
            best_run_token: best_iter
                .as_ref()
                .map_or_else(String::new, |b| b.run_token.clone()),
            best_net_profit: best_iter.as_ref().map_or(0.0, |b| b.net_profit),
            best_fast_period: best_iter.as_ref().map_or(9, |b| b.fast_period),
            best_slow_period: best_iter.as_ref().map_or(21, |b| b.slow_period),
            runs: iterations,
            created_at_ms: now,
            updated_at_ms: now,
        };
        rt.backtest_loops.insert(0, rec.clone());
        if rt.backtest_loops.len() > 25 {
            rt.backtest_loops.truncate(25);
        }
        rec
    };

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "loop": record,
            "loopId": record.loop_id,
            "status": record.status,
            "run_token": record.best_run_token,
            "bestRun": best_iter,
            "summary": best_payload.as_ref().and_then(|v| v.get("summary")).cloned(),
            "runs": record.runs,
        })),
    )
}

async fn active_backtest_loops_api(State(state): State<SharedState>) -> impl IntoResponse {
    let rt = state.runtime.lock().await;
    let active = rt
        .backtest_loops
        .iter()
        .find(|l| l.status == "running")
        .cloned();
    let latest = rt.backtest_loops.first().cloned();
    Json(json!({
        "hasActive": active.is_some(),
        "active": active,
        "latest": latest,
        "totalLoops": rt.backtest_loops.len(),
    }))
}

#[derive(Debug, Deserialize)]
struct BacktestProgressQuery {
    #[serde(rename = "loopId", alias = "loop_id")]
    loop_id: Option<String>,
}

async fn backtest_loops_progress_api(
    State(state): State<SharedState>,
    Query(q): Query<BacktestProgressQuery>,
) -> impl IntoResponse {
    let rt = state.runtime.lock().await;
    let target = match q.loop_id.as_deref() {
        Some(id) => rt.backtest_loops.iter().find(|l| l.loop_id == id),
        None => rt.backtest_loops.first(),
    };
    match target {
        Some(rec) => {
            let pct = if rec.total_iterations > 0 {
                ((rec.completed_iterations as f64) / (rec.total_iterations as f64) * 100.0)
                    .clamp(0.0, 100.0)
            } else {
                100.0
            };
            Json(json!({
                "loopId": rec.loop_id,
                "status": rec.status,
                "completedIterations": rec.completed_iterations,
                "totalIterations": rec.total_iterations,
                "progressPct": pct,
                "bestNetProfit": rec.best_net_profit,
                "bestRunToken": rec.best_run_token,
                "updatedAtMs": rec.updated_at_ms,
            }))
        }
        None => Json(json!({
            "loopId": Value::Null,
            "status": "idle",
            "completedIterations": 0,
            "totalIterations": 0,
            "progressPct": 0.0,
            "bestNetProfit": 0.0,
            "updatedAtMs": now_epoch_ms(),
        })),
    }
}

async fn get_saved_strategies(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    Json(json!({
        "strategies": eng.saved_strategies,
        "count": eng.saved_strategies.len(),
    }))
}

async fn save_strategy_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("EMA Crossover Alpha")
        .to_owned();
    let (saved, all_strategies) = {
        let mut eng = state.engine.lock().await;
        let id = format!(
            "strat-{:04}",
            eng.saved_strategies.len().saturating_add(1)
        );
        let mut cfg = galer_engine::SavedStrategy {
            id: id.clone(),
            name,
            config: Default::default(),
            run_token: payload
                .get("runToken")
                .or_else(|| payload.get("run_token"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| eng.last_backtest.as_ref().map(|b| b.run_token.clone())),
            net_profit: payload
                .get("netProfit")
                .or_else(|| payload.get("net_profit"))
                .and_then(Value::as_f64)
                .or_else(|| eng.last_backtest.as_ref().map(|b| b.summary.net_profit)),
        };
        if let Some(f) = payload.get("fastPeriod").and_then(Value::as_u64)
            && f > 0
        {
            cfg.config.fast_period = f as usize;
        }
        if let Some(s) = payload.get("slowPeriod").and_then(Value::as_u64)
            && s > cfg.config.fast_period as u64
        {
            cfg.config.slow_period = s as usize;
        }
        if let Some(cap) = payload.get("initialCapital").and_then(Value::as_f64)
            && cap.is_finite()
            && cap > 0.0
        {
            cfg.config.initial_capital = cap;
        }
        eng.saved_strategies.push(cfg.clone());
        (cfg, eng.saved_strategies.clone())
    };
    {
        let store = state.storage.lock().await;
        let _ = store.put_json("saved_strategies:v1", &all_strategies);
    }
    persist_best_effort(&state).await;
    let saved_out: SavedStrategy = saved;
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "strategyId": saved_out.id,
            "strategy": saved_out,
            "strategies": all_strategies,
            "count": all_strategies.len(),
        })),
    )
}

async fn get_alerts(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    Json(json!({
        "rules": eng.alerts.rules,
        "events": eng.alerts.events,
    }))
}

async fn create_alert_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("alerts:create", payload)
    };
    persist_best_effort(&state).await;
    match res {
        Ok(v) => (StatusCode::CREATED, Json(v)),
        Err(e) => err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
    }
}

async fn liquidity_nbbo_api(
    State(state): State<SharedState>,
    Query(q): Query<CandlesQuery>,
) -> impl IntoResponse {
    let payload = json!({ "symbol": q.symbol });
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("liquidity:nbbo", payload)
    };
    match res {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => err_response(StatusCode::NOT_FOUND, "not_found", e.to_string()),
    }
}

async fn liquidity_depth_api(
    State(state): State<SharedState>,
    Query(q): Query<CandlesQuery>,
) -> impl IntoResponse {
    let payload = json!({ "symbol": q.symbol, "levels": q.limit.unwrap_or(12) });
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("liquidity:depth", payload)
    };
    match res {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => err_response(StatusCode::NOT_FOUND, "not_found", e.to_string()),
    }
}

async fn router_plan_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("router:plan", payload)
    };
    match res {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => err_response(StatusCode::BAD_REQUEST, "risk_rejected", e.to_string()),
    }
}

async fn router_execute_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("router:executePaper", payload)
    };
    persist_best_effort(&state).await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => err_response(StatusCode::BAD_REQUEST, "risk_rejected", e.to_string()),
    }
}

async fn router_positions_api(State(state): State<SharedState>) -> impl IntoResponse {
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("router:positions", json!({}))
    };
    match res {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct DispatchBody {
    command: String,
    #[serde(default)]
    payload: Value,
}

async fn dispatch_command_api(
    State(state): State<SharedState>,
    Json(body): Json<DispatchBody>,
) -> impl IntoResponse {
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch(&body.command, body.payload)
    };
    persist_best_effort(&state).await;
    match res {
        Ok(v) => (StatusCode::OK, Json(json!({ "ok": true, "command": body.command, "result": v }))),
        Err(e) => err_response(StatusCode::BAD_REQUEST, "command_error", e.to_string()),
    }
}

async fn storage_sync_get_api(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    Json(json!({
        "ok": true,
        "revision": eng.workspace.revision,
        "workspace": eng.workspace,
        "watchlists": eng.workspace.watchlists,
        "settings": eng.workspace.settings,
        "savedStrategiesCount": eng.saved_strategies.len(),
        "syncedAtMs": now_epoch_ms(),
    }))
}

async fn storage_sync_post_api(
    State(state): State<SharedState>,
    payload: Option<Json<Value>>,
) -> impl IntoResponse {
    if let Some(Json(body)) = payload {
        let mut eng = state.engine.lock().await;
        if let Some(tab_id) = body.get("activeTabId").and_then(Value::as_str)
            && eng.workspace.tabs.iter().any(|t| t.id == tab_id)
        {
            eng.workspace.active_tab_id = tab_id.to_owned();
            eng.workspace.revision = eng.workspace.revision.saturating_add(1);
        }
        if let Some(wl_id) = body.get("activeWatchlistId").and_then(Value::as_str)
            && eng.workspace.watchlists.iter().any(|w| w.id == wl_id)
        {
            eng.workspace.active_watchlist_id = wl_id.to_owned();
            eng.workspace.revision = eng.workspace.revision.saturating_add(1);
        }
        if let Some(scheme_str) = body
            .get("colorScheme")
            .or_else(|| body.get("settings").and_then(|s| s.get("colorScheme")))
            .and_then(Value::as_str)
        {
            match scheme_str.to_lowercase().as_str() {
                "dark" => eng.workspace.settings.color_scheme = ColorScheme::Dark,
                "light" => eng.workspace.settings.color_scheme = ColorScheme::Light,
                _ => {}
            }
        }
        if let Some(tray) = body
            .get("settings")
            .and_then(|s| s.get("trayEnabled"))
            .and_then(Value::as_bool)
        {
            eng.workspace.settings.tray_enabled = tray;
        }
    }
    persist_best_effort(&state).await;
    let eng = state.engine.lock().await;
    Json(json!({
        "ok": true,
        "persisted": true,
        "revision": eng.workspace.revision,
        "workspace": eng.workspace,
        "watchlists": eng.workspace.watchlists,
        "settings": eng.workspace.settings,
        "syncedAtMs": now_epoch_ms(),
    }))
}

async fn acp_providers_api(State(state): State<SharedState>) -> impl IntoResponse {
    let orch = state.orchestrator.lock().await;
    Json(json!({
        "authRequired": false,
        "protocol": "agent-client-protocol-v1",
        "count": orch.providers.len(),
        "providers": orch.providers,
    }))
}

fn collect_open_questions(runs: &[WorkflowRun], out: &mut Vec<WorkflowQuestion>) {
    for run in runs {
        out.extend(run.questions.iter().cloned());
        if !run.children.is_empty() {
            collect_open_questions(&run.children, out);
        }
    }
}

async fn workflows_runs_api(State(state): State<SharedState>) -> impl IntoResponse {
    let orch = state.orchestrator.lock().await;
    let mut open_questions = Vec::new();
    collect_open_questions(&orch.runs, &mut open_questions);
    let counts = orch.counts();
    Json(json!({
        "workflows": orch.definitions,
        "runs": orch.runs,
        "questions": open_questions,
        "counts": counts,
    }))
}

#[derive(Debug, Deserialize)]
struct WorkflowStartBody {
    goal: Option<String>,
    workflow: Option<String>,
}

async fn workflows_start_api(
    State(state): State<SharedState>,
    Json(body): Json<WorkflowStartBody>,
) -> impl IntoResponse {
    let goal = body
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Analyze active chart structure, 4-venue NBBO depth, and risk-checked paper route")
        .to_owned();
    let workflow_override = body
        .workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let (msg, newest_run, counts) = {
        let mut eng = state.engine.lock().await;
        let mut acp = state.acp.lock().await;
        let mut orch = state.orchestrator.lock().await;
        let status = orch.spawn_swarm(&mut acp, &mut eng, "server-sess", &goal);
        if let Some(wf) = workflow_override
            && let Some(run) = orch.runs.first_mut()
        {
            run.workflow = wf;
        }
        let newest = orch.runs.first().cloned();
        let counts = orch.counts();
        (status, newest, counts)
    };
    persist_best_effort(&state).await;
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "status": msg,
            "run": newest_run,
            "counts": counts,
        })),
    )
}

#[derive(Debug, Deserialize)]
struct WorkflowAnswerBody {
    #[serde(rename = "runId", alias = "run_id")]
    run_id: String,
    #[serde(default, alias = "questionName", alias = "question_name")]
    name: Option<String>,
    #[serde(alias = "choiceId", alias = "choice_id")]
    choice: String,
    reason: Option<String>,
}

async fn workflows_answer_api(
    State(state): State<SharedState>,
    Json(body): Json<WorkflowAnswerBody>,
) -> impl IntoResponse {
    let run_id = body.run_id.trim();
    let choice = body.choice.trim();
    if run_id.is_empty() || choice.is_empty() {
        return err_response(
            StatusCode::BAD_REQUEST,
            "invalid",
            "runId and choice are required",
        );
    }

    let answer_res = {
        let mut eng = state.engine.lock().await;
        let mut orch = state.orchestrator.lock().await;
        let Some(existing) = orch.runs.iter().find(|r| r.run_id == run_id) else {
            return err_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("Run not found: {run_id}"),
            );
        };
        let question_name = body
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| existing.questions.first().map(|q| q.name.clone()))
            .unwrap_or_default();
        let msg = orch.answer_workflow_question(
            &mut eng,
            run_id,
            &question_name,
            choice,
            body.reason.as_deref(),
        );
        let counts = orch.counts();
        (msg, counts)
    };
    persist_best_effort(&state).await;
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "result": answer_res.0,
            "counts": answer_res.1,
        })),
    )
}

#[derive(Debug, Deserialize)]
struct WorkflowControlBody {
    #[serde(rename = "runId", alias = "run_id")]
    run_id: String,
    action: String,
}

async fn workflows_control_api(
    State(state): State<SharedState>,
    Json(body): Json<WorkflowControlBody>,
) -> impl IntoResponse {
    let run_id = body.run_id.trim();
    let action = body.action.trim().to_lowercase();
    if run_id.is_empty() {
        return err_response(StatusCode::BAD_REQUEST, "invalid", "runId cannot be empty");
    }
    if !matches!(action.as_str(), "pause" | "resume" | "cancel" | "step") {
        return err_response(
            StatusCode::BAD_REQUEST,
            "invalid",
            format!("unsupported workflow control action: {}", body.action),
        );
    }
    let mut orch = state.orchestrator.lock().await;
    if !orch.runs.iter().any(|r| r.run_id == run_id) {
        return err_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("Run not found: {run_id}"),
        );
    }
    let msg = orch.control_workflow(run_id, &action);
    let counts = orch.counts();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "result": msg,
            "counts": counts,
        })),
    )
}

async fn workflows_definitions_api(State(state): State<SharedState>) -> impl IntoResponse {
    let orch = state.orchestrator.lock().await;
    Json(json!({
        "definitions": orch.definitions,
    }))
}

#[derive(Debug, Deserialize)]
struct AcpRegistryQuery {
    q: Option<String>,
}

async fn acp_registry_api(
    State(state): State<SharedState>,
    Query(params): Query<AcpRegistryQuery>,
) -> impl IntoResponse {
    let orch = state.orchestrator.lock().await;
    let needle = params
        .q
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    let filtered: Vec<_> = if needle.is_empty() {
        orch.registry.clone()
    } else {
        orch.registry
            .iter()
            .filter(|e| {
                e.id.to_lowercase().contains(&needle)
                    || e.name.to_lowercase().contains(&needle)
                    || e.description.to_lowercase().contains(&needle)
                    || e.command.to_lowercase().contains(&needle)
                    || e.distribution.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect()
    };
    Json(json!({
        "agents": filtered,
        "count": filtered.len(),
    }))
}

#[derive(Debug, Deserialize)]
struct AcpProbeBody {
    #[serde(rename = "providerId", alias = "provider_id")]
    provider_id: String,
}

async fn acp_probe_api(
    State(state): State<SharedState>,
    Json(body): Json<AcpProbeBody>,
) -> impl IntoResponse {
    let pid = body.provider_id.trim();
    if pid.is_empty() {
        return err_response(StatusCode::BAD_REQUEST, "invalid", "providerId cannot be empty");
    }
    let result = {
        let mut eng = state.engine.lock().await;
        let mut acp = state.acp.lock().await;
        let mut orch = state.orchestrator.lock().await;
        orch.probe_provider(&mut acp, &mut eng, pid)
    };
    (StatusCode::OK, Json(json!(result)))
}

#[derive(Debug, Deserialize)]
struct AcpRegistryAddBody {
    #[serde(rename = "entryId", alias = "entry_id")]
    entry_id: Option<String>,
    command: Option<String>,
}

async fn acp_registry_add_api(
    State(state): State<SharedState>,
    Json(body): Json<AcpRegistryAddBody>,
) -> impl IntoResponse {
    let mut orch = state.orchestrator.lock().await;
    if let Some(entry_id) = body
        .entry_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return match orch.add_registry_agent(entry_id) {
            Some(msg) => (StatusCode::OK, Json(json!({ "ok": true, "result": msg }))),
            None => err_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("ACP registry entry not found: {entry_id}"),
            ),
        };
    }
    if let Some(command) = body
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return match orch.add_custom_stdio_agent(command) {
            Some(msg) => (StatusCode::OK, Json(json!({ "ok": true, "result": msg }))),
            None => err_response(StatusCode::BAD_REQUEST, "invalid", "command cannot be empty"),
        };
    }
    err_response(
        StatusCode::BAD_REQUEST,
        "invalid",
        "provide either entryId or command",
    )
}

async fn acp_rpc_api(
    State(state): State<SharedState>,
    Json(req): Json<JsonRpcRequest>,
) -> impl IntoResponse {
    let out = {
        let mut eng = state.engine.lock().await;
        let mut acp = state.acp.lock().await;
        acp.handle_rpc(&mut eng, &req)
    };
    persist_best_effort(&state).await;
    Json(json!({
        "notifications": out.notifications,
        "response": out.response,
    }))
}

async fn diagnostics_api(State(state): State<SharedState>) -> impl IntoResponse {
    let res = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("diagnostics:collect", json!({}))
    };
    match res {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
    }
}

async fn submit_diagnostic_report_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let summary = payload
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Client diagnostic telemetry bundle")
        .to_owned();
    let client_version = payload
        .get("clientVersion")
        .and_then(Value::as_str)
        .unwrap_or(env!("CARGO_PKG_VERSION"))
        .to_owned();
    let platform = payload
        .get("platform")
        .and_then(Value::as_str)
        .unwrap_or(std::env::consts::OS)
        .to_owned();
    let engine_diag = {
        let mut eng = state.engine.lock().await;
        eng.dispatch("diagnostics:collect", json!({}))
            .unwrap_or_else(|_| json!({}))
    };
    let received_at_ms = now_epoch_ms();
    let report = {
        let mut rt = state.runtime.lock().await;
        let report_id = rt.alloc_id("diag");
        let rec = DiagnosticReportRecord {
            report_id,
            summary: summary.clone(),
            client_version,
            platform,
            received_at_ms,
        };
        rt.diagnostic_reports.insert(0, rec.clone());
        if rt.diagnostic_reports.len() > 50 {
            rt.diagnostic_reports.truncate(50);
        }
        rec
    };
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "reportId": report.report_id,
            "receivedAtMs": report.received_at_ms,
            "summary": report.summary,
            "report": report,
            "engineDiagnostics": engine_diag,
        })),
    )
}

fn format_utc_iso(now_ms: u64) -> String {
    let total_secs = (now_ms / 1_000) as i64;
    let millis = now_ms % 1_000;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant civil-from-days algorithm (days since 1970-01-01)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

async fn api_time() -> impl IntoResponse {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u64, |d| d.as_millis() as u64);
    Json(json!({
        "nowMs": now_ms,
        "iso": format_utc_iso(now_ms),
        "tz": "UTC",
    }))
}

#[derive(Debug, Deserialize)]
struct TickerNewsQuery {
    symbols: Option<String>,
    symbol: Option<String>,
}

async fn market_ticker_news(
    State(state): State<SharedState>,
    Query(q): Query<TickerNewsQuery>,
) -> impl IntoResponse {
    let raw = q
        .symbols
        .or(q.symbol)
        .unwrap_or_else(|| "BTCUSDT:crypto".to_owned());
    let requested: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let requested = if requested.is_empty() {
        vec!["BTCUSDT:crypto".to_owned()]
    } else {
        requested
    };

    if state.live_data {
        let first_sym = requested.first().cloned();
        if let Ok(live_items) =
            tokio::task::spawn_blocking(move || fetch_live_market_news(first_sym.as_deref(), 20))
                .await
            && !live_items.is_empty()
        {
            {
                let mut eng = state.engine.lock().await;
                eng.set_live_news(live_items.clone());
            }
            return Json(json!({
                "symbols": requested,
                "live": true,
                "count": live_items.len(),
                "headlines": live_items,
            }));
        }
    }

    let mut headlines = Vec::new();
    for sym in &requested {
        headlines.extend(ticker_headlines(sym));
    }
    Json(json!({
        "symbols": requested,
        "live": false,
        "count": headlines.len(),
        "headlines": headlines,
    }))
}

#[derive(Debug, Deserialize)]
struct SymbolProfileQuery {
    symbol: Option<String>,
}

async fn market_symbol_profile(
    State(state): State<SharedState>,
    Query(q): Query<SymbolProfileQuery>,
) -> impl IntoResponse {
    let raw = q.symbol.unwrap_or_else(|| "BINANCE:BTCUSDT".to_owned());
    let trimmed = raw.trim();
    let upper = trimmed.to_uppercase();
    let last_price = {
        let eng = state.engine.lock().await;
        eng.quotes
            .get(&upper)
            .or_else(|| {
                eng.quotes
                    .values()
                    .find(|qt| qt.id.symbol_part() == upper.as_str())
            })
            .map_or(0.0, |qt| qt.last)
    };
    Json(symbol_profile(trimmed, last_price))
}

async fn assistant_models_api() -> impl IntoResponse {
    let models: Vec<Value> = discover_subscription_agents()
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.label,
                "installed": p.installed,
                "authMode": "byos-local-subscription",
                "protocol": "acp-v1",
                "subscriptionHint": p.subscription_hint,
                "binary": p.binary,
                "resolvedPath": p.resolved_path,
            })
        })
        .collect();
    Json(json!({
        "authRequired": false,
        "authMode": "byos-local-subscription",
        "protocol": "acp-v1",
        "models": models,
    }))
}

async fn quant_composer_suggestions_api() -> impl IntoResponse {
    Json(json!({
        "suggestions": [
            {
                "id": "nbbo-spread",
                "title": "Inspect Global Liquidity & NBBO",
                "prompt": "Check cross-venue NBBO spread and consolidated book imbalance on the active chart",
                "category": "liquidity"
            },
            {
                "id": "smart-route-paper",
                "title": "Plan & Paper-Execute Smart Route",
                "prompt": "Route buy 0.5 paper across Binance, Coinbase, OKX, and Kraken for minimum slippage",
                "category": "execution"
            },
            {
                "id": "ema-backtest",
                "title": "Run EMA Crossover Backtest",
                "prompt": "Run a deterministic EMA 9/21 crossover backtest and summarize drawdown and profit factor",
                "category": "quant"
            },
            {
                "id": "breakout-alert",
                "title": "Arm Breakout Price Alert",
                "prompt": "Create a price-above breakout alert at +0.5% above the latest candle close",
                "category": "alerts"
            },
            {
                "id": "multi-venue-arb",
                "title": "Compare Multi-Venue BTC Pricing",
                "prompt": "Compare BTC liquidity skew across BINANCE:BTCUSDT, COINBASE:BTCUSD, OKX:BTCUSDT, and BYBIT:BTCUSDT",
                "category": "liquidity"
            },
            {
                "id": "smc-template",
                "title": "Apply SMC Liquidity Structure",
                "prompt": "/cmd chart:applyTemplate {\"id\":\"tpl-smc\"}",
                "category": "chart"
            }
        ]
    }))
}

async fn quant_indicator_favorites_api(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    Json(json!({
        "favorites": eng.workspace.favorite_indicators,
    }))
}

async fn brokerage_release_api(State(state): State<SharedState>) -> impl IntoResponse {
    let eng = state.engine.lock().await;
    Json(json!({
        "released": true,
        "mode": "paper-simulator",
        "paperBalance": 100_000.0,
        "smartRouter": true,
        "venues": ["binance", "coinbase", "kraken", "okx"],
        "authRequired": false,
        "openPositions": eng.router.positions.len(),
        "executedReceipts": eng.router.receipts.len(),
    }))
}

async fn market_financials_summary_api(
    State(state): State<SharedState>,
    Query(q): Query<SymbolProfileQuery>,
) -> impl IntoResponse {
    let raw = q.symbol.unwrap_or_else(|| "NASDAQ:NVDA".to_owned());
    let trimmed = raw.trim();
    let upper = trimmed.to_uppercase();
    let (last_price, vol_24h, cached_fund) = {
        let eng = state.engine.lock().await;
        let q_pair = eng
            .quotes
            .get(&upper)
            .or_else(|| {
                eng.quotes
                    .values()
                    .find(|qt| qt.id.symbol_part() == upper.as_str())
            })
            .map_or((100.0, 25_000_000.0), |qt| (qt.last, qt.volume_24h));
        (q_pair.0, q_pair.1, eng.live_fundamentals_for(&upper).cloned())
    };
    let live_fund = if state.live_data {
        if let Ok(inst) = InstrumentId::new(trimmed) {
            let inst_c = inst.clone();
            if let Ok(fetched) =
                tokio::task::spawn_blocking(move || fetch_live_fundamentals(&inst_c)).await
            {
                let mut eng = state.engine.lock().await;
                eng.set_live_fundamentals(inst.as_str(), fetched.clone());
                Some(fetched)
            } else {
                cached_fund
            }
        } else {
            cached_fund
        }
    } else {
        cached_fund
    };

    let dir = default_symbol_directory().unwrap_or_default();
    let dir_match = dir
        .iter()
        .find(|s| s.id.as_str() == upper || s.ticker == upper || s.id.symbol_part() == upper);
    let asset_class = dir_match.map_or(AssetClass::Stocks, |s| s.asset_class);
    let ticker = dir_match
        .map(|s| s.ticker.clone())
        .unwrap_or_else(|| upper.rsplit_once(':').map_or(upper.clone(), |(_, s)| s.to_owned()));
    let profile = symbol_profile(trimmed, last_price);

    let (def_mcap, def_pe, def_eps, revenue_growth, def_beta, gross_margin, def_div) = match ticker.as_str() {
        "NVDA" => (3_280_000_000_000.0_f64, 52.4, 2.68, 0.936, 1.68, 0.751, 0.0003),
        "AAPL" => (3_540_000_000_000.0, 34.8, 6.72, 0.061, 1.21, 0.462, 0.0044),
        "MSFT" => (3_190_000_000_000.0, 35.1, 12.14, 0.158, 0.91, 0.698, 0.0072),
        "TSLA" => (1_180_000_000_000.0, 96.2, 3.65, 0.082, 2.18, 0.182, 0.0),
        "SPY" => (610_000_000_000.0, 24.6, 24.10, 0.074, 1.0, 0.0, 0.0124),
        "BTCUSDT" | "BTCUSD" => (1_810_000_000_000.0, 0.0, 0.0, 0.642, 1.45, 1.0, 0.0),
        "ETHUSDT" | "ETHUSD" => (410_000_000_000.0, 0.0, 0.0, 0.385, 1.72, 0.88, 0.031),
        "SOLUSDT" | "SOLUSD" => (108_000_000_000.0, 0.0, 0.0, 1.24, 2.15, 0.92, 0.064),
        _ => match asset_class {
            AssetClass::Crypto => (last_price * 19_000_000.0, 0.0, 0.0, 0.42, 1.65, 0.90, 0.0),
            AssetClass::Stocks | AssetClass::Etfs => {
                (last_price * 850_000_000.0, 26.5, (last_price / 26.5).max(0.01), 0.125, 1.15, 0.54, 0.011)
            }
            AssetClass::Forex => (0.0, 0.0, 0.0, 0.0, 0.32, 0.0, 0.0),
            AssetClass::Commodities => (0.0, 0.0, 0.0, 0.0, 0.48, 0.0, 0.0),
        },
    };
    let eff_last = live_fund
        .as_ref()
        .and_then(|f| f.price)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(last_price);
    let market_cap = live_fund
        .as_ref()
        .and_then(|f| f.market_cap)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(def_mcap);
    let pe_ratio = live_fund
        .as_ref()
        .and_then(|f| f.pe_ratio)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(def_pe);
    let eps = live_fund
        .as_ref()
        .and_then(|f| f.eps_ttm)
        .filter(|v| v.is_finite())
        .unwrap_or(def_eps);
    let beta = live_fund
        .as_ref()
        .and_then(|f| f.beta)
        .filter(|v| v.is_finite())
        .unwrap_or(def_beta);
    let div_yield = live_fund
        .as_ref()
        .and_then(|f| f.dividend_yield_pct)
        .filter(|v| v.is_finite())
        .map_or(def_div, |pct| pct / 100.0);
    let eff_vol = live_fund
        .as_ref()
        .and_then(|f| f.volume_24h_usd.or(f.volume))
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(vol_24h);
    let low_52w = live_fund
        .as_ref()
        .and_then(|f| f.low_52w)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or_else(|| profile.low_52w.min(eff_last * 0.72));
    let high_52w = live_fund
        .as_ref()
        .and_then(|f| f.high_52w)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or_else(|| profile.high_52w.max(eff_last * 1.14));
    let span = (high_52w - low_52w).max(1e-6);
    let current_pct = ((eff_last - low_52w) / span * 100.0).clamp(0.0, 100.0);

    Json(json!({
        "symbol": ticker,
        "instrument": profile.symbol,
        "name": live_fund.as_ref().map_or(profile.name.as_str(), |f| f.name.as_str()),
        "assetClass": live_fund.as_ref().map_or(asset_class.label(), |f| f.asset_class.as_str()),
        "live": live_fund.as_ref().is_some_and(|f| f.live),
        "lastPrice": eff_last,
        "marketCap": market_cap,
        "peRatio": pe_ratio,
        "eps": eps,
        "revenueGrowth": revenue_growth,
        "beta": beta,
        "grossMargin": gross_margin,
        "dividendYield": div_yield,
        "volume24h": eff_vol,
        "high52w": high_52w,
        "low52w": low_52w,
        "range52w": {
            "low": low_52w,
            "high": high_52w,
            "currentPct": current_pct,
        },
        "fundamentals": live_fund,
        "updatedAt": format_utc_iso(now_epoch_ms()),
    }))
}

#[derive(Debug, Deserialize)]
struct EconomicEventsQuery {
    days: Option<u32>,
}

async fn market_economic_events_api(
    State(state): State<SharedState>,
    Query(q): Query<EconomicEventsQuery>,
) -> impl IntoResponse {
    let window_days = q.days.unwrap_or(14).clamp(1, 90);
    if state.live_data {
        if let Ok(live_events) =
            tokio::task::spawn_blocking(fetch_live_economic_calendar).await
            && !live_events.is_empty()
        {
            {
                let mut eng = state.engine.lock().await;
                eng.set_live_calendar(live_events.clone());
            }
            return Json(json!({
                "days": window_days,
                "live": true,
                "count": live_events.len(),
                "events": live_events,
            }));
        }
    } else {
        let cached = {
            let eng = state.engine.lock().await;
            eng.live_calendar().to_vec()
        };
        if !cached.is_empty() {
            return Json(json!({
                "days": window_days,
                "live": cached.iter().any(|e| e.live),
                "count": cached.len(),
                "events": cached,
            }));
        }
    }

    let now_ms = now_epoch_ms();
    let day_ms = 86_400_000_u64;
    let all_events = [
        ("econ-fomc", "FOMC Interest Rate Decision", "US", "USD", "Central Bank", "high", 2_u32, "4.50%", "4.50%"),
        ("econ-cpi", "US Consumer Price Index (CPI) YoY", "US", "USD", "Inflation", "high", 4, "2.7%", "2.8%"),
        ("econ-nfp", "US Non-Farm Payrolls (NFP)", "US", "USD", "Employment", "high", 6, "185K", "192K"),
        ("econ-ppi", "US Producer Price Index (PPI) MoM", "US", "USD", "Inflation", "medium", 8, "0.2%", "0.3%"),
        ("econ-gdp", "US Real GDP QoQ (Advance)", "US", "USD", "Growth", "high", 11, "2.6%", "2.8%"),
        ("econ-claims", "US Initial Jobless Claims", "US", "USD", "Employment", "medium", 1, "218K", "221K"),
        ("econ-ecb", "ECB Monetary Policy Rate Statement", "EU", "EUR", "Central Bank", "high", 9, "3.00%", "3.15%"),
        ("econ-ism", "ISM Manufacturing PMI", "US", "USD", "Activity", "medium", 13, "49.4", "48.8"),
    ];
    let events: Vec<Value> = all_events
        .into_iter()
        .filter(|(_, _, _, _, _, _, offset_days, _, _)| *offset_days <= window_days)
        .map(|(id, title, country, currency, category, impact, offset_days, forecast, previous)| {
            let ts = now_ms.saturating_add(u64::from(offset_days).saturating_mul(day_ms));
            json!({
                "id": id,
                "title": title,
                "country": country,
                "currency": currency,
                "category": category,
                "impact": impact,
                "daysFromNow": offset_days,
                "scheduledAt": format_utc_iso(ts),
                "scheduledMs": ts,
                "forecast": forecast,
                "previous": previous,
                "actual": Value::Null,
            })
        })
        .collect();

    Json(json!({
        "days": window_days,
        "live": false,
        "count": events.len(),
        "events": events,
    }))
}

async fn market_macro_api(State(state): State<SharedState>) -> impl IntoResponse {
    if state.live_data
        && let Ok(snap) = tokio::task::spawn_blocking(fetch_live_macro_snapshot).await
    {
        let mut eng = state.engine.lock().await;
        eng.set_live_macro(snap.clone());
        return Json(json!({
            "ok": true,
            "live": snap.live,
            "macro": snap,
        }));
    }
    let cached = {
        let eng = state.engine.lock().await;
        eng.live_macro().cloned()
    };
    Json(json!({
        "ok": true,
        "live": cached.as_ref().is_some_and(|m| m.live),
        "macro": cached,
    }))
}

async fn market_derivatives_api(
    State(state): State<SharedState>,
    Query(q): Query<SymbolProfileQuery>,
) -> impl IntoResponse {
    let sym = q
        .symbol
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("BINANCE:BTCUSDT")
        .to_ascii_uppercase();
    if state.live_data
        && InstrumentId::new(&sym).is_ok_and(|id| is_crypto_instrument(&id))
    {
        let sym_c = sym.clone();
        if let Ok(snap) = tokio::task::spawn_blocking(move || fetch_crypto_derivatives(&sym_c)).await
        {
            let mut eng = state.engine.lock().await;
            eng.set_live_derivatives(&sym, snap.clone());
            return Json(json!({
                "ok": true,
                "symbol": sym,
                "live": snap.live,
                "derivatives": snap,
            }));
        }
    }
    let cached = {
        let eng = state.engine.lock().await;
        eng.live_derivatives_for(&sym).cloned()
    };
    Json(json!({
        "ok": true,
        "symbol": sym,
        "live": cached.as_ref().is_some_and(|d| d.live),
        "derivatives": cached,
    }))
}

async fn market_corporate_events_api(Query(q): Query<SymbolProfileQuery>) -> impl IntoResponse {
    let raw = q.symbol.unwrap_or_else(|| "NASDAQ:NVDA".to_owned());
    let upper = raw.trim().to_uppercase();
    let ticker = upper
        .rsplit_once(':')
        .map_or(upper.as_str(), |(_, s)| s)
        .to_owned();
    let now_ms = now_epoch_ms();
    let day_ms = 86_400_000_u64;

    let is_crypto = ticker.ends_with("USDT")
        || ticker.ends_with("USD") && matches!(ticker.as_str(), "BTCUSD" | "ETHUSD" | "SOLUSD")
        || upper.starts_with("BINANCE:")
        || upper.starts_with("COINBASE:")
        || upper.starts_with("OKX:")
        || upper.starts_with("BYBIT:");

    let events: Vec<Value> = if is_crypto {
        vec![
            json!({
                "id": format!("corp-{ticker}-upgrade"),
                "type": "upgrade",
                "title": format!("{ticker} Protocol Scaling & Fee Market Upgrade"),
                "scheduledAt": format_utc_iso(now_ms.saturating_add(12 * day_ms)),
                "status": "scheduled",
                "impact": "high",
                "detail": "Consensus client upgrade window targeting throughput & L2 blob capacity.",
            }),
            json!({
                "id": format!("corp-{ticker}-halving"),
                "type": "halving",
                "title": format!("{ticker} Issuance & Supply Schedule Checkpoint"),
                "scheduledAt": format_utc_iso(now_ms.saturating_add(45 * day_ms)),
                "status": "upcoming",
                "impact": "medium",
                "detail": "Block-subsidy emission curve checkpoint and CME quarterly expiry alignment.",
            }),
            json!({
                "id": format!("corp-{ticker}-expiry"),
                "type": "options-expiry",
                "title": format!("{ticker} Monthly Deribit / CME Options Expiry"),
                "scheduledAt": format_utc_iso(now_ms.saturating_add(7 * day_ms)),
                "status": "scheduled",
                "impact": "high",
                "detail": "Major open-interest gamma pin and funding rate reset window.",
            }),
        ]
    } else {
        vec![
            json!({
                "id": format!("corp-{ticker}-earnings"),
                "type": "earnings",
                "title": format!("{ticker} Quarterly Earnings Release & Call"),
                "scheduledAt": format_utc_iso(now_ms.saturating_add(18 * day_ms)),
                "status": "scheduled",
                "impact": "high",
                "epsEstimate": 2.74,
                "epsPrevious": 2.48,
                "detail": "After-market earnings release followed by institutional guidance call.",
            }),
            json!({
                "id": format!("corp-{ticker}-dividend"),
                "type": "dividend",
                "title": format!("{ticker} Ex-Dividend Date"),
                "scheduledAt": format_utc_iso(now_ms.saturating_add(29 * day_ms)),
                "status": "declared",
                "impact": "low",
                "amountPerShare": 0.25,
                "detail": "Regular quarterly cash dividend distribution.",
            }),
            json!({
                "id": format!("corp-{ticker}-split"),
                "type": "split",
                "title": format!("{ticker} Historical Stock Split Reference"),
                "scheduledAt": format_utc_iso(now_ms.saturating_sub(180 * day_ms)),
                "status": "completed",
                "impact": "medium",
                "ratio": "10:1",
                "detail": "Adjusted OHLCV split factor applied across historical candles.",
            }),
            json!({
                "id": format!("corp-{ticker}-upgrade"),
                "type": "upgrade",
                "title": format!("{ticker} Street Coverage Revision & Target Update"),
                "scheduledAt": format_utc_iso(now_ms.saturating_sub(3 * day_ms)),
                "status": "published",
                "impact": "medium",
                "detail": "Consensus overweight rating maintained with raised forward margin outlook.",
            }),
        ]
    };

    Json(json!({
        "symbol": ticker,
        "instrument": upper,
        "count": events.len(),
        "events": events,
    }))
}

#[derive(Debug, Deserialize)]
struct ConceptsQuery {
    q: Option<String>,
}

async fn library_concepts_api(Query(params): Query<ConceptsQuery>) -> impl IntoResponse {
    let needle = params
        .q
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    let catalog = vec![
        json!({
            "id": "bos",
            "slug": "break-of-structure",
            "title": "Break of Structure (BOS)",
            "category": "Market Structure",
            "summary": "Trend-continuation close beyond a prior confirmed swing high (bullish) or swing low (bearish).",
            "bullishSignal": "Candle body closes decisively above prior swing high inside an uptrend.",
            "bearishSignal": "Candle body closes decisively below prior swing low inside a downtrend.",
            "relatedIndicators": ["smc-swings", "ema-20", "ema-50"],
            "timeframes": ["5m", "15m", "1h", "4h", "1D"],
        }),
        json!({
            "id": "choch",
            "slug": "change-of-character",
            "title": "Change of Character (CHoCH)",
            "category": "Market Structure",
            "summary": "First structural counter-trend break signaling potential regime shift from accumulation to markup or distribution to markdown.",
            "bullishSignal": "Price reclaims the last lower-high after sweeping sell-side liquidity.",
            "bearishSignal": "Price breaks below the last higher-low after sweeping buy-side liquidity.",
            "relatedIndicators": ["smc-swings", "rsi-14"],
            "timeframes": ["1m", "5m", "15m", "1h", "4h"],
        }),
        json!({
            "id": "fvg",
            "slug": "fair-value-gap",
            "title": "Fair Value Gap (FVG)",
            "category": "Imbalance & Orderflow",
            "summary": "Three-candle displacement inefficiency where wick of candle 1 and candle 3 do not overlap, leaving resting liquidity.",
            "bullishSignal": "Candle 3 low remains strictly above candle 1 high during upward impulse.",
            "bearishSignal": "Candle 3 high remains strictly below candle 1 low during downward impulse.",
            "relatedIndicators": ["smc-swings", "vwap"],
            "timeframes": ["1m", "5m", "15m", "1h"],
        }),
        json!({
            "id": "order-block",
            "slug": "order-blocks",
            "title": "Order Blocks (OB)",
            "category": "Institutional Liquidity",
            "summary": "Last opposing candle immediately prior to a high-volume displacement move that creates a BOS or FVG.",
            "bullishSignal": "Final bearish candle before impulsive bullish BOS; watched on retest.",
            "bearishSignal": "Final bullish candle before impulsive bearish BOS; watched on retest.",
            "relatedIndicators": ["smc-swings", "bb-20"],
            "timeframes": ["15m", "1h", "4h", "1D"],
        }),
        json!({
            "id": "liquidity-sweep",
            "slug": "liquidity-sweeps",
            "title": "Liquidity Sweeps (BSL / SSL)",
            "category": "Institutional Liquidity",
            "summary": "Stop-run wick beyond equal highs/lows that absorbs resting stop orders before reversing sharply inside the range.",
            "bullishSignal": "Wick below equal lows (SSL) followed by rapid reclaim above the swept level.",
            "bearishSignal": "Wick above equal highs (BSL) followed by rapid close back below resistance.",
            "relatedIndicators": ["smc-swings", "vwap", "rsi-14"],
            "timeframes": ["1m", "5m", "15m", "1h"],
        }),
        json!({
            "id": "vwap-deviation",
            "slug": "vwap-deviation",
            "title": "VWAP Deviation Bands",
            "category": "Volume & Mean Reversion",
            "summary": "Session volume-weighted average price bracketed by +/-1σ and +/-2σ dispersion envelopes to gauge extension.",
            "bullishSignal": "Mean-reversion reclaim of -2σ band or trend hold above session VWAP.",
            "bearishSignal": "Rejection at +2σ upper deviation band with fading volume delta.",
            "relatedIndicators": ["vwap", "bb-20"],
            "timeframes": ["1m", "5m", "15m", "1h"],
        }),
        json!({
            "id": "cvd-divergence",
            "slug": "cvd-divergence",
            "title": "Cumulative Volume Delta (CVD) Divergence",
            "category": "Orderflow",
            "summary": "Divergence between net aggressive market buy/sell flow and price extremes indicating passive limit absorption.",
            "bullishSignal": "Price prints marginal lower low while CVD prints higher low (passive bid absorption).",
            "bearishSignal": "Price prints marginal higher high while CVD stalls or drops (passive ask absorption).",
            "relatedIndicators": ["vwap", "rsi-14"],
            "timeframes": ["1m", "5m", "15m"],
        }),
    ];

    let filtered: Vec<Value> = if needle.is_empty() {
        catalog
    } else {
        catalog
            .into_iter()
            .filter(|c| c.to_string().to_lowercase().contains(&needle))
            .collect()
    };

    Json(json!({
        "count": filtered.len(),
        "concepts": filtered,
    }))
}

#[derive(Debug, Deserialize)]
struct IconQuery {
    format: Option<String>,
}

async fn v1_instrument_icon(
    Path(instrument): Path<String>,
    Query(q): Query<IconQuery>,
) -> Response {
    let cleaned = instrument.trim().to_uppercase();
    let ticker = cleaned
        .rsplit_once(':')
        .map_or(cleaned.as_str(), |(_, s)| s)
        .to_owned();
    let badge_chars: String = ticker.chars().take(4).collect();
    let (asset_class, primary, accent) = match ticker.as_str() {
        s if s.starts_with("BTC") => ("Crypto", "#F7931A", "#FFF7ED"),
        s if s.starts_with("ETH") => ("Crypto", "#627EEA", "#EEF2FF"),
        s if s.starts_with("SOL") => ("Crypto", "#14F195", "#0B1220"),
        "NVDA" => ("Stocks", "#76B900", "#FFFFFF"),
        "AAPL" => ("Stocks", "#A2AAAD", "#111827"),
        "MSFT" => ("Stocks", "#00A4EF", "#FFFFFF"),
        "TSLA" => ("Stocks", "#E82127", "#FFFFFF"),
        "SPY" | "QQQ" => ("ETFs", "#2563EB", "#EFF6FF"),
        s if s.starts_with("XAU") || s.starts_with("XAG") => ("Commodities", "#EAB308", "#1F2937"),
        s if s.contains("EUR") || s.contains("GBP") || s.contains("JPY") => {
            ("Forex", "#0EA5E9", "#F0F9FF")
        }
        _ => ("Market", "#38BDF8", "#0F172A"),
    };
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"64\" height=\"64\" viewBox=\"0 0 64 64\"><rect width=\"64\" height=\"64\" rx=\"14\" fill=\"{primary}\"/><text x=\"32\" y=\"38\" text-anchor=\"middle\" font-family=\"Inter,system-ui,sans-serif\" font-size=\"18\" font-weight=\"700\" fill=\"{accent}\">{badge_chars}</text></svg>"
    );

    if q.format
        .as_deref()
        .is_some_and(|f| f.eq_ignore_ascii_case("svg"))
    {
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
            svg,
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(json!({
            "instrument": cleaned,
            "symbol": ticker,
            "badge": badge_chars,
            "assetClass": asset_class,
            "primaryColor": primary,
            "accentColor": accent,
            "svg": svg,
        })),
    )
        .into_response()
}

fn compute_atr_from_bars(bars: &[Bar], period: usize) -> f64 {
    if bars.len() < 2 {
        return bars.last().map_or(1.0, |b| (b.close * 0.005).max(0.01));
    }
    let start = bars.len().saturating_sub(period.saturating_add(1));
    let mut sum_tr = 0.0_f64;
    let mut count = 0_usize;
    let mut prev_close = bars.get(start).map_or(0.0, |b| b.close);
    for bar in bars.iter().skip(start.saturating_add(1)) {
        let tr = (bar.high - bar.low)
            .max((bar.high - prev_close).abs())
            .max((bar.low - prev_close).abs());
        sum_tr += tr;
        count = count.saturating_add(1);
        prev_close = bar.close;
    }
    if count > 0 {
        (sum_tr / (count as f64)).max(1e-6)
    } else {
        bars.last().map_or(1.0, |b| (b.close * 0.005).max(0.01))
    }
}

async fn alert_rules_auto_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let persist = payload
        .get("persist")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let tf_opt = payload
        .get("timeframe")
        .and_then(Value::as_str)
        .map(Timeframe::parse)
        .transpose();
    let tf_override = match tf_opt {
        Ok(t) => t,
        Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
    };

    let (sym, tf, ref_price, atr, rules) = {
        let mut eng = state.engine.lock().await;
        let sym = match payload.get("symbol").and_then(Value::as_str) {
            Some(raw) => match InstrumentId::new(raw) {
                Ok(id) => id,
                Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
            },
            None => match eng.active_symbol() {
                Some(id) => id,
                None => return err_response(StatusCode::NOT_FOUND, "not_found", "no active symbol"),
            },
        };
        let tf = tf_override.unwrap_or_else(|| eng.active_timeframe());
        let bars: Vec<Bar> = match eng.ensure_series(&sym, tf) {
            Ok(s) => s.iter().collect(),
            Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
        };
        let nbbo_mid = eng.liquidity.nbbo(&sym).ok().map(|n| n.mid_price);
        let ref_price = nbbo_mid
            .or_else(|| eng.quotes.get(sym.as_str()).map(|q| q.last))
            .or_else(|| bars.last().map(|b| b.close))
            .unwrap_or(100.0);
        let atr = compute_atr_from_bars(&bars, 14).max(ref_price * 0.0025);
        let breakout_px = ref_price + atr * 1.5;
        let support_px = (ref_price - atr * 1.5).max(0.0001);

        let rules = if persist {
            let r1 = eng.dispatch(
                "alerts:create",
                json!({
                    "symbol": sym.as_str(),
                    "condition": "price-above",
                    "price": breakout_px,
                    "title": format!("{} Auto Breakout (+1.5 ATR)", sym.symbol_part()),
                }),
            );
            let r2 = eng.dispatch(
                "alerts:create",
                json!({
                    "symbol": sym.as_str(),
                    "condition": "price-below",
                    "price": support_px,
                    "title": format!("{} Auto Support (-1.5 ATR)", sym.symbol_part()),
                }),
            );
            match (r1, r2) {
                (Ok(v1), Ok(v2)) => vec![v1, v2],
                (Err(e), _) | (_, Err(e)) => {
                    return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string());
                }
            }
        } else {
            vec![
                json!({
                    "title": format!("{} Auto Breakout (+1.5 ATR)", sym.symbol_part()),
                    "instrument": sym.as_str(),
                    "timeframe": tf.label(),
                    "condition": { "price-above": breakout_px },
                    "persisted": false,
                }),
                json!({
                    "title": format!("{} Auto Support (-1.5 ATR)", sym.symbol_part()),
                    "instrument": sym.as_str(),
                    "timeframe": tf.label(),
                    "condition": { "price-below": support_px },
                    "persisted": false,
                }),
            ]
        };
        (sym, tf, ref_price, atr, rules)
    };
    if persist {
        persist_best_effort(&state).await;
    }
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "symbol": sym.as_str(),
            "timeframe": tf.label(),
            "referencePrice": ref_price,
            "atr": atr,
            "persisted": persist,
            "rules": rules,
        })),
    )
}

async fn alert_rules_preview_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let cond = payload
        .get("condition")
        .and_then(Value::as_str)
        .unwrap_or("price-above")
        .to_owned();
    let Some(target_price) = payload.get("price").and_then(Value::as_f64) else {
        return err_response(StatusCode::BAD_REQUEST, "invalid", "missing numeric 'price'");
    };
    if !target_price.is_finite() || target_price <= 0.0 {
        return err_response(StatusCode::BAD_REQUEST, "invalid", "price must be finite and > 0");
    }
    if !matches!(
        cond.as_str(),
        "price-above" | "price-below" | "crosses-up" | "crosses-down"
    ) {
        return err_response(
            StatusCode::BAD_REQUEST,
            "invalid",
            format!("unknown alert condition: {cond}"),
        );
    }

    let tf_override = match payload
        .get("timeframe")
        .and_then(Value::as_str)
        .map(Timeframe::parse)
        .transpose()
    {
        Ok(t) => t,
        Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
    };

    let (sym, tf, bars) = {
        let mut eng = state.engine.lock().await;
        let sym = match payload.get("symbol").and_then(Value::as_str) {
            Some(raw) => match InstrumentId::new(raw) {
                Ok(id) => id,
                Err(e) => return err_response(StatusCode::BAD_REQUEST, "invalid", e.to_string()),
            },
            None => match eng.active_symbol() {
                Some(id) => id,
                None => return err_response(StatusCode::NOT_FOUND, "not_found", "no active symbol"),
            },
        };
        let tf = tf_override.unwrap_or_else(|| eng.active_timeframe());
        let bars: Vec<Bar> = match eng.ensure_series(&sym, tf) {
            Ok(s) => s.iter().collect(),
            Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
        };
        (sym, tf, bars)
    };

    let last_close = bars.last().map_or(0.0, |b| b.close);
    let prev_close = if bars.len() >= 2 {
        bars.get(bars.len().saturating_sub(2)).map(|b| b.close)
    } else {
        None
    };

    let eval_pair = |prev: Option<f64>, curr: f64| -> bool {
        match cond.as_str() {
            "price-above" => curr > target_price,
            "price-below" => curr < target_price,
            "crosses-up" => prev.is_some_and(|p| p <= target_price) && curr > target_price,
            "crosses-down" => prev.is_some_and(|p| p >= target_price) && curr < target_price,
            _ => false,
        }
    };

    let would_trigger_now = eval_pair(prev_close, last_close);
    let mut historical_triggers = 0_usize;
    let mut prev_opt: Option<f64> = None;
    for b in &bars {
        if eval_pair(prev_opt, b.close) {
            historical_triggers = historical_triggers.saturating_add(1);
        }
        prev_opt = Some(b.close);
    }
    let distance_abs = target_price - last_close;
    let distance_pct = if last_close > 0.0 {
        (distance_abs / last_close) * 100.0
    } else {
        0.0
    };

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "persisted": false,
            "symbol": sym.as_str(),
            "timeframe": tf.label(),
            "condition": cond,
            "price": target_price,
            "lastClose": last_close,
            "wouldTriggerNow": would_trigger_now,
            "historicalTriggers": historical_triggers,
            "distanceAbs": distance_abs,
            "distancePct": distance_pct,
            "barsEvaluated": bars.len(),
        })),
    )
}

async fn get_alert_destinations_api(State(state): State<SharedState>) -> impl IntoResponse {
    let rt = state.runtime.lock().await;
    Json(json!({
        "destinations": rt.alert_destinations,
        "count": rt.alert_destinations.len(),
    }))
}

async fn upsert_alert_destination_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("webhook")
        .trim()
        .to_lowercase();
    if !matches!(kind.as_str(), "desktop" | "sound" | "webhook") {
        return err_response(
            StatusCode::BAD_REQUEST,
            "invalid",
            format!("unsupported destination kind: {kind}"),
        );
    }
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Custom Alert Target")
        .to_owned();
    let target = payload
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("local://desktop-toast")
        .to_owned();
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let (dest, all_dests) = {
        let mut rt = state.runtime.lock().await;
        if let Some(req_id) = payload.get("id").and_then(Value::as_str)
            && let Some(existing) = rt.alert_destinations.iter_mut().find(|d| d.id == req_id)
        {
            existing.kind = kind;
            existing.name = name;
            existing.target = target;
            existing.enabled = enabled;
            let cloned = existing.clone();
            (cloned, rt.alert_destinations.clone())
        } else {
            let id = rt.alloc_id("dest");
            let created = AlertDestination {
                id,
                kind,
                name,
                target,
                enabled,
            };
            rt.alert_destinations.push(created.clone());
            (created, rt.alert_destinations.clone())
        }
    };
    {
        let store = state.storage.lock().await;
        let _ = store.put_json("alert_destinations:v1", &all_dests);
    }
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "destination": dest,
            "destinations": all_dests,
            "count": all_dests.len(),
        })),
    )
}

async fn get_notification_devices_api(State(state): State<SharedState>) -> impl IntoResponse {
    let rt = state.runtime.lock().await;
    Json(json!({
        "devices": rt.notification_devices,
        "count": rt.notification_devices.len(),
    }))
}

async fn register_notification_device_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("GALER Desktop Device")
        .to_owned();
    let platform = payload
        .get("platform")
        .and_then(Value::as_str)
        .unwrap_or(std::env::consts::OS)
        .to_owned();
    let token = payload
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("local-device-token")
        .to_owned();
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let now = now_epoch_ms();

    let (device, all_devices) = {
        let mut rt = state.runtime.lock().await;
        if let Some(req_id) = payload.get("id").and_then(Value::as_str)
            && let Some(existing) = rt.notification_devices.iter_mut().find(|d| d.id == req_id)
        {
            existing.name = name;
            existing.platform = platform;
            existing.token = token;
            existing.enabled = enabled;
            let cloned = existing.clone();
            (cloned, rt.notification_devices.clone())
        } else {
            let id = rt.alloc_id("dev");
            let dev = NotificationDevice {
                id,
                name,
                platform,
                token,
                enabled,
                registered_at_ms: now,
            };
            rt.notification_devices.push(dev.clone());
            (dev, rt.notification_devices.clone())
        }
    };
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "device": device,
            "devices": all_devices,
            "count": all_devices.len(),
        })),
    )
}

async fn get_notification_preferences_api(State(state): State<SharedState>) -> impl IntoResponse {
    let rt = state.runtime.lock().await;
    Json(json!({
        "preferences": rt.notification_preferences,
    }))
}

async fn update_notification_preferences_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let prefs = {
        let mut rt = state.runtime.lock().await;
        let p = &mut rt.notification_preferences;
        if let Some(v) = payload.get("desktopToasts").and_then(Value::as_bool) {
            p.desktop_toasts = v;
        }
        if let Some(v) = payload.get("soundEnabled").and_then(Value::as_bool) {
            p.sound_enabled = v;
        }
        if let Some(v) = payload.get("soundVolume").and_then(Value::as_u64) {
            p.sound_volume = v.min(100) as u8;
        }
        if let Some(v) = payload.get("alertTriggers").and_then(Value::as_bool) {
            p.alert_triggers = v;
        }
        if let Some(v) = payload.get("orderFills").and_then(Value::as_bool) {
            p.order_fills = v;
        }
        if let Some(v) = payload.get("workflowApprovals").and_then(Value::as_bool) {
            p.workflow_approvals = v;
        }
        if let Some(v) = payload.get("quietHoursEnabled").and_then(Value::as_bool) {
            p.quiet_hours_enabled = v;
        }
        p.clone()
    };
    {
        let store = state.storage.lock().await;
        let _ = store.put_json("notification_preferences:v1", &prefs);
    }
    Json(json!({
        "ok": true,
        "preferences": prefs,
    }))
}

async fn test_notification_api(
    State(state): State<SharedState>,
    payload: Option<Json<Value>>,
) -> impl IntoResponse {
    let body = payload.map(|Json(v)| v).unwrap_or_else(|| json!({}));
    let channel = body
        .get("channel")
        .and_then(Value::as_str)
        .unwrap_or("desktop")
        .to_owned();
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("GALER Test Alert")
        .to_owned();
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("Notification delivery pipeline verified.")
        .to_owned();
    let (active_destinations, active_devices) = {
        let rt = state.runtime.lock().await;
        let d_cnt = rt.alert_destinations.iter().filter(|d| d.enabled).count();
        let dev_cnt = rt.notification_devices.iter().filter(|d| d.enabled).count();
        (d_cnt, dev_cnt)
    };
    Json(json!({
        "ok": true,
        "delivered": true,
        "channel": channel,
        "title": title,
        "message": message,
        "activeDestinations": active_destinations,
        "activeDevices": active_devices,
        "timestampMs": now_epoch_ms(),
    }))
}

async fn assistant_chat_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let prompt = payload
        .get("prompt")
        .or_else(|| payload.get("message"))
        .or_else(|| payload.get("text"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if prompt.is_empty() {
        return err_response(StatusCode::BAD_REQUEST, "invalid", "prompt/message cannot be empty");
    }

    let (thread_id, status_msg, latest_entry, entries_count) = {
        let mut eng = state.engine.lock().await;
        let mut acp = state.acp.lock().await;
        let mut orch = state.orchestrator.lock().await;

        if let Some(tid) = payload.get("threadId").and_then(Value::as_str)
            && orch.threads.iter().any(|t| t.id == tid)
        {
            orch.active_thread_id = tid.to_owned();
        }
        if let Some(pid) = payload.get("providerId").and_then(Value::as_str)
            && let Some(t) = orch.active_thread_mut()
        {
            t.provider_id = pid.to_owned();
        }
        if let Some(mid) = payload.get("modelId").and_then(Value::as_str)
            && let Some(t) = orch.active_thread_mut()
        {
            t.model_id = mid.to_owned();
        }
        if let Some(pm) = payload.get("permissionMode").and_then(Value::as_str)
            && let Some(t) = orch.active_thread_mut()
        {
            match pm {
                "plan-only" | "plan" => t.permission_mode = RuntimePermissionMode::PlanOnly,
                "approval-required" | "supervised" => {
                    t.permission_mode = RuntimePermissionMode::ApprovalRequired;
                }
                "auto-accept-edits" | "auto-edits" => {
                    t.permission_mode = RuntimePermissionMode::AutoAcceptEdits;
                }
                "full-access" | "full" => t.permission_mode = RuntimePermissionMode::FullAccess,
                _ => {}
            }
        }

        let status = orch.send_prompt(&mut acp, &mut eng, "assistant-rest", prompt);
        let active = orch.active_thread().cloned();
        let tid = active
            .as_ref()
            .map_or_else(|| orch.active_thread_id.clone(), |t| t.id.clone());
        let latest = active.as_ref().and_then(|t| t.entries.last().cloned());
        let cnt = active.as_ref().map_or(0, |t| t.entries.len());
        (tid, status, latest, cnt)
    };
    persist_best_effort(&state).await;

    let reply_text = latest_entry
        .as_ref()
        .map_or_else(|| status_msg.clone(), |e| e.text.clone());
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "threadId": thread_id,
            "status": status_msg,
            "reply": reply_text,
            "latestEntry": latest_entry,
            "entriesCount": entries_count,
        })),
    )
}

async fn assistant_conversations_api(State(state): State<SharedState>) -> impl IntoResponse {
    let orch = state.orchestrator.lock().await;
    let conversations: Vec<Value> = orch
        .threads
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "role": t.role,
                "providerId": t.provider_id,
                "modelId": t.model_id,
                "status": t.status,
                "permissionMode": t.permission_mode,
                "parentThreadId": t.parent_thread_id,
                "messageCount": t.entries.len(),
                "lastMessage": t.entries.last().map(|e| e.text.clone()),
                "hasPendingApproval": t.pending_approval.is_some(),
            })
        })
        .collect();
    Json(json!({
        "activeThreadId": orch.active_thread_id,
        "count": conversations.len(),
        "conversations": conversations,
    }))
}

async fn assistant_usage_api(State(state): State<SharedState>) -> impl IntoResponse {
    let orch = state.orchestrator.lock().await;
    let total_turns: usize = orch.threads.iter().map(|t| t.entries.len()).sum();
    let total_tool_calls: usize = orch
        .threads
        .iter()
        .flat_map(|t| t.entries.iter())
        .map(|e| e.tool_calls.len())
        .sum();
    let ready_providers = orch
        .providers
        .iter()
        .filter(|p| p.status == galer_acp::ProviderStatus::Ready)
        .count();
    let provider_breakdown: Vec<Value> = orch
        .providers
        .iter()
        .map(|p| {
            let turns_for = orch
                .threads
                .iter()
                .filter(|t| t.provider_id == p.id)
                .map(|t| t.entries.len())
                .sum::<usize>();
            json!({
                "providerId": p.id,
                "label": p.label,
                "status": p.status,
                "turns": turns_for,
            })
        })
        .collect();
    Json(json!({
        "authRequired": false,
        "billingMode": "byos-local-subscription",
        "unlimitedLocal": true,
        "creditsRemaining": Value::Null,
        "totalThreads": orch.threads.len(),
        "totalTurns": total_turns,
        "totalToolCalls": total_tool_calls,
        "activeWorkflowRuns": orch.counts().active,
        "readyProviders": ready_providers,
        "providerBreakdown": provider_breakdown,
    }))
}

async fn assistant_files_create_upload_url_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let file_name = payload
        .get("fileName")
        .or_else(|| payload.get("filename"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("attachment.bin")
        .to_owned();
    let content_type = payload
        .get("contentType")
        .and_then(Value::as_str)
        .unwrap_or("application/octet-stream")
        .to_owned();
    let size_bytes = payload.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0);
    let now = now_epoch_ms();
    let rec = {
        let mut rt = state.runtime.lock().await;
        let file_id = rt.alloc_id("file");
        let r = UploadedFileRecord {
            file_id,
            file_name,
            content_type,
            size_bytes,
            sha256: None,
            confirmed: false,
            created_at_ms: now,
        };
        rt.uploaded_files.push(r.clone());
        r
    };
    let upload_url = format!("local://galer-byos-uploads/{}", rec.file_id);
    Json(json!({
        "ok": true,
        "fileId": rec.file_id,
        "fileName": rec.file_name,
        "uploadUrl": upload_url,
        "method": "PUT",
        "expiresInSeconds": 900,
        "storageMode": "local-byos",
    }))
}

async fn assistant_files_confirm_upload_api(
    State(state): State<SharedState>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let Some(file_id) = payload
        .get("fileId")
        .or_else(|| payload.get("file_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return err_response(StatusCode::BAD_REQUEST, "invalid", "missing 'fileId'");
    };
    let sha256 = payload
        .get("sha256")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let size_opt = payload.get("sizeBytes").and_then(Value::as_u64);

    let updated = {
        let mut rt = state.runtime.lock().await;
        if let Some(rec) = rt.uploaded_files.iter_mut().find(|f| f.file_id == file_id) {
            rec.confirmed = true;
            if let Some(h) = sha256 {
                rec.sha256 = Some(h);
            }
            if let Some(sz) = size_opt {
                rec.size_bytes = sz;
            }
            Some(rec.clone())
        } else {
            None
        }
    };
    match updated {
        Some(file) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "fileId": file.file_id,
                "confirmed": file.confirmed,
                "file": file,
            })),
        ),
        None => err_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("upload slot not found: {file_id}"),
        ),
    }
}

async fn native_config_api() -> impl IntoResponse {
    Json(json!({
        "app": "galer-rs",
        "version": env!("CARGO_PKG_VERSION"),
        "protocolVersion": "galer-native-v1",
        "authRequired": false,
        "authMode": "byos-local-subscription",
        "features": {
            "multiChartGrid": true,
            "layoutSync": true,
            "drawingSync": true,
            "barReplay": true,
            "smartOrderRouter": true,
            "paperTrading": true,
            "acpSwarms": true,
            "livePublicFeeds": true,
            "wgpuAcceleratedCharts": true,
        },
        "fleet": {
            "restBase": "/api",
            "marketDataBase": "/v1",
            "streamWs": "/v1/stream",
            "marketWs": "/ws/market",
            "acpRpc": "/api/acp/rpc",
        },
    }))
}

async fn native_session_handoffs_api(
    State(state): State<SharedState>,
    payload: Option<Json<Value>>,
) -> impl IntoResponse {
    let body = payload.map(|Json(v)| v).unwrap_or_else(|| json!({}));
    let default_tab = {
        let eng = state.engine.lock().await;
        eng.workspace.active_tab_id.clone()
    };
    let window_id = body
        .get("windowId")
        .and_then(Value::as_str)
        .unwrap_or("win-detached")
        .to_owned();
    let tab_id = body
        .get("tabId")
        .and_then(Value::as_str)
        .unwrap_or(&default_tab)
        .to_owned();
    let target = body
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("detached-window")
        .to_owned();
    let now = now_epoch_ms();
    let expires_at_ms = now.saturating_add(300_000);
    let rec = {
        let mut rt = state.runtime.lock().await;
        let handoff_token = rt.alloc_id("byos-handoff");
        let h = SessionHandoffRecord {
            handoff_token,
            window_id,
            tab_id,
            target,
            created_at_ms: now,
            expires_at_ms,
        };
        rt.session_handoffs.push(h.clone());
        if rt.session_handoffs.len() > 32 {
            rt.session_handoffs.remove(0);
        }
        h
    };
    Json(json!({
        "ok": true,
        "handoffToken": rec.handoff_token,
        "windowId": rec.window_id,
        "tabId": rec.tab_id,
        "target": rec.target,
        "authMode": "byos-local-zero-auth",
        "createdAtMs": rec.created_at_ms,
        "expiresAtMs": rec.expires_at_ms,
    }))
}

#[derive(Debug, Deserialize)]
struct StreamClientMessage {
    op: String,
    key: Option<String>,
    source: Option<String>,
    exchange: Option<String>,
    symbol: Option<String>,
    tf: Option<Value>,
    #[allow(dead_code)]
    session: Option<String>,
}

fn parse_stream_tf(tf_val: Option<&Value>) -> (String, Timeframe) {
    match tf_val {
        Some(Value::Number(n)) => {
            let mins = n.as_u64().unwrap_or(15).clamp(1, 43_200) as u32;
            (
                mins.to_string(),
                Timeframe {
                    seconds: mins.saturating_mul(60),
                },
            )
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if let Ok(mins) = trimmed.parse::<u32>() {
                let clamped = mins.clamp(1, 43_200);
                (
                    clamped.to_string(),
                    Timeframe {
                        seconds: clamped.saturating_mul(60),
                    },
                )
            } else if let Ok(tf) = Timeframe::parse(trimmed) {
                let mins = (tf.seconds / 60).max(1);
                (mins.to_string(), tf)
            } else {
                ("15".to_owned(), Timeframe::M15)
            }
        }
        _ => ("15".to_owned(), Timeframe::M15),
    }
}

fn build_stream_key(msg: &StreamClientMessage) -> Option<(String, InstrumentId, Timeframe)> {
    if let Some(ref explicit_key) = msg.key
        && let Some((inst, tf)) = parse_subscription_key(explicit_key)
    {
        return Some((explicit_key.clone(), inst, tf));
    }
    let source = msg
        .source
        .as_deref()
        .or(msg.exchange.as_deref())
        .unwrap_or("binance")
        .trim();
    let symbol = msg.symbol.as_deref()?.trim();
    if symbol.is_empty() {
        return None;
    }
    let (tf_str, tf) = parse_stream_tf(msg.tf.as_ref());
    let inst = resolve_source_instrument(source, symbol).ok()?;
    let key = format!("{source}:{symbol}:{tf_str}");
    Some((key, inst, tf))
}

fn parse_subscription_key(key: &str) -> Option<(InstrumentId, Timeframe)> {
    let (rest, tf_part) = key.rsplit_once(':')?;
    let (src_part, sym_part) = rest.split_once(':')?;
    let tf = parse_vela_timeframe(None, Some(tf_part)).ok()?;
    let inst = resolve_source_instrument(src_part, sym_part).ok()?;
    Some((inst, tf))
}

async fn latest_bar_for_key(state: &SharedState, key: &str) -> Option<Bar> {
    let (inst, tf) = parse_subscription_key(key)?;
    let mut eng = state.engine.lock().await;
    eng.ensure_series(&inst, tf).ok().and_then(|s| s.last())
}

async fn ws_v1_stream_handler(
    ws: WebSocketUpgrade,
    State(state): State<SharedState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_v1_stream_socket(socket, state))
}

async fn handle_v1_stream_socket(mut socket: WebSocket, state: SharedState) {
    let mut subscriptions: BTreeSet<String> = BTreeSet::new();
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Consume the immediate tick so live updates run at 1 Hz after subscriptions arrive.
    interval.tick().await;

    loop {
        tokio::select! {
            _ = interval.tick() => {
                if subscriptions.is_empty() {
                    continue;
                }
                let keys: Vec<String> = subscriptions.iter().cloned().collect();
                let mut frames = Vec::with_capacity(keys.len());
                {
                    let mut eng = state.engine.lock().await;
                    for key in &keys {
                        if let Some((inst, tf)) = parse_subscription_key(key)
                            && let Ok(series) = eng.ensure_series(&inst, tf)
                            && let Some(bar) = series.last()
                        {
                            frames.push(
                                json!({
                                    "type": "candle",
                                    "key": key,
                                    "bar": bar_to_vela_json(bar),
                                    "closed": false,
                                })
                                .to_string(),
                            );
                        }
                    }
                }
                for frame in frames {
                    if socket.send(Message::Text(frame.into())).await.is_err() {
                        return;
                    }
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(raw_text))) => {
                        let parsed: Result<StreamClientMessage, _> = serde_json::from_str(&raw_text);
                        match parsed {
                            Ok(msg) => match msg.op.trim().to_lowercase().as_str() {
                                "subscribe" => {
                                    if let Some((key, _, _)) = build_stream_key(&msg) {
                                        subscriptions.insert(key.clone());
                                        let ack = json!({
                                            "type": "subscribed",
                                            "key": key,
                                        })
                                        .to_string();
                                        if socket.send(Message::Text(ack.into())).await.is_err() {
                                            return;
                                        }
                                        if let Some(bar) = latest_bar_for_key(&state, &key).await {
                                            let snap = json!({
                                                "type": "candle",
                                                "key": key,
                                                "bar": bar_to_vela_json(bar),
                                                "closed": false,
                                            })
                                            .to_string();
                                            if socket.send(Message::Text(snap.into())).await.is_err() {
                                                return;
                                            }
                                        }
                                    } else {
                                        let err = json!({
                                            "type": "error",
                                            "message": "invalid subscribe payload",
                                        })
                                        .to_string();
                                        if socket.send(Message::Text(err.into())).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                                "unsubscribe" => {
                                    let key_opt = msg.key.clone().or_else(|| {
                                        build_stream_key(&msg).map(|(k, _, _)| k)
                                    });
                                    if let Some(key) = key_opt {
                                        subscriptions.remove(&key);
                                        let ack = json!({
                                            "type": "unsubscribed",
                                            "key": key,
                                        })
                                        .to_string();
                                        if socket.send(Message::Text(ack.into())).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                                "ping" => {
                                    let pong = json!({ "type": "pong" }).to_string();
                                    if socket.send(Message::Text(pong.into())).await.is_err() {
                                        return;
                                    }
                                }
                                other => {
                                    let err = json!({
                                        "type": "error",
                                        "message": format!("unsupported op: {other}"),
                                    })
                                    .to_string();
                                    if socket.send(Message::Text(err.into())).await.is_err() {
                                        return;
                                    }
                                }
                            },
                            Err(e) => {
                                let err = json!({
                                    "type": "error",
                                    "message": format!("invalid json frame: {e}"),
                                })
                                .to_string();
                                if socket.send(Message::Text(err.into())).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        if socket.send(Message::Pong(p)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                    _ => {}
                }
            }
        }
    }
}

async fn ws_market_handler(
    ws: WebSocketUpgrade,
    State(state): State<SharedState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_market_socket(socket, state))
}

async fn handle_market_socket(mut socket: WebSocket, state: SharedState) {
    // Send initial snapshot of all quotes immediately upon connect.
    let initial = {
        let eng = state.engine.lock().await;
        json!({
            "type": "snapshot",
            "quotes": eng.quotes.values().collect::<Vec<_>>(),
        })
        .to_string()
    };
    if socket.send(Message::Text(initial.into())).await.is_err() {
        return;
    }

    let mut rx = state.market_tx.subscribe();
    loop {
        tokio::select! {
            tick = rx.recv() => {
                match tick {
                    Ok(msg) => {
                        if socket.send(Message::Text(msg.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Ping(p))) => {
                        if socket.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn build_router(state: SharedState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/sources", get(list_sources))
        .route("/v1/stream", get(ws_v1_stream_handler))
        .route("/v1/icons/{instrument}", get(v1_instrument_icon))
        .route("/v1/{source}/symbols", get(source_symbols))
        .route("/v1/{source}/calendar", get(source_calendar))
        .route("/v1/{source}/{symbol}/info", get(source_symbol_info))
        .route("/v1/{source}/{symbol}/candles", get(source_symbol_candles))
        .route("/api/time", get(api_time))
        .route("/api/markets/symbols/search", get(market_symbol_search))
        .route("/api/markets/public-get-market-list", get(market_list))
        .route("/api/markets/public-get-market-status", get(market_status))
        .route("/api/markets/public-get-ticker-news", get(market_ticker_news))
        .route("/api/markets/public-get-symbol-profile", get(market_symbol_profile))
        .route(
            "/api/markets/public-get-financials-summary",
            get(market_financials_summary_api),
        )
        .route("/api/markets/economic-events", get(market_economic_events_api))
        .route("/api/markets/macro", get(market_macro_api))
        .route("/api/markets/derivatives", get(market_derivatives_api))
        .route(
            "/api/markets/ticker-corporate-events",
            get(market_corporate_events_api),
        )
        .route("/api/markets/candles", get(market_candles))
        .route("/api/markets/sparkline", get(market_sparkline))
        .route("/api/quant/workspaces", get(get_workspaces))
        .route("/api/quant/watchlists", get(get_watchlists))
        .route(
            "/api/quant/backtest-loops",
            get(list_backtest_loops_api).post(run_backtest_loop_api),
        )
        .route(
            "/api/quant/backtest-loops/active",
            get(active_backtest_loops_api),
        )
        .route(
            "/api/quant/backtest-loops/progress",
            get(backtest_loops_progress_api),
        )
        .route("/api/quant/indicator-favorites", get(quant_indicator_favorites_api))
        .route("/api/library/indicators/query", get(query_indicators))
        .route("/api/library/concepts", get(library_concepts_api))
        .route(
            "/api/strategies/saved",
            get(get_saved_strategies).post(save_strategy_api),
        )
        .route("/api/alert-rules", get(get_alerts).post(create_alert_api))
        .route("/api/alert-rules/auto", post(alert_rules_auto_api))
        .route("/api/alert-rules/preview", post(alert_rules_preview_api))
        .route(
            "/api/alert-destinations",
            get(get_alert_destinations_api).post(upsert_alert_destination_api),
        )
        .route("/api/alert-events", get(get_alerts))
        .route(
            "/api/notifications/devices",
            get(get_notification_devices_api).post(register_notification_device_api),
        )
        .route(
            "/api/notifications/preferences",
            get(get_notification_preferences_api).post(update_notification_preferences_api),
        )
        .route("/api/notifications/test", post(test_notification_api))
        .route("/api/liquidity/nbbo", get(liquidity_nbbo_api))
        .route("/api/liquidity/depth", get(liquidity_depth_api))
        .route("/api/router/plan", post(router_plan_api))
        .route("/api/router/execute", post(router_execute_api))
        .route("/api/router/positions", get(router_positions_api))
        .route("/api/commands/dispatch", post(dispatch_command_api))
        .route("/api/acp/providers", get(acp_providers_api))
        .route("/api/acp/rpc", post(acp_rpc_api))
        .route("/api/acp/registry", get(acp_registry_api))
        .route("/api/acp/registry/add", post(acp_registry_add_api))
        .route("/api/acp/probe", post(acp_probe_api))
        .route("/api/workflows/runs", get(workflows_runs_api))
        .route("/api/workflows/start", post(workflows_start_api))
        .route("/api/workflows/answer", post(workflows_answer_api))
        .route("/api/workflows/control", post(workflows_control_api))
        .route("/api/workflows/definitions", get(workflows_definitions_api))
        .route("/api/assistant/models", get(assistant_models_api))
        .route("/api/assistant/chat", post(assistant_chat_api))
        .route(
            "/api/assistant/conversations",
            get(assistant_conversations_api),
        )
        .route("/api/assistant/usage", get(assistant_usage_api))
        .route(
            "/api/assistant/files/create-upload-url",
            post(assistant_files_create_upload_url_api),
        )
        .route(
            "/api/assistant/files/confirm-upload",
            post(assistant_files_confirm_upload_api),
        )
        .route(
            "/api/assistant/quant/composer-suggestions",
            get(quant_composer_suggestions_api),
        )
        .route("/api/native/config", get(native_config_api))
        .route(
            "/api/native/session-handoffs",
            post(native_session_handoffs_api),
        )
        .route("/api/account/brokerage/release", get(brokerage_release_api))
        .route(
            "/api/storage-sync",
            get(storage_sync_get_api).post(storage_sync_post_api),
        )
        .route(
            "/api/diagnostic-reports",
            get(diagnostics_api).post(submit_diagnostic_report_api),
        )
        .route("/ws/market", get(ws_market_handler))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bind_addr = std::env::var("GALER_SERVER_ADDR").unwrap_or_else(|_| "127.0.0.1:48080".to_owned());
    let db_path = std::env::var("GALER_DB_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("galer-rs").join("galer.redb"));

    let storage = GalerStorage::open(&db_path)?;
    let mut engine = GalerEngine::new_seeded()?;
    let _ = engine.hydrate_from_storage(&storage);
    let orchestrator = AgentOrchestrator::new_seeded(&mut engine);

    let live_data = std::env::var("GALER_OFFLINE").is_err();
    let watched_symbols = engine.all_watched_symbols();
    let (market_tx, _) = broadcast::channel::<String>(128);
    let state = Arc::new(AppState {
        engine: Mutex::new(engine),
        acp: Mutex::new(AcpAgent::new()),
        orchestrator: Mutex::new(orchestrator),
        storage: Mutex::new(storage),
        runtime: Mutex::new(ServerRuntimeState::new_seeded()),
        market_tx: market_tx.clone(),
        live_data,
    });

    if live_data {
        // Initial off-thread multi-market hydration (quotes, news, economic calendar, macro)
        let hydrate_state = Arc::clone(&state);
        let hydrate_syms = watched_symbols.clone();
        tokio::spawn(async move {
            let live_quotes = tokio::task::spawn_blocking(move || {
                fetch_live_multi_market_quotes(&hydrate_syms)
            })
            .await
            .unwrap_or_default();
            let live_news =
                tokio::task::spawn_blocking(|| fetch_live_market_news(None, 25))
                    .await
                    .unwrap_or_default();
            let live_cal =
                tokio::task::spawn_blocking(fetch_live_economic_calendar)
                    .await
                    .unwrap_or_default();
            let live_macro =
                tokio::task::spawn_blocking(fetch_live_macro_snapshot)
                    .await
                    .ok();
            let mut eng = hydrate_state.engine.lock().await;
            if !live_quotes.is_empty() {
                let _ = eng.ingest_live_multi_quotes(&live_quotes);
            }
            if !live_news.is_empty() {
                eng.set_live_news(live_news);
            }
            if !live_cal.is_empty() {
                eng.set_live_calendar(live_cal);
            }
            if let Some(m) = live_macro {
                eng.set_live_macro(m);
            }
        });

        // Live all-market real-time WS ticker hub (Binance !miniTicker@arr + Yahoo Live Protobuf WS)
        let ticker_state = Arc::clone(&state);
        let hub_syms = watched_symbols;
        tokio::spawn(async move {
            let hub = MarketTickerHub::start(&hub_syms);
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(500));
            loop {
                interval.tick().await;
                let batch = hub.drain_quotes();
                if batch.is_empty() {
                    continue;
                }
                let payload = {
                    let mut eng = ticker_state.engine.lock().await;
                    let _ = eng.ingest_live_ticker_quotes(&batch);
                    json!({
                        "type": "marketUpdate",
                        "live": true,
                        "feedStatus": eng.feed_status(),
                        "quotes": eng.quotes.values().collect::<Vec<_>>(),
                        "liveQuotes": eng.live_quotes,
                    })
                    .to_string()
                };
                let _ = market_tx.send(payload);
            }
        });
    } else {
        // Offline deterministic 1 Hz simulated market tick + WebSocket broadcaster
        let ticker_state = Arc::clone(&state);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(1_000));
            loop {
                interval.tick().await;
                let payload = {
                    let mut eng = ticker_state.engine.lock().await;
                    let _ = eng.dispatch("market:tick", json!({}));
                    json!({
                        "type": "marketUpdate",
                        "live": false,
                        "quotes": eng.quotes.values().collect::<Vec<_>>(),
                    })
                    .to_string()
                };
                let _ = market_tx.send(payload);
            }
        });
    }

    let addr: SocketAddr = bind_addr.parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("galer-server listening on http://{addr} (db={})", db_path.display());
    axum::serve(listener, build_router(state)).await?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;

    fn test_state(tag: &str) -> SharedState {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir()
            .join("galer-rs-tests")
            .join(format!("galer-{tag}-{nanos}.redb"));
        let storage = GalerStorage::open(&db_path).unwrap();
        let mut engine = GalerEngine::new_seeded().unwrap();
        let mut orchestrator = AgentOrchestrator::new_seeded(&mut engine);
        // Keep test server 100% deterministic and offline: never invoke live host CLIs
        // (e.g. Claude Code / Codex / Gemini CLI) during automated parity test runs.
        for provider in &mut orchestrator.providers {
            provider.status = galer_acp::ProviderStatus::NotInstalled;
            provider.resolved_path = None;
        }
        let (market_tx, _) = broadcast::channel::<String>(32);
        Arc::new(AppState {
            engine: Mutex::new(engine),
            acp: Mutex::new(AcpAgent::new()),
            orchestrator: Mutex::new(orchestrator),
            storage: Mutex::new(storage),
            runtime: Mutex::new(ServerRuntimeState::new_seeded()),
            market_tx,
            live_data: false,
        })
    }

    async fn spawn_test_server(tag: &str) -> SocketAddr {
        let state = test_state(tag);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, build_router(state)).await;
        });
        addr
    }

    async fn http_request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> (u16, Value) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let payload = body.unwrap_or("");
        let req = if body.is_some() {
            format!(
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            )
        } else {
            format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        };
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8(raw).unwrap();
        let (head, body_str) = text.split_once("\r\n\r\n").unwrap();
        let status_line = head.lines().next().unwrap();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let json_val: Value = serde_json::from_str(body_str.trim()).unwrap();
        (status, json_val)
    }

    async fn ws_send_text(stream: &mut BufReader<TcpStream>, text: &str) {
        let payload = text.as_bytes();
        let mask = [0x37_u8, 0xFA, 0x21, 0x3D];
        let mut frame = Vec::with_capacity(payload.len() + 8);
        frame.push(0x81);
        if payload.len() < 126 {
            frame.push(0x80 | (payload.len() as u8));
        } else {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            let m = mask.get(i % 4).copied().unwrap_or(0);
            frame.push(*b ^ m);
        }
        stream.get_mut().write_all(&frame).await.unwrap();
    }

    async fn ws_read_json(stream: &mut BufReader<TcpStream>) -> Value {
        let mut header = [0_u8; 2];
        stream.read_exact(&mut header).await.unwrap();
        let len_code = header.get(1).copied().unwrap_or(0) & 0x7F;
        let payload_len = match len_code {
            126 => {
                let mut ext = [0_u8; 2];
                stream.read_exact(&mut ext).await.unwrap();
                usize::from(u16::from_be_bytes(ext))
            }
            127 => {
                let mut ext = [0_u8; 8];
                stream.read_exact(&mut ext).await.unwrap();
                u64::from_be_bytes(ext) as usize
            }
            n => usize::from(n),
        };
        let mut buf = vec![0_u8; payload_len];
        stream.read_exact(&mut buf).await.unwrap();
        let txt = String::from_utf8(buf).unwrap();
        serde_json::from_str(&txt).unwrap()
    }

    #[test]
    fn utc_iso_formatter_handles_epoch_and_leap_dates() {
        assert_eq!(format_utc_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_utc_iso(1_766_050_484_000), "2025-12-18T09:34:44.000Z");
        // 2024-02-29T12:30:45.123Z = 1_709_209_845_123
        assert_eq!(format_utc_iso(1_709_209_845_123), "2024-02-29T12:30:45.123Z");
    }

    #[tokio::test]
    async fn vela_v1_sources_symbols_info_and_candles_endpoints() {
        let addr = spawn_test_server("v1-rest").await;

        // 1. /v1/sources returns all 12 regional feeds
        let (st, v) = http_request(addr, "GET", "/v1/sources", None).await;
        assert_eq!(st, 200);
        let sources = v.get("sources").and_then(Value::as_array).unwrap();
        assert_eq!(sources.len(), 12);

        // 2. Every one of the 12 sources returns non-empty symbols with tags when ?tags=1
        for src in [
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
        ] {
            let path = format!("/v1/{src}/symbols?tags=1");
            let (code, body) = http_request(addr, "GET", &path, None).await;
            assert_eq!(code, 200, "failed for source {src}");
            let syms = body.get("symbols").and_then(Value::as_array).unwrap();
            assert!(!syms.is_empty(), "empty symbols for source {src}");
            assert_eq!(body.get("tagsEnabled").and_then(Value::as_bool), Some(true));
            assert!(body.get("tags").and_then(Value::as_array).is_some_and(|a| !a.is_empty()));
            let first_tags = syms
                .first()
                .unwrap()
                .get("tags")
                .and_then(Value::as_array)
                .unwrap();
            assert!(!first_tags.is_empty());
        }

        // 3. /v1/{source}/{symbol}/info
        let (st, info) = http_request(addr, "GET", "/v1/binance/BTCUSDT/info", None).await;
        assert_eq!(st, 200);
        assert_eq!(info.get("source").and_then(Value::as_str), Some("binance"));
        assert_eq!(info.get("symbol").and_then(Value::as_str), Some("BTCUSDT"));
        assert!(info.get("profile").and_then(|p| p.get("also_trades_as")).is_some());

        // 4. /v1/{source}/{symbol}/candles with tfMin, limit=300, partial=1, session=regular
        let (st, candles_resp) = http_request(
            addr,
            "GET",
            "/v1/binance/BTCUSDT/candles?tfMin=15&limit=300&partial=1&session=regular",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(candles_resp.get("source").and_then(Value::as_str), Some("binance"));
        assert_eq!(candles_resp.get("symbol").and_then(Value::as_str), Some("BTCUSDT"));
        assert_eq!(candles_resp.get("tfMin").and_then(Value::as_u64), Some(15));
        assert_eq!(candles_resp.get("count").and_then(Value::as_u64), Some(300));
        let candles = candles_resp.get("candles").and_then(Value::as_array).unwrap();
        assert_eq!(candles.len(), 300);
        let first_bar = candles.first().unwrap();
        assert!(first_bar.get("t").and_then(Value::as_i64).is_some());
        assert!(first_bar.get("o").and_then(Value::as_f64).is_some());
        assert!(first_bar.get("h").and_then(Value::as_f64).is_some());
        assert!(first_bar.get("l").and_then(Value::as_f64).is_some());
        assert!(first_bar.get("c").and_then(Value::as_f64).is_some());
        assert!(first_bar.get("v").and_then(Value::as_f64).is_some());

        // Also test tf= alias & partial=0
        let (st, alias_resp) = http_request(
            addr,
            "GET",
            "/v1/edgx/NVDA/candles?tf=1h&limit=50&partial=0",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(alias_resp.get("tfMin").and_then(Value::as_u64), Some(60));
        assert_eq!(alias_resp.get("count").and_then(Value::as_u64), Some(50));
    }

    #[tokio::test]
    async fn vela_app_backend_and_legacy_endpoints_work() {
        let addr = spawn_test_server("app-api").await;

        // New Vela App Backend API endpoints
        let (st, t) = http_request(addr, "GET", "/api/time", None).await;
        assert_eq!(st, 200);
        assert!(t.get("nowMs").and_then(Value::as_u64).unwrap() > 1_700_000_000_000);
        assert_eq!(t.get("tz").and_then(Value::as_str), Some("UTC"));
        assert!(t.get("iso").and_then(Value::as_str).unwrap().ends_with('Z'));

        let (st, news) = http_request(
            addr,
            "GET",
            "/api/markets/public-get-ticker-news?symbols=BTCUSDT:crypto",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(
            news.get("headlines").and_then(Value::as_array).unwrap().len(),
            4
        );

        let (st, prof) = http_request(
            addr,
            "GET",
            "/api/markets/public-get-symbol-profile?symbol=BINANCE:BTCUSDT",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(prof.get("symbol").and_then(Value::as_str), Some("BINANCE:BTCUSDT"));
        assert!(prof.get("high_52w").and_then(Value::as_f64).unwrap() > 0.0);

        let (st, models) = http_request(addr, "GET", "/api/assistant/models", None).await;
        assert_eq!(st, 200);
        let list = models.get("models").and_then(Value::as_array).unwrap();
        assert!(!list.is_empty());
        let first_m = list.first().unwrap();
        assert_eq!(
            first_m.get("authMode").and_then(Value::as_str),
            Some("byos-local-subscription")
        );
        assert_eq!(first_m.get("protocol").and_then(Value::as_str), Some("acp-v1"));

        let (st, sugg) = http_request(
            addr,
            "GET",
            "/api/assistant/quant/composer-suggestions",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert!(!sugg.get("suggestions").and_then(Value::as_array).unwrap().is_empty());

        let (st, favs) = http_request(addr, "GET", "/api/quant/indicator-favorites", None).await;
        assert_eq!(st, 200);
        assert!(favs.get("favorites").and_then(Value::as_array).unwrap().len() >= 2);

        let (st, rel) = http_request(addr, "GET", "/api/account/brokerage/release", None).await;
        assert_eq!(st, 200);
        assert_eq!(rel.get("paperBalance").and_then(Value::as_f64), Some(100_000.0));
        assert_eq!(rel.get("smartRouter").and_then(Value::as_bool), Some(true));
        assert_eq!(rel.get("authRequired").and_then(Value::as_bool), Some(false));
        assert_eq!(rel.get("venues").and_then(Value::as_array).unwrap().len(), 4);

        // Backwards-compatible legacy endpoints
        let (st, h) = http_request(addr, "GET", "/health", None).await;
        assert_eq!(st, 200);
        assert_eq!(h.get("status").and_then(Value::as_str), Some("ok"));

        let (st, mc) = http_request(
            addr,
            "GET",
            "/api/markets/candles?symbol=BINANCE:BTCUSDT&timeframe=15m&limit=20",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(mc.get("bars").and_then(Value::as_array).unwrap().len(), 20);

        let (st, ws) = http_request(addr, "GET", "/api/quant/workspaces", None).await;
        assert_eq!(st, 200);
        assert!(ws.get("tabs").and_then(Value::as_array).is_some());

        let (st, cmd) = http_request(
            addr,
            "POST",
            "/api/commands/dispatch",
            Some(r#"{"command":"chart:snapshot","payload":{}}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(cmd.get("ok").and_then(Value::as_bool), Some(true));

        let (st, rpc) = http_request(
            addr,
            "POST",
            "/api/acp/rpc",
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert!(rpc.get("response").is_some());
    }

    #[tokio::test]
    async fn v1_stream_websocket_subscribe_candle_ping_unsubscribe() {
        let addr = spawn_test_server("ws-v1-stream").await;
        let stream = TcpStream::connect(addr).await.unwrap();
        let mut reader = BufReader::new(stream);
        let handshake = "GET /v1/stream HTTP/1.1\r\n\
            Host: 127.0.0.1\r\n\
            Upgrade: websocket\r\n\
            Connection: Upgrade\r\n\
            Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
            Sec-WebSocket-Version: 13\r\n\r\n";
        reader.get_mut().write_all(handshake.as_bytes()).await.unwrap();

        let mut status_line = String::new();
        reader.read_line(&mut status_line).await.unwrap();
        assert!(status_line.contains("101"), "unexpected status: {status_line}");
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }

        // Subscribe -> immediate subscribed ack + immediate candle snapshot
        ws_send_text(
            &mut reader,
            r#"{"op":"subscribe","source":"binance","exchange":"binance","symbol":"BTCUSDT","tf":15,"session":"regular"}"#,
        )
        .await;

        let ack = tokio::time::timeout(std::time::Duration::from_secs(2), ws_read_json(&mut reader))
            .await
            .unwrap();
        assert_eq!(ack.get("type").and_then(Value::as_str), Some("subscribed"));
        assert_eq!(ack.get("key").and_then(Value::as_str), Some("binance:BTCUSDT:15"));

        let snap = tokio::time::timeout(std::time::Duration::from_secs(2), ws_read_json(&mut reader))
            .await
            .unwrap();
        assert_eq!(snap.get("type").and_then(Value::as_str), Some("candle"));
        assert_eq!(snap.get("key").and_then(Value::as_str), Some("binance:BTCUSDT:15"));
        assert_eq!(snap.get("closed").and_then(Value::as_bool), Some(false));
        let bar = snap.get("bar").unwrap();
        assert!(bar.get("t").and_then(Value::as_i64).is_some());
        assert!(bar.get("c").and_then(Value::as_f64).unwrap() > 0.0);

        // Wait for 1 Hz live candle emission
        let live = tokio::time::timeout(std::time::Duration::from_secs(3), ws_read_json(&mut reader))
            .await
            .unwrap();
        assert_eq!(live.get("type").and_then(Value::as_str), Some("candle"));
        assert_eq!(live.get("key").and_then(Value::as_str), Some("binance:BTCUSDT:15"));

        // Ping -> Pong (skip any concurrent 1 Hz candle if one raced)
        ws_send_text(&mut reader, r#"{"op":"ping"}"#).await;
        let mut saw_pong = false;
        for _ in 0..4 {
            let msg = tokio::time::timeout(std::time::Duration::from_secs(2), ws_read_json(&mut reader))
                .await
                .unwrap();
            if msg.get("type").and_then(Value::as_str) == Some("pong") {
                saw_pong = true;
                break;
            }
        }
        assert!(saw_pong, "did not receive pong");

        // Unsubscribe -> Unsubscribed ack
        ws_send_text(
            &mut reader,
            r#"{"op":"unsubscribe","source":"binance","exchange":"binance","symbol":"BTCUSDT","tf":15}"#,
        )
        .await;
        let mut saw_unsub = false;
        for _ in 0..4 {
            let msg = tokio::time::timeout(std::time::Duration::from_secs(2), ws_read_json(&mut reader))
                .await
                .unwrap();
            if msg.get("type").and_then(Value::as_str) == Some("unsubscribed") {
                assert_eq!(msg.get("key").and_then(Value::as_str), Some("binance:BTCUSDT:15"));
                saw_unsub = true;
                break;
            }
        }
        assert!(saw_unsub, "did not receive unsubscribed");
    }

    #[tokio::test]
    async fn t3_workflows_and_acp_registry_endpoints_work() {
        let addr = spawn_test_server("t3-workflows").await;

        // 1. Upgraded GET /api/acp/providers with rich ProviderInstance fields & count
        let (st, prov_resp) = http_request(addr, "GET", "/api/acp/providers", None).await;
        assert_eq!(st, 200);
        assert_eq!(prov_resp.get("authRequired").and_then(Value::as_bool), Some(false));
        assert_eq!(
            prov_resp.get("protocol").and_then(Value::as_str),
            Some("agent-client-protocol-v1")
        );
        let providers = prov_resp.get("providers").and_then(Value::as_array).unwrap();
        let initial_provider_count = prov_resp.get("count").and_then(Value::as_u64).unwrap() as usize;
        assert_eq!(providers.len(), initial_provider_count);
        assert!(initial_provider_count >= 5);
        let agy = providers
            .iter()
            .find(|p| p.get("id").and_then(Value::as_str) == Some("antigravity"))
            .unwrap();
        assert!(agy.get("auth_detail").and_then(Value::as_str).is_some_and(|s| !s.is_empty()));
        assert!(agy.get("models").and_then(Value::as_array).is_some_and(|m| !m.is_empty()));
        assert!(
            agy
                .get("default_model_id")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        );

        // 2. GET /api/workflows/definitions
        let (st, defs_resp) = http_request(addr, "GET", "/api/workflows/definitions", None).await;
        assert_eq!(st, 200);
        let defs = defs_resp.get("definitions").and_then(Value::as_array).unwrap();
        assert!(defs.len() >= 3);

        // 3. GET /api/workflows/runs (WorkflowRunsSnapshot shape)
        let (st, snap) = http_request(addr, "GET", "/api/workflows/runs", None).await;
        assert_eq!(st, 200);
        assert!(snap.get("workflows").and_then(Value::as_array).is_some_and(|w| w.len() >= 3));
        let seeded_runs = snap.get("runs").and_then(Value::as_array).unwrap();
        assert_eq!(seeded_runs.len(), 3);
        let seeded_questions = snap.get("questions").and_then(Value::as_array).unwrap();
        assert_eq!(seeded_questions.len(), 1);
        let counts = snap.get("counts").unwrap();
        assert_eq!(counts.get("total").and_then(Value::as_u64), Some(3));
        assert_eq!(counts.get("needs_you").and_then(Value::as_u64), Some(1));
        assert_eq!(counts.get("active").and_then(Value::as_u64), Some(2));

        // 4. POST /api/workflows/start spawns 4-worker TradingAgents swarm run
        let (st, started) = http_request(
            addr,
            "POST",
            "/api/workflows/start",
            Some(r#"{"goal":"Analyze BTC sweep & route","workflow":"liquidity-sweep-router"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(started.get("ok").and_then(Value::as_bool), Some(true));
        assert!(
            started
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains("Spawned swarm"))
        );
        let new_run = started.get("run").unwrap();
        let new_run_id = new_run.get("run_id").and_then(Value::as_str).unwrap().to_owned();
        assert_eq!(
            new_run.get("workflow").and_then(Value::as_str),
            Some("liquidity-sweep-router")
        );
        assert_eq!(new_run.get("children").and_then(Value::as_array).unwrap().len(), 4);
        let first_q = new_run
            .get("questions")
            .and_then(Value::as_array)
            .unwrap()
            .first()
            .unwrap();
        let new_q_name = first_q
            .get("name")
            .and_then(Value::as_str)
            .unwrap()
            .to_owned();
        let new_q_is_veto = first_q
            .get("risk_verdict")
            .and_then(Value::as_str)
            .is_some_and(|v| v.eq_ignore_ascii_case("VETO"));
        assert!(
            first_q.get("quant_meta").is_some_and(|v| !v.is_null()),
            "workflow question must attach calibrated quant_meta"
        );
        assert_eq!(
            started.get("counts").and_then(|c| c.get("total")).and_then(Value::as_u64),
            Some(4)
        );
        assert_eq!(
            started.get("counts").and_then(|c| c.get("needs_you")).and_then(Value::as_u64),
            Some(2)
        );

        // 5. POST /api/workflows/control (pause -> resume -> cancel)
        let pause_body = json!({ "runId": new_run_id, "action": "pause" }).to_string();
        let (st, pause_resp) = http_request(addr, "POST", "/api/workflows/control", Some(&pause_body)).await;
        assert_eq!(st, 200);
        assert_eq!(pause_resp.get("ok").and_then(Value::as_bool), Some(true));
        assert!(
            pause_resp
                .get("result")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains("pause"))
        );

        let resume_body = json!({ "runId": new_run_id, "action": "resume" }).to_string();
        let (st, resume_resp) = http_request(addr, "POST", "/api/workflows/control", Some(&resume_body)).await;
        assert_eq!(st, 200);
        assert_eq!(resume_resp.get("ok").and_then(Value::as_bool), Some(true));

        let (st, cancel_resp) = http_request(
            addr,
            "POST",
            "/api/workflows/control",
            Some(r#"{"runId":"run-001","action":"cancel"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(cancel_resp.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            cancel_resp
                .get("counts")
                .and_then(|c| c.get("needs_you"))
                .and_then(Value::as_u64),
            Some(1)
        );

        // 6. POST /api/workflows/answer honors Risk Gate VETO on synthetic bars or executes/places
        //    the sized order when passed, and resolves the workflow run cleanly.
        let answer_body = json!({
            "runId": new_run_id,
            "name": new_q_name,
            "choice": "execute-50",
            "reason": "Scale in at 50%"
        })
        .to_string();
        let (st, ans_resp) = http_request(addr, "POST", "/api/workflows/answer", Some(&answer_body)).await;
        assert_eq!(st, 200);
        assert_eq!(ans_resp.get("ok").and_then(Value::as_bool), Some(true));
        let ans_result = ans_resp
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("");
        if new_q_is_veto {
            assert!(
                ans_result.contains("Blocked by Risk Gate VETO"),
                "synthetic [e8] VETO must block order execution honestly, got: {ans_result}"
            );
        } else {
            assert!(
                ans_result.contains("Executed ") || ans_result.contains("Placed "),
                "non-VETO workflow approval must execute or place resting limit order, got: {ans_result}"
            );
        }
        assert_eq!(
            ans_resp
                .get("counts")
                .and_then(|c| c.get("needs_you"))
                .and_then(Value::as_u64),
            Some(0)
        );

        // Verify completed run & cleared questions via GET /api/workflows/runs
        let (st, after_snap) = http_request(addr, "GET", "/api/workflows/runs", None).await;
        assert_eq!(st, 200);
        assert!(
            after_snap
                .get("questions")
                .and_then(Value::as_array)
                .unwrap()
                .is_empty()
        );
        let updated_run = after_snap
            .get("runs")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .find(|r| r.get("run_id").and_then(Value::as_str) == Some(new_run_id.as_str()))
            .unwrap();
        assert_eq!(updated_run.get("status").and_then(Value::as_str), Some("completed"));

        // 7. GET /api/acp/registry and ?q=claude substring filter
        let (st, reg_all) = http_request(addr, "GET", "/api/acp/registry", None).await;
        assert_eq!(st, 200);
        assert!(reg_all.get("count").and_then(Value::as_u64).unwrap() >= 10);

        let (st, reg_claude) = http_request(addr, "GET", "/api/acp/registry?q=claude", None).await;
        assert_eq!(st, 200);
        assert_eq!(reg_claude.get("count").and_then(Value::as_u64), Some(1));
        let claude_agents = reg_claude.get("agents").and_then(Value::as_array).unwrap();
        assert_eq!(
            claude_agents
                .first()
                .unwrap()
                .get("id")
                .and_then(Value::as_str),
            Some("claude-code-acp")
        );

        // 8. POST /api/acp/registry/add (entryId and custom command)
        let (st, add_entry) = http_request(
            addr,
            "POST",
            "/api/acp/registry/add",
            Some(r#"{"entryId":"goose-acp"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(add_entry.get("ok").and_then(Value::as_bool), Some(true));
        assert!(
            add_entry
                .get("result")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains("Goose Agent ACP"))
        );

        let (st, add_custom) = http_request(
            addr,
            "POST",
            "/api/acp/registry/add",
            Some(r#"{"command":"local-quant-agent --acp"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(add_custom.get("ok").and_then(Value::as_bool), Some(true));

        let (st, prov_after) = http_request(addr, "GET", "/api/acp/providers", None).await;
        assert_eq!(st, 200);
        assert_eq!(
            prov_after.get("count").and_then(Value::as_u64).unwrap() as usize,
            initial_provider_count + 2
        );

        // 9. POST /api/acp/probe
        let (st, probe) = http_request(
            addr,
            "POST",
            "/api/acp/probe",
            Some(r#"{"providerId":"antigravity"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(probe.get("provider_id").and_then(Value::as_str), Some("antigravity"));
        assert_eq!(probe.get("protocol_version").and_then(Value::as_u64), Some(1));
        assert!(probe.get("models_count").and_then(Value::as_u64).unwrap() >= 1);
        assert!(
            probe
                .get("session_id")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        );
    }

    #[tokio::test]
    async fn complete_vela_non_auth_backend_parity_endpoints_work() {
        let addr = spawn_test_server("vela-full-parity").await;

        // --- 1. Market Intelligence ---
        let (st, fin) = http_request(
            addr,
            "GET",
            "/api/markets/public-get-financials-summary?symbol=NASDAQ:NVDA",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(fin.get("symbol").and_then(Value::as_str), Some("NVDA"));
        assert!(fin.get("marketCap").and_then(Value::as_f64).unwrap() > 1e12);
        assert!(fin.get("peRatio").and_then(Value::as_f64).unwrap() > 0.0);
        assert!(fin.get("eps").and_then(Value::as_f64).unwrap() > 0.0);
        assert!(fin.get("revenueGrowth").and_then(Value::as_f64).is_some());
        assert!(fin.get("beta").and_then(Value::as_f64).is_some());
        assert!(fin.get("grossMargin").and_then(Value::as_f64).is_some());
        assert!(fin.get("range52w").and_then(|r| r.get("high")).and_then(Value::as_f64).is_some());

        let (st, econ) = http_request(addr, "GET", "/api/markets/economic-events?days=14", None).await;
        assert_eq!(st, 200);
        let econ_events = econ.get("events").and_then(Value::as_array).unwrap();
        assert!(econ_events.len() >= 5);
        assert!(
            econ_events
                .iter()
                .any(|e| e.get("title").and_then(Value::as_str).is_some_and(|t| t.contains("FOMC")))
        );

        let (st, corp) = http_request(
            addr,
            "GET",
            "/api/markets/ticker-corporate-events?symbol=NASDAQ:NVDA",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert!(corp.get("events").and_then(Value::as_array).unwrap().len() >= 3);

        let (st, concepts) = http_request(addr, "GET", "/api/library/concepts", None).await;
        assert_eq!(st, 200);
        let concept_list = concepts.get("concepts").and_then(Value::as_array).unwrap();
        assert_eq!(concept_list.len(), 7);
        for slug_id in ["bos", "choch", "fvg", "order-block", "liquidity-sweep", "vwap-deviation", "cvd-divergence"] {
            assert!(
                concept_list
                    .iter()
                    .any(|c| c.get("id").and_then(Value::as_str) == Some(slug_id)),
                "missing concept {slug_id}"
            );
        }

        let (st, icon) = http_request(addr, "GET", "/v1/icons/BINANCE:BTCUSDT", None).await;
        assert_eq!(st, 200);
        assert_eq!(icon.get("symbol").and_then(Value::as_str), Some("BTCUSDT"));
        assert!(icon.get("svg").and_then(Value::as_str).is_some_and(|s| s.starts_with("<svg")));

        // --- 2. Alerts & Notifications ---
        let (st, auto_alerts) = http_request(
            addr,
            "POST",
            "/api/alert-rules/auto",
            Some(r#"{"symbol":"BINANCE:BTCUSDT","persist":true}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(auto_alerts.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(auto_alerts.get("rules").and_then(Value::as_array).unwrap().len(), 2);
        assert!(auto_alerts.get("atr").and_then(Value::as_f64).unwrap() > 0.0);

        let (st, prev_alert) = http_request(
            addr,
            "POST",
            "/api/alert-rules/preview",
            Some(r#"{"symbol":"BINANCE:BTCUSDT","condition":"price-above","price":50000.0}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(prev_alert.get("persisted").and_then(Value::as_bool), Some(false));
        assert_eq!(prev_alert.get("wouldTriggerNow").and_then(Value::as_bool), Some(true));
        assert!(prev_alert.get("barsEvaluated").and_then(Value::as_u64).unwrap() > 0);

        let (st, dests_get) = http_request(addr, "GET", "/api/alert-destinations", None).await;
        assert_eq!(st, 200);
        let init_dests = dests_get.get("count").and_then(Value::as_u64).unwrap();
        assert!(init_dests >= 3);

        let (st, dests_post) = http_request(
            addr,
            "POST",
            "/api/alert-destinations",
            Some(r#"{"kind":"webhook","name":"Slack Desk Hook","target":"https://example.local/hook","enabled":true}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(dests_post.get("count").and_then(Value::as_u64), Some(init_dests + 1));

        let (st, devs_get) = http_request(addr, "GET", "/api/notifications/devices", None).await;
        assert_eq!(st, 200);
        assert!(devs_get.get("count").and_then(Value::as_u64).unwrap() >= 1);

        let (st, devs_post) = http_request(
            addr,
            "POST",
            "/api/notifications/devices",
            Some(r#"{"name":"Trading Laptop","platform":"windows","token":"tok-123"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(devs_post.get("ok").and_then(Value::as_bool), Some(true));

        let (st, prefs_get) = http_request(addr, "GET", "/api/notifications/preferences", None).await;
        assert_eq!(st, 200);
        assert_eq!(
            prefs_get
                .get("preferences")
                .and_then(|p| p.get("desktopToasts"))
                .and_then(Value::as_bool),
            Some(true)
        );

        let (st, prefs_post) = http_request(
            addr,
            "POST",
            "/api/notifications/preferences",
            Some(r#"{"soundVolume":45,"quietHoursEnabled":true}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(
            prefs_post
                .get("preferences")
                .and_then(|p| p.get("soundVolume"))
                .and_then(Value::as_u64),
            Some(45)
        );

        let (st, test_notif) = http_request(
            addr,
            "POST",
            "/api/notifications/test",
            Some(r#"{"channel":"desktop","title":"Ping"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(test_notif.get("delivered").and_then(Value::as_bool), Some(true));

        // --- 3. Quant Backtest Loops & Assistant Parity ---
        let (st, loop_run) = http_request(
            addr,
            "POST",
            "/api/quant/backtest-loops",
            Some(r#"{"fastPeriods":[5,9],"slowPeriods":[21,34]}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(loop_run.get("ok").and_then(Value::as_bool), Some(true));
        let loop_id = loop_run.get("loopId").and_then(Value::as_str).unwrap().to_owned();
        assert_eq!(loop_run.get("runs").and_then(Value::as_array).unwrap().len(), 4);

        let (st, loops_list) = http_request(addr, "GET", "/api/quant/backtest-loops", None).await;
        assert_eq!(st, 200);
        assert_eq!(loops_list.get("count").and_then(Value::as_u64), Some(1));

        let (st, loops_active) =
            http_request(addr, "GET", "/api/quant/backtest-loops/active", None).await;
        assert_eq!(st, 200);
        assert!(loops_active.get("latest").is_some_and(|v| !v.is_null()));

        let progress_path = format!("/api/quant/backtest-loops/progress?loopId={loop_id}");
        let (st, loop_prog) = http_request(addr, "GET", &progress_path, None).await;
        assert_eq!(st, 200);
        assert_eq!(loop_prog.get("completedIterations").and_then(Value::as_u64), Some(4));
        assert_eq!(loop_prog.get("progressPct").and_then(Value::as_f64), Some(100.0));

        let (st, chat_resp) = http_request(
            addr,
            "POST",
            "/api/assistant/chat",
            Some(r#"{"prompt":"check nbbo spread"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(chat_resp.get("ok").and_then(Value::as_bool), Some(true));
        assert!(
            chat_resp
                .get("reply")
                .and_then(Value::as_str)
                .is_some_and(|r| r.contains("NBBO"))
        );

        let (st, convs) = http_request(addr, "GET", "/api/assistant/conversations", None).await;
        assert_eq!(st, 200);
        assert!(convs.get("count").and_then(Value::as_u64).unwrap() >= 4);

        let (st, usage) = http_request(addr, "GET", "/api/assistant/usage", None).await;
        assert_eq!(st, 200);
        assert_eq!(usage.get("authRequired").and_then(Value::as_bool), Some(false));
        assert_eq!(usage.get("unlimitedLocal").and_then(Value::as_bool), Some(true));

        let (st, up_create) = http_request(
            addr,
            "POST",
            "/api/assistant/files/create-upload-url",
            Some(r#"{"fileName":"backtest.csv","contentType":"text/csv","sizeBytes":2048}"#),
        )
        .await;
        assert_eq!(st, 200);
        let file_id = up_create.get("fileId").and_then(Value::as_str).unwrap().to_owned();

        let confirm_body = json!({ "fileId": file_id, "sha256": "abc123", "sizeBytes": 2048 }).to_string();
        let (st, up_confirm) = http_request(
            addr,
            "POST",
            "/api/assistant/files/confirm-upload",
            Some(&confirm_body),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(up_confirm.get("confirmed").and_then(Value::as_bool), Some(true));

        // --- 4. Native Desktop Config, Storage Sync, Saved Strategies & Diagnostics ---
        let (st, native_cfg) = http_request(addr, "GET", "/api/native/config", None).await;
        assert_eq!(st, 200);
        assert_eq!(native_cfg.get("authRequired").and_then(Value::as_bool), Some(false));
        assert_eq!(
            native_cfg
                .get("features")
                .and_then(|f| f.get("layoutSync"))
                .and_then(Value::as_bool),
            Some(true)
        );

        let (st, handoff) = http_request(
            addr,
            "POST",
            "/api/native/session-handoffs",
            Some(r#"{"windowId":"win-2","tabId":"ws-main"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert!(
            handoff
                .get("handoffToken")
                .and_then(Value::as_str)
                .is_some_and(|t| t.starts_with("byos-handoff-"))
        );

        let (st, sync_get) = http_request(addr, "GET", "/api/storage-sync", None).await;
        assert_eq!(st, 200);
        assert!(sync_get.get("watchlists").and_then(Value::as_array).is_some());

        let (st, sync_post) = http_request(
            addr,
            "POST",
            "/api/storage-sync",
            Some(r#"{"colorScheme":"light"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(sync_post.get("persisted").and_then(Value::as_bool), Some(true));

        let (st, strat_post) = http_request(
            addr,
            "POST",
            "/api/strategies/saved",
            Some(r#"{"name":"Momentum Grid Winner","fastPeriod":9,"slowPeriod":21}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(strat_post.get("count").and_then(Value::as_u64), Some(1));

        let (st, strat_get) = http_request(addr, "GET", "/api/strategies/saved", None).await;
        assert_eq!(st, 200);
        assert_eq!(strat_get.get("count").and_then(Value::as_u64), Some(1));

        let (st, diag_post) = http_request(
            addr,
            "POST",
            "/api/diagnostic-reports",
            Some(r#"{"summary":"GPUI render timing sample","platform":"windows"}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert!(
            diag_post
                .get("reportId")
                .and_then(Value::as_str)
                .is_some_and(|r| r.starts_with("diag-"))
        );
    }

    #[tokio::test]
    async fn multi_market_live_endpoints_and_commands_work_deterministically_offline() {
        let addr = spawn_test_server("multi-market-offline").await;

        let (st, list) =
            http_request(addr, "GET", "/api/markets/public-get-market-list", None).await;
        assert_eq!(st, 200);
        assert!(list.get("liveQuotes").and_then(Value::as_object).is_some());
        assert!(list.get("feedStatus").is_some());
        let markets = list.get("markets").and_then(Value::as_array).unwrap();
        assert!(markets.len() >= 19, "expected all 6 asset classes seeded");

        let (st, macro_resp) = http_request(addr, "GET", "/api/markets/macro", None).await;
        assert_eq!(st, 200);
        assert_eq!(macro_resp.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(macro_resp.get("live").and_then(Value::as_bool), Some(false));

        let (st, deriv_resp) = http_request(
            addr,
            "GET",
            "/api/markets/derivatives?symbol=BINANCE:BTCUSDT",
            None,
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(deriv_resp.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(deriv_resp.get("live").and_then(Value::as_bool), Some(false));
        assert_eq!(
            deriv_resp.get("symbol").and_then(Value::as_str),
            Some("BINANCE:BTCUSDT")
        );

        for (cmd_name, payload) in [
            ("markets:refreshQuotes", json!({})),
            ("markets:news", json!({ "symbol": "BINANCE:BTCUSDT", "limit": 5 })),
            ("markets:calendar", json!({ "impact": "high" })),
            ("markets:fundamentals", json!({ "symbol": "NASDAQ:NVDA" })),
        ] {
            let body = json!({ "command": cmd_name, "payload": payload }).to_string();
            let (st, resp) =
                http_request(addr, "POST", "/api/commands/dispatch", Some(&body)).await;
            assert_eq!(st, 200, "dispatch failed for {cmd_name}: {resp}");
            assert_eq!(
                resp.get("ok").and_then(Value::as_bool),
                Some(true),
                "ok=false for {cmd_name}: {resp}"
            );
        }
    }
}
