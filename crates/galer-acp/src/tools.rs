//! Unified GALER institutional Market Analysis, Chart Drawing, Indicator, Pine v6, Alert, and Execution
//! Tool-Calling Engine shared across:
//! - Local BYOS AI CLIs (`Claude Code`, `Codex CLI`, `Gemini CLI`, `OpenCode`, custom ACP stdio)
//! - In-process GALER Quant Coordinator & Specialist Swarm Workers
//! - `galer-cli acp` / `galer-cli mcp` JSON-RPC `tools/list` & `tools/call`

use crate::compute::{
    DcfInput, DcfStage, WaccInput, compute_beta_alpha, compute_correlation_matrix,
    compute_dcf_valuation, compute_extended_returns_risk, compute_indicators_history,
    compute_portfolio_risk, compute_position_size, compute_regime_detection,
    compute_scenario_analysis, eval_calc_expression, optimize_portfolio,
};
use crate::contracts::{
    ChartSnapshotArtifact, ChatQuiz, ChatQuizOption, ToolCategory, ToolMetricBadge,
    ToolPreviewTable,
};
use crate::workflows::{
    PendingApproval, RuntimePermissionMode, TurnToolCall, compute_live_technicals,
};
use galer_engine::GalerEngine;
use galer_indicators::{atr, bollinger, cvd, ema, library_catalog, obv, sma, supertrend, vwap};
use galer_types::{Bar, InstrumentId, Timeframe};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

/// Institutional Expert Trader system persona distilled from `TauricResearch/TradingAgents`
/// (multi-analyst committee + Bull/Bear debate + Risk Gate) and `tradermonty/claude-trading-skills`
/// (`technical-analyst`, `breakout-trade-planner`, `crypto-regime-analyzer`, `position-sizer`,
/// `pre-trade-discipline-gate`).
pub const EXPERT_TRADER_PERSONA: &str = "\
You are the Head Institutional Desk Trader & Quantitative Strategist inside GALER (Global Agentic Liquidity & Execution Router).
Operating Doctrine (TradingAgents Committee + Technical Analyst + Pre-Trade Risk Gate):
1. Pure Structure First: Classify regime (Trending Bull, Trending Bear, Range/Compression, Exhaustion) from live OHLCV pivots, EMA9/20/50/200, VWAP, Supertrend(10,3), RSI(14), MACD, CVD, ATR(14), and SMC Fair Value Gaps / Order Blocks. Never invent prices or indicators.
2. Adversarial Bull vs. Bear Scenarios: Always weigh both sides with exact trigger levels, structural invalidation prices, and probability-weighted scenarios.
3. Strict Risk & Sizing Discipline: Never endorse a trade without an explicit ATR/structural Stop Loss, >= 2.0R asymmetric target, 1% equity risk position sizing, and 4-venue NBBO spread/slippage check.
4. Active Charting Mandate (GALER Live Chart): Whenever asked to analyze a chart, put lines, mark S/R, draw trendlines/channels/Fibs/FVG/Order Blocks/trade setups, attach indicators, run Pine v6, or set alerts, ALWAYS emit concrete `galer-tools` JSON calls anchored to exact live `price` and `barOffset` values from the market snapshot.";

/// Locally installed expert-trader `SKILL.md` discovered from `~/.agents/skills/` or `~/.claude/skills/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledTraderSkill {
    pub name: String,
    pub description: String,
    pub path: String,
}

/// Scans standard local agent skill directories (`~/.agents/skills`, `~/.claude/skills`) for
/// installed trading/quant/technical-analysis `SKILL.md` packages so local BYOS CLIs and GALER
/// automatically inherit user-installed trader skills.
pub fn discover_local_trader_skills() -> Vec<InstalledTraderSkill> {
    let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    else {
        return Vec::new();
    };
    let roots = [
        home.join(".agents").join("skills"),
        home.join(".claude").join("skills"),
    ];
    let keywords = [
        "trad",
        "technical",
        "quant",
        "market",
        "crypto",
        "breakout",
        "position-siz",
        "backtest",
        "regime",
        "risk",
        "financ",
        "option",
        "signal",
        "order",
        "chart",
    ];
    let mut found: Vec<InstalledTraderSkill> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let skill_md = entry.path().join("SKILL.md");
            let Ok(content) = std::fs::read_to_string(&skill_md) else {
                continue;
            };
            let (name, desc) = parse_skill_frontmatter(&content, &entry.file_name().to_string_lossy());
            let hay = format!("{} {}", name.to_lowercase(), desc.to_lowercase());
            if keywords.iter().any(|k| hay.contains(k))
                && !found.iter().any(|existing| existing.name == name)
            {
                found.push(InstalledTraderSkill {
                    name,
                    description: desc,
                    path: skill_md.display().to_string(),
                });
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

fn parse_skill_frontmatter(content: &str, fallback_name: &str) -> (String, String) {
    let mut name = fallback_name.to_owned();
    let mut desc = String::new();
    let mut lines = content.lines();
    if lines.next().map(str::trim) == Some("---") {
        for line in lines {
            let t = line.trim();
            if t == "---" {
                break;
            }
            if let Some(v) = t.strip_prefix("name:") {
                let cleaned = v.trim().trim_matches('"').trim_matches('\'');
                if !cleaned.is_empty() {
                    name = cleaned.to_owned();
                }
            } else if let Some(v) = t.strip_prefix("description:") {
                let cleaned = v.trim().trim_matches('"').trim_matches('\'');
                if !cleaned.is_empty() {
                    desc = cleaned.chars().take(180).collect();
                }
            }
        }
    }
    (name, desc)
}

/// Canonical structured tool invocation emitted by an LLM (`galer-tools` fence) or quant planner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentToolCall {
    pub tool: String,
    #[serde(default)]
    pub args: Value,
}

/// Result of executing one [`AgentToolCall`] against [`GalerEngine`].
#[derive(Debug, Clone)]
pub struct ToolExecResult {
    pub tool_call: TurnToolCall,
    pub summary: String,
    pub pending_approval: Option<PendingApproval>,
    pub symbol_changed: bool,
    pub drawings_mutated: bool,
}

/// Pivot swing point recovered directly from live [`Bar`] OHLCV structure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PivotPoint {
    pub bar_index: usize,
    pub bars_ago: usize,
    pub time_ms: i64,
    pub price: f64,
    pub is_high: bool,
}

/// Live chart structure summary (pivots, FVGs, OBs, ATR) derived directly from real candles.
#[derive(Debug, Clone)]
pub struct MarketStructureSnapshot {
    pub bars: Vec<Bar>,
    pub swing_highs: Vec<PivotPoint>,
    pub swing_lows: Vec<PivotPoint>,
    pub period_high: Option<PivotPoint>,
    pub period_low: Option<PivotPoint>,
    pub atr_14: f64,
    pub bull_fvg: Option<(usize, f64, f64)>,
    pub bear_fvg: Option<(usize, f64, f64)>,
    pub bull_ob: Option<(usize, f64, f64)>,
    pub bear_ob: Option<(usize, f64, f64)>,
}

/// Complete JSON schema catalog of all 38 GALER institutional market analysis, live news/calendar/
/// fundamentals/derivatives, safe WebFetch/WebSearch, quantitative compute, charting, indicator,
/// Pine v6, alert, snapshot, control & execution tools.
pub fn tool_definitions_json() -> Value {
    let mut tools = match core_tool_definitions_json() {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    if let Value::Array(compute_tools) = compute_tool_definitions_json() {
        tools.extend(compute_tools);
    }
    if let Value::Array(research_tools) = research_tool_definitions_json() {
        tools.extend(research_tools);
    }
    Value::Array(tools)
}

fn research_tool_definitions_json() -> Value {
    json!([
        {
            "name": "get_news",
            "description": "Retrieve real live breaking market news headlines cached on GALER (or fetch live across Crypto & TradFi sources when fetch=true).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Optional instrument ID or ticker filter (e.g. BINANCE:BTCUSDT, NASDAQ:NVDA)" },
                    "limit": { "type": "integer", "description": "Maximum headlines to return (1..=50, default 10)" },
                    "fetch": { "type": "boolean", "description": "When true, fetches fresh live headlines off-cache unless offline mode is active" }
                }
            }
        },
        {
            "name": "get_fundamentals",
            "description": "Retrieve live instrument fundamentals (Market Cap, P/E, Forward P/E, EPS, Beta, Dividend Yield, 52W High/Low, Sector, or Crypto 24h Vol/Funding/OI/BTC.D/Fear&Greed) plus cross-asset macro snapshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Optional instrument ID or ticker (defaults to active chart symbol)" },
                    "fetch": { "type": "boolean", "description": "When true, fetches fresh live fundamentals & macro snapshot unless offline mode is active" }
                }
            }
        },
        {
            "name": "get_economic_calendar",
            "description": "Retrieve current-week global macroeconomic calendar events (FOMC, CPI, NFP, PPI, GDP, ECB) with High/Medium/Low impact, forecast, previous, and actual prints.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "impact": { "type": "string", "enum": ["all", "high", "medium", "low"], "description": "Filter by event impact tier" },
                    "country": { "type": "string", "description": "Optional currency/country filter e.g. USD, EUR, GBP, JPY" },
                    "fetch": { "type": "boolean", "description": "When true, fetches fresh live calendar events unless offline mode is active" }
                }
            }
        },
        {
            "name": "get_crypto_derivatives",
            "description": "Retrieve live crypto perpetual futures telemetry (Funding Rate, Annualized Funding %, Open Interest USD, Long/Short Account Ratio, Mark/Index price) and Fear & Greed backdrop.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Crypto instrument ID or ticker (defaults to active chart symbol)" },
                    "fetch": { "type": "boolean", "description": "When true, fetches fresh live derivatives telemetry unless offline mode is active" }
                }
            }
        },
        {
            "name": "web_fetch",
            "description": "Safely fetch and extract clean readable text (title + excerpt) from any public HTTP/HTTPS webpage, filing, earnings release, or news article. Enforces strict SSRF protection, 10s timeout, and 512 KiB limit.",
            "inputSchema": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string", "description": "Public http:// or https:// URL to fetch" },
                    "max_chars": { "type": "integer", "description": "Maximum readable characters to return (default 6000)" }
                }
            }
        },
        {
            "name": "web_search",
            "description": "Run a live keyless web & financial news search returning verified titles, URLs, snippets, and sources so research answers stay grounded in current real-world facts.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string", "description": "Search query e.g. 'NVDA earnings guidance', 'FOMC rate decision', 'BTC ETF flows'" },
                    "limit": { "type": "integer", "description": "Maximum results to return (1..=12, default 6)" }
                }
            }
        }
    ])
}

fn core_tool_definitions_json() -> Value {
    json!([
        {
            "name": "analyze_market",
            "description": "Compute live OHLCV structure, swing highs/lows, EMA/SMA/VWAP/RSI/MACD/Supertrend/ATR/CVD, SMC FVG/Order Blocks, and 4-venue NBBO.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Optional instrument ID e.g. BINANCE:BTCUSDT or NASDAQ:NVDA" },
                    "timeframe": { "type": "string", "description": "Optional timeframe e.g. 5m, 15m, 1h, 4h, 1D" }
                }
            }
        },
        {
            "name": "draw_horizontal_line",
            "description": "Place a persistent horizontal support, resistance, or key level line on the active chart.",
            "inputSchema": {
                "type": "object",
                "required": ["price"],
                "properties": {
                    "price": { "type": "number" },
                    "label": { "type": "string" },
                    "colorHex": { "type": "integer", "description": "24-bit RGB hex e.g. 2272148 (green) or 16342891 (red) or 3719421 (cyan)" }
                }
            }
        },
        {
            "name": "draw_trendline",
            "description": "Draw a trendline, ray, extended line, parallel channel, or arrow connecting two price/bar points on the active chart.",
            "inputSchema": {
                "type": "object",
                "required": ["fromPrice", "toPrice"],
                "properties": {
                    "fromBarOffset": { "type": "integer", "description": "Bars ago from latest candle (0 = latest bar, 20 = 20 bars ago)" },
                    "toBarOffset": { "type": "integer", "description": "Bars ago from latest candle (0 = latest bar)" },
                    "fromTimeMs": { "type": "integer" },
                    "toTimeMs": { "type": "integer" },
                    "fromPrice": { "type": "number" },
                    "toPrice": { "type": "number" },
                    "kind": { "type": "string", "enum": ["trendline", "ray", "extended-line", "parallel-channel", "arrow"] },
                    "label": { "type": "string" },
                    "colorHex": { "type": "integer" }
                }
            }
        },
        {
            "name": "draw_fib_retracement",
            "description": "Draw a Fibonacci retracement (0..100%) or extension (0..161.8%) between two swing points.",
            "inputSchema": {
                "type": "object",
                "required": ["fromPrice", "toPrice"],
                "properties": {
                    "fromBarOffset": { "type": "integer" },
                    "toBarOffset": { "type": "integer" },
                    "fromPrice": { "type": "number" },
                    "toPrice": { "type": "number" },
                    "extension": { "type": "boolean" },
                    "label": { "type": "string" },
                    "colorHex": { "type": "integer" }
                }
            }
        },
        {
            "name": "draw_zone",
            "description": "Draw a rectangular supply/demand zone, Fair Value Gap (FVG), or Order Block box on the active chart.",
            "inputSchema": {
                "type": "object",
                "required": ["high", "low"],
                "properties": {
                    "kind": { "type": "string", "enum": ["rect", "fvg", "order-block"] },
                    "fromBarOffset": { "type": "integer" },
                    "toBarOffset": { "type": "integer" },
                    "high": { "type": "number" },
                    "low": { "type": "number" },
                    "label": { "type": "string" },
                    "colorHex": { "type": "integer" }
                }
            }
        },
        {
            "name": "draw_position",
            "description": "Plot a GALER Long Position or Short Position risk-reward projection box on the chart.",
            "inputSchema": {
                "type": "object",
                "required": ["direction", "entryPrice", "targetPrice"],
                "properties": {
                    "direction": { "type": "string", "enum": ["long", "short"] },
                    "entryBarOffset": { "type": "integer" },
                    "endBarOffset": { "type": "integer" },
                    "entryPrice": { "type": "number" },
                    "targetPrice": { "type": "number" },
                    "stopPrice": { "type": "number" },
                    "label": { "type": "string" }
                }
            }
        },
        {
            "name": "draw_annotation",
            "description": "Place a text note, callout, flag, vertical line, or anchored VWAP at a chart bar/price.",
            "inputSchema": {
                "type": "object",
                "required": ["price"],
                "properties": {
                    "kind": { "type": "string", "enum": ["text", "callout", "flag", "vline", "anchored-vwap"] },
                    "barOffset": { "type": "integer" },
                    "price": { "type": "number" },
                    "label": { "type": "string" },
                    "colorHex": { "type": "integer" }
                }
            }
        },
        {
            "name": "clear_drawings",
            "description": "Remove one drawing by ID or clear all drawings on the active instrument.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "all": { "type": "boolean" }
                }
            }
        },
        {
            "name": "list_drawings",
            "description": "Inspect all drawings currently placed on the active instrument.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "set_chart",
            "description": "Switch active chart symbol, timeframe, candle style, multi-chart grid layout, or visible range.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string" },
                    "timeframe": { "type": "string" },
                    "style": { "type": "string" },
                    "layout": { "type": "string" },
                    "range": { "type": "string" }
                }
            }
        },
        {
            "name": "add_indicator",
            "description": "Attach any of GALER's 27 institutional indicators (e.g. ema-9, ema-20, ema-50, ema-200, sma-20, supertrend, ichimoku, psar, bb-20, kc-20, dc-20, atr-14, rsi-14, macd, stoch-rsi, adx-14, cci-20, vwap, obv, cvd, mfi-14, smc-swings, smc-fvg, smc-ob).",
            "inputSchema": {
                "type": "object",
                "required": ["slug"],
                "properties": { "slug": { "type": "string" } }
            }
        },
        {
            "name": "remove_indicator",
            "description": "Detach an attached indicator slug from the active chart cell.",
            "inputSchema": {
                "type": "object",
                "required": ["slug"],
                "properties": { "slug": { "type": "string" } }
            }
        },
        {
            "name": "add_compare",
            "description": "Overlay a comparison instrument on the active chart.",
            "inputSchema": {
                "type": "object",
                "required": ["symbol"],
                "properties": {
                    "symbol": { "type": "string" },
                    "mode": { "type": "string", "enum": ["same-percent", "new-price-scale", "new-pane"] }
                }
            }
        },
        {
            "name": "run_pine_script",
            "description": "Write and execute a Pine Script v6 strategy or indicator on live candles, plotting its plot() series onto the chart and returning Sharpe/Sortino/WinRate/PnL.",
            "inputSchema": {
                "type": "object",
                "required": ["source"],
                "properties": { "source": { "type": "string" } }
            }
        },
        {
            "name": "create_alert",
            "description": "Register a real live price alert rule evaluated on every WebSocket tick.",
            "inputSchema": {
                "type": "object",
                "required": ["price"],
                "properties": {
                    "price": { "type": "number" },
                    "condition": { "type": "string", "enum": ["crosses-up", "crosses-down", "price-above", "price-below"] },
                    "title": { "type": "string" }
                }
            }
        },
        {
            "name": "plan_route",
            "description": "Compute a risk-checked multi-venue smart order split across live L2 orderbooks.",
            "inputSchema": {
                "type": "object",
                "required": ["side", "quantity"],
                "properties": {
                    "side": { "type": "string", "enum": ["buy", "sell"] },
                    "quantity": { "type": "number" },
                    "symbol": { "type": "string" }
                }
            }
        },
        {
            "name": "place_order",
            "description": "Place a Market, Limit, Stop, Stop-Limit, or Trailing-Stop paper order with optional postOnly, reduceOnly, timeInForce, trailingOffsetBps, Stop Loss, and Take Profit brackets (respects Plan/Supervised/Full permission mode).",
            "inputSchema": {
                "type": "object",
                "required": ["side", "quantity"],
                "properties": {
                    "side": { "type": "string", "enum": ["buy", "sell"] },
                    "quantity": { "type": "number" },
                    "orderType": { "type": "string", "enum": ["market", "limit", "stop", "stop-limit", "trailing-stop"] },
                    "limitPrice": { "type": "number" },
                    "stopPrice": { "type": "number" },
                    "trailingOffsetBps": { "type": "number" },
                    "postOnly": { "type": "boolean" },
                    "reduceOnly": { "type": "boolean" },
                    "timeInForce": { "type": "string", "enum": ["GTC", "IOC", "FOK"] },
                    "stopLoss": { "type": "number" },
                    "takeProfit": { "type": "number" }
                }
            }
        },
        {
            "name": "modify_position_sl_tp",
            "description": "Modify stopLoss and/or takeProfit on an open paper position (respects permission mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string" },
                    "stopLoss": { "type": "number" },
                    "takeProfit": { "type": "number" }
                }
            }
        },
        {
            "name": "partial_close",
            "description": "Partially close an open paper position by quantity or percent (respects permission mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string" },
                    "quantity": { "type": "number" },
                    "percent": { "type": "number" }
                }
            }
        },
        {
            "name": "get_shadow_scorecard",
            "description": "Return paired A/B live ShadowLedger scorecard metrics (Pullback Limit + Scaled Exit vs Market-Chase Fixed TP baseline).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "get_calibration_summary",
            "description": "Return live empirical calibration diagnostics (Brier score, BSS, ECE, reliability bins, Platt scaling).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "close_position",
            "description": "Close an open paper position at market NBBO (respects permission mode).",
            "inputSchema": {
                "type": "object",
                "properties": { "symbol": { "type": "string" } }
            }
        },
        {
            "name": "capture_chart_snapshot",
            "description": "Capture a deterministic chart snapshot descriptor (symbol, timeframe, resolution, visible price bounds, drawings, and indicators) for visual verification and PNG rendering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "width": { "type": "integer", "description": "Image width in pixels (default 1280)" },
                    "height": { "type": "integer", "description": "Image height in pixels (default 720)" },
                    "visibleBars": { "type": "integer", "description": "Visible bar count (default 120)" },
                    "reason": { "type": "string", "description": "Short reason why the snapshot was taken" }
                }
            }
        },
        {
            "name": "use_skill",
            "description": "Load institutional research or trading skill guidance from TradingAgents core skills or locally installed ~/.agents/skills packages.",
            "inputSchema": {
                "type": "object",
                "required": ["skill"],
                "properties": {
                    "skill": { "type": "string", "description": "Skill slug e.g. technical-analysis, risk-assessment, scenario-analysis, thesis-review, full-analysis, market-brief" }
                }
            }
        },
        {
            "name": "update_plan",
            "description": "Record or update a structured multi-step research or execution checklist in the expandable T3 tool timeline.",
            "inputSchema": {
                "type": "object",
                "required": ["steps"],
                "properties": {
                    "title": { "type": "string" },
                    "steps": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                }
            }
        }
    ])
}

fn compute_tool_definitions_json() -> Value {
    json!([
        {
            "name": "compute_returns_risk",
            "description": "Compute institutional multi-window returns (5b/20b/60b/120b/Total/Annualized), volatility, deepest drawdown & recovery, historical 95% VaR & CVaR (Expected Shortfall), Sharpe, Sortino, and Calmar ratios from live OHLCV bars.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Optional instrument ID or ticker (defaults to active chart)" },
                    "timeframe": { "type": "string", "description": "Optional timeframe e.g. 15m, 1h, 4h, 1D" },
                    "periodsPerYear": { "type": "number", "description": "Annualization periods per year (default 365 for crypto, 252 for equities/FX)" },
                    "riskFreePct": { "type": "number", "description": "Annual risk-free rate in percent (default 0.0 for crypto, 4.25 for equities)" }
                }
            }
        },
        {
            "name": "compute_beta_alpha",
            "description": "Compute timestamp-aligned OLS beta with standard error, correlation, R-squared, annualized Jensen's alpha, tracking error, information ratio, and excess return against a benchmark.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Asset symbol (defaults to active chart)" },
                    "benchmark": { "type": "string", "description": "Benchmark symbol (defaults to BINANCE:BTCUSDT for alts, BINANCE:ETHUSDT for BTC, NASDAQ:QQQ for equities)" },
                    "timeframe": { "type": "string" },
                    "periodsPerYear": { "type": "number" },
                    "riskFreePct": { "type": "number" }
                }
            }
        },
        {
            "name": "compute_correlation",
            "description": "Compute pairwise Pearson correlation matrix across 2..=10 instruments over simple returns or price levels.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbols": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "2 to 10 instrument IDs or tickers (defaults to active symbol plus liquid cross-asset basket)"
                    },
                    "ofReturns": { "type": "boolean", "description": "Correlate simple bar returns (true, default) or raw close levels (false)" },
                    "timeframe": { "type": "string" }
                }
            }
        },
        {
            "name": "compute_indicators_history",
            "description": "Compute ROC(12), Bollinger %B & bandwidth, Lane Slow Stochastic (%K/%D), Z-Score(75), lookback OLS indicator slopes (rising/falling/flat), and dated EMA/RSI/MACD/BB/ADX crossings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string" },
                    "timeframe": { "type": "string" },
                    "lookbackBars": { "type": "integer", "description": "Lookback bars for slopes and dated crossings (default 30)" }
                }
            }
        },
        {
            "name": "compute_portfolio_risk",
            "description": "Compute constant-weight portfolio variance decomposition, marginal variance, variance shares %, Effective N by weight vs risk, correlation matrix, and combined portfolio risk metrics (uses open paper positions if holdings omitted).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "holdings": {
                        "type": "array",
                        "description": "Optional list of {symbol, weight}; defaults to open paper positions or watchlist basket",
                        "items": {
                            "type": "object",
                            "required": ["symbol", "weight"],
                            "properties": {
                                "symbol": { "type": "string" },
                                "weight": { "type": "number" }
                            }
                        }
                    },
                    "timeframe": { "type": "string" },
                    "periodsPerYear": { "type": "number" },
                    "riskFreePct": { "type": "number" }
                }
            }
        },
        {
            "name": "optimize_portfolio",
            "description": "Optimize long-only portfolio weights with Ledoit-Wolf (2004) covariance shrinkage using min_variance, max_sharpe, or risk_parity (equal risk contribution).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbols": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "2 to 10 instrument IDs or tickers"
                    },
                    "method": { "type": "string", "enum": ["min_variance", "max_sharpe", "risk_parity"] },
                    "maxWeight": { "type": "number", "description": "Upper weight cap per holding in (0, 1] (default 1.0)" },
                    "timeframe": { "type": "string" },
                    "periodsPerYear": { "type": "number" },
                    "riskFreePct": { "type": "number" }
                }
            }
        },
        {
            "name": "compute_dcf_valuation",
            "description": "Compute multi-stage Discounted Cash Flow (DCF) valuation with CAPM WACC, PV of cash flows, terminal value & >75% concentration warning, Enterprise Value, Equity Value, per-share value, and 3x3 sensitivity grid.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "flows": { "type": "array", "items": { "type": "number" }, "description": "Explicit annual free cash flows" },
                    "baseFcf": { "type": "number", "description": "Base free cash flow to compound across stages" },
                    "stages": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["years", "growthPct"],
                            "properties": {
                                "years": { "type": "integer" },
                                "growthPct": { "type": "number" }
                            }
                        }
                    },
                    "terminalGrowthPct": { "type": "number", "description": "Perpetual terminal growth rate % (default 2.5)" },
                    "discountPct": { "type": "number", "description": "Explicit discount rate % (optional if waccInput supplied)" },
                    "waccInput": {
                        "type": "object",
                        "properties": {
                            "riskFreePct": { "type": "number" },
                            "beta": { "type": "number" },
                            "equityRiskPremiumPct": { "type": "number" },
                            "costOfDebtPct": { "type": "number" },
                            "taxRatePct": { "type": "number" },
                            "equityValue": { "type": "number" },
                            "debtValue": { "type": "number" }
                        }
                    },
                    "netDebt": { "type": "number" },
                    "shares": { "type": "number" },
                    "marketCap": { "type": "number" },
                    "midYear": { "type": "boolean" }
                }
            }
        },
        {
            "name": "eval_calc",
            "description": "Evaluate a safe math & statistics expression with slicing and reducers (mean, stdev, var, median, percentile, skew, kurt, pct_change, ln, sqrt). Auto-injects closes, highs, lows, opens, and volumes from active chart bars.",
            "inputSchema": {
                "type": "object",
                "required": ["expression"],
                "properties": {
                    "expression": { "type": "string", "description": "Expression e.g. '(closes[-1] - mean(closes[-20:])) / stdev(closes[-20:])'" },
                    "values": { "type": "object", "description": "Optional map of variable names to scalar numbers or numeric arrays" },
                    "symbol": { "type": "string" },
                    "timeframe": { "type": "string" }
                }
            }
        },
        {
            "name": "compute_position_size",
            "description": "Compute institutional ATR/stop-based position sizing: stop distance %, R-multiple, dollar risk budget, units, notional $, equity margin %, and desk 6% portfolio heat compliance.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entryPrice": { "type": "number", "description": "Entry price (defaults to active close)" },
                    "stopPrice": { "type": "number", "description": "Stop loss price (defaults to 1.5x ATR14 below entry)" },
                    "targetPrice": { "type": "number", "description": "Take profit target (defaults to 2.5R from entry)" },
                    "equity": { "type": "number", "description": "Account equity USD (defaults to paper equity)" },
                    "riskPct": { "type": "number", "description": "Per-trade equity risk % (default 1.0)" },
                    "currentHeatPct": { "type": "number", "description": "Current open portfolio heat % (defaults to 1% per open paper position)" },
                    "symbol": { "type": "string" }
                }
            }
        },
        {
            "name": "compute_regime_detection",
            "description": "Classify live market regime (trending_bull, trending_bear, range_compression, vol_expansion, exhaustion) with confidence %, ADX(14), BB bandwidth, Bollinger-Keltner squeeze flag, NBBO spread/imbalance, and suggested strategy family.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string" },
                    "timeframe": { "type": "string" }
                }
            }
        },
        {
            "name": "compute_scenario_analysis",
            "description": "Generate structured Bull / Base / Bear scenario targets, triggers, structural invalidations, R-multiple, upside/downside skew ratio, and pre-mortem failure cause.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string" },
                    "timeframe": { "type": "string" },
                    "stopMult": { "type": "number", "description": "ATR stop multiplier (default 1.5)" },
                    "targetMult": { "type": "number", "description": "Target R-multiple over stop distance (default 2.5)" },
                    "periodsPerYear": { "type": "number" },
                    "riskFreePct": { "type": "number" }
                }
            }
        }
    ])
}

/// Computes real swing pivots, FVGs, Order Blocks, and ATR directly from the active `BarSeries`.
pub fn compute_market_structure(bars: &[Bar]) -> MarketStructureSnapshot {
    let n = bars.len();
    let lookback = 4_usize;
    let mut swing_highs = Vec::new();
    let mut swing_lows = Vec::new();

    if n > lookback * 2 {
        for i in lookback..(n - lookback) {
            let Some(cur) = bars.get(i) else {
                continue;
            };
            let mut is_hi = true;
            let mut is_lo = true;
            for j in (i - lookback)..=(i + lookback) {
                if j == i {
                    continue;
                }
                if let Some(other) = bars.get(j) {
                    if other.high > cur.high {
                        is_hi = false;
                    }
                    if other.low < cur.low {
                        is_lo = false;
                    }
                }
            }
            let bars_ago = n.saturating_sub(1).saturating_sub(i);
            if is_hi {
                swing_highs.push(PivotPoint {
                    bar_index: i,
                    bars_ago,
                    time_ms: cur.time_ms,
                    price: cur.high,
                    is_high: true,
                });
            }
            if is_lo {
                swing_lows.push(PivotPoint {
                    bar_index: i,
                    bars_ago,
                    time_ms: cur.time_ms,
                    price: cur.low,
                    is_high: false,
                });
            }
        }
    }

    // Recent window (last 90 bars) period high & low
    let win_start = n.saturating_sub(90);
    let mut period_high: Option<PivotPoint> = None;
    let mut period_low: Option<PivotPoint> = None;
    for i in win_start..n {
        if let Some(b) = bars.get(i) {
            let bars_ago = n.saturating_sub(1).saturating_sub(i);
            if period_high.is_none_or(|p| b.high > p.price) {
                period_high = Some(PivotPoint {
                    bar_index: i,
                    bars_ago,
                    time_ms: b.time_ms,
                    price: b.high,
                    is_high: true,
                });
            }
            if period_low.is_none_or(|p| b.low < p.price) {
                period_low = Some(PivotPoint {
                    bar_index: i,
                    bars_ago,
                    time_ms: b.time_ms,
                    price: b.low,
                    is_high: false,
                });
            }
        }
    }

    let atr_vals = atr(bars, 14);
    let atr_14 = atr_vals
        .iter()
        .rev()
        .flatten()
        .copied()
        .find(|v| v.is_finite() && *v > 0.0)
        .unwrap_or_else(|| {
            bars.last()
                .map_or(1.0, |b| (b.high - b.low).max(b.close * 0.005))
        });

    // Most recent 3-candle Fair Value Gaps (bullish: b[i].low > b[i-2].high; bearish: b[i].high < b[i-2].low)
    let mut bull_fvg = None;
    let mut bear_fvg = None;
    if n >= 3 {
        for i in (2..n).rev() {
            if let (Some(b0), Some(b2)) = (bars.get(i - 2), bars.get(i)) {
                if bull_fvg.is_none() && b2.low > b0.high {
                    bull_fvg = Some((i - 1, b2.low, b0.high));
                }
                if bear_fvg.is_none() && b2.high < b0.low {
                    bear_fvg = Some((i - 1, b0.low, b2.high));
                }
                if bull_fvg.is_some() && bear_fvg.is_some() {
                    break;
                }
            }
        }
    }

    // Most recent institutional Order Blocks (last opposing candle before >= 1.2*ATR displacement)
    let mut bull_ob = None;
    let mut bear_ob = None;
    if n >= 4 {
        for i in (1..(n - 1)).rev() {
            if let (Some(origin), Some(imp)) = (bars.get(i), bars.get(i + 1)) {
                let disp = (imp.close - imp.open).abs();
                if disp >= atr_14 * 1.1 {
                    if bull_ob.is_none() && !origin.is_bullish() && imp.is_bullish() {
                        bull_ob = Some((i, origin.high, origin.low));
                    }
                    if bear_ob.is_none() && origin.is_bullish() && !imp.is_bullish() {
                        bear_ob = Some((i, origin.high, origin.low));
                    }
                }
                if bull_ob.is_some() && bear_ob.is_some() {
                    break;
                }
            }
        }
    }

    MarketStructureSnapshot {
        bars: bars.to_vec(),
        swing_highs,
        swing_lows,
        period_high,
        period_low,
        atr_14,
        bull_fvg,
        bear_fvg,
        bull_ob,
        bear_ob,
    }
}

/// Builds a rich, grounded `TradingAgents` + 32-tool instruction context for external BYOS CLIs
/// (`Claude Code`, `Codex CLI`, `Gemini CLI`, `OpenCode`, custom ACP stdio) so ANY local LLM
/// can inspect recorded evidence `[e1]..[e7]`, real 24-bar OHLCV/pivots/indicators/NBBO, and emit
/// live chart drawing, quantitative compute & trading tools!
pub fn build_byos_tool_context(engine: &mut GalerEngine) -> String {
    build_byos_tool_context_for_prompt(
        engine,
        "Analyze active chart structure and key levels",
        RuntimePermissionMode::ApprovalRequired,
    )
}

/// Prompt- and permission-aware variant of [`build_byos_tool_context`] that activates matching
/// `TauricResearch/TradingAgents` skills, `[e1]..[e7]` recorded evidence, local `~/.agents/skills`,
/// and the 32-tool `galer-tools` JSON calling protocol.
pub fn build_byos_tool_context_for_prompt(
    engine: &mut GalerEngine,
    prompt: &str,
    perm: RuntimePermissionMode,
) -> String {
    let tech = compute_live_technicals(engine);
    let bars: Vec<Bar> = engine
        .active_series()
        .map(|s| s.iter().collect())
        .unwrap_or_default();
    let structure = compute_market_structure(&bars);
    let n = bars.len();

    let mut out = String::new();
    out.push_str(&crate::trading_agents::build_trading_agents_prompt_preamble(
        engine, prompt, perm,
    ));
    let local_skills = discover_local_trader_skills();
    if !local_skills.is_empty() {
        out.push_str("Active Local Installed Skills (~/.agents/skills): ");
        let names: Vec<&str> = local_skills.iter().map(|s| s.name.as_str()).collect();
        out.push_str(&names.join(", "));
        out.push('\n');
    }
    out.push_str("\n=== GALER LIVE WORKSTATION SNAPSHOT ===\n");
    out.push_str(&tech.format_quant_brief());
    out.push('\n');

    // Extra computed indicators
    let ema9 = ema(&bars, 9).iter().rev().flatten().copied().next();
    let ema200 = ema(&bars, 200).iter().rev().flatten().copied().next();
    let sma20 = sma(&bars, 20).iter().rev().flatten().copied().next();
    let vwap_v = vwap(&bars).iter().rev().flatten().copied().next();
    let (bb_u, bb_l) = bollinger(&bars, 20, 2.0);
    let bb_up = bb_u.iter().rev().flatten().copied().next();
    let bb_dn = bb_l.iter().rev().flatten().copied().next();
    let cvd_v = cvd(&bars).iter().rev().flatten().copied().next();
    let obv_v = obv(&bars).iter().rev().flatten().copied().next();
    let (st_v, st_d) = supertrend(&bars, 10, 3.0);
    let st_last = st_v.iter().rev().flatten().copied().next();
    let st_dir = st_d.iter().rev().flatten().copied().next();

    let fmt_opt = |v: Option<f64>| -> String {
        v.map_or_else(|| "n/a".to_owned(), |x| format!("{x:.2}"))
    };
    out.push_str(&format!(
        "Indicators: EMA9={} SMA20={} EMA200={} VWAP={} BB=[{}..{}] Supertrend={}({}) CVD={} OBV={}\n",
        fmt_opt(ema9),
        fmt_opt(sma20),
        fmt_opt(ema200),
        fmt_opt(vwap_v),
        fmt_opt(bb_dn),
        fmt_opt(bb_up),
        fmt_opt(st_last),
        match st_dir {
            Some(d) if d < 0 => "Bull",
            Some(_) => "Bear",
            None => "n/a",
        },
        fmt_opt(cvd_v),
        fmt_opt(obv_v),
    ));

    // Recent swing highs & lows with exact barOffset so the LLM can anchor real trendlines & fibs!
    out.push_str("Recent Swing Highs (barsAgo -> price): ");
    let sh_txt: Vec<String> = structure
        .swing_highs
        .iter()
        .rev()
        .take(5)
        .map(|p| format!("offset={} price={:.2}", p.bars_ago, p.price))
        .collect();
    out.push_str(&if sh_txt.is_empty() {
        "none".to_owned()
    } else {
        sh_txt.join(", ")
    });
    out.push('\n');

    out.push_str("Recent Swing Lows (barsAgo -> price): ");
    let sl_txt: Vec<String> = structure
        .swing_lows
        .iter()
        .rev()
        .take(5)
        .map(|p| format!("offset={} price={:.2}", p.bars_ago, p.price))
        .collect();
    out.push_str(&if sl_txt.is_empty() {
        "none".to_owned()
    } else {
        sl_txt.join(", ")
    });
    out.push('\n');

    if let Some((idx, hi, lo)) = structure.bull_fvg {
        let ago = n.saturating_sub(1).saturating_sub(idx);
        out.push_str(&format!(
            "Latest Bullish FVG: barOffset={ago} low={lo:.2} high={hi:.2}\n"
        ));
    }
    if let Some((idx, hi, lo)) = structure.bear_fvg {
        let ago = n.saturating_sub(1).saturating_sub(idx);
        out.push_str(&format!(
            "Latest Bearish FVG: barOffset={ago} low={lo:.2} high={hi:.2}\n"
        ));
    }
    if let Some((idx, hi, lo)) = structure.bull_ob {
        let ago = n.saturating_sub(1).saturating_sub(idx);
        out.push_str(&format!(
            "Latest Bullish Order Block: barOffset={ago} low={lo:.2} high={hi:.2}\n"
        ));
    }
    if let Some((idx, hi, lo)) = structure.bear_ob {
        let ago = n.saturating_sub(1).saturating_sub(idx);
        out.push_str(&format!(
            "Latest Bearish Order Block: barOffset={ago} low={lo:.2} high={hi:.2}\n"
        ));
    }

    // Last 24 OHLCV candles (compact table with barOffset)
    out.push_str("Recent Candles (barOffset: O / H / L / C / Vol):\n");
    let start = n.saturating_sub(24);
    for i in start..n {
        if let Some(b) = bars.get(i) {
            let ago = n.saturating_sub(1).saturating_sub(i);
            out.push_str(&format!(
                "  -{ago}: O={:.2} H={:.2} L={:.2} C={:.2} V={:.1}\n",
                b.open, b.high, b.low, b.close, b.volume
            ));
        }
    }

    // Live cached multi-market intelligence (Macro, Fundamentals, Derivatives, Economic Calendar, News)
    if let Some(macro_snap) = engine.live_macro() {
        out.push_str(&format!(
            "Live Macro Regime: {}\n",
            crate::trading_agents::format_live_macro_line(macro_snap)
        ));
    }
    if let Some(fund) = engine.live_fundamentals_for(&tech.sym) {
        out.push_str(&format!(
            "Live Fundamentals ({}): {}\n",
            tech.sym_short,
            crate::trading_agents::format_live_fundamentals_line(fund)
        ));
    }
    if let Some(deriv) = engine.live_derivatives_for(&tech.sym) {
        out.push_str(&format!(
            "Live Crypto Derivatives ({}): {}\n",
            tech.sym_short,
            crate::trading_agents::format_live_derivatives_line(deriv)
        ));
    }
    let hi_cal: Vec<String> = engine
        .live_calendar()
        .iter()
        .filter(|e| e.impact.eq_ignore_ascii_case("high"))
        .take(4)
        .map(|e| format!("[{}] {} ({} fcst={} prev={})", e.country, e.title, e.date_display, e.forecast, e.previous))
        .collect();
    if !hi_cal.is_empty() {
        out.push_str(&format!("High-Impact Economic Calendar: {}\n", hi_cal.join(" | ")));
    }
    let ctx_news = {
        let sym_matched = engine.live_news_for_symbol(&tech.sym);
        if sym_matched.is_empty() {
            engine.live_news().iter().take(3).collect::<Vec<_>>()
        } else {
            sym_matched.into_iter().take(3).collect::<Vec<_>>()
        }
    };
    if !ctx_news.is_empty() {
        out.push_str("Live Breaking News:\n");
        for item in ctx_news {
            out.push_str(&format!(
                "  - [{}] {} ({}, {}) — {}\n",
                item.sentiment, item.title, item.source, item.published_ago, item.url
            ));
        }
    }

    // Active drawings on chart
    if let Some(sym) = engine.active_symbol() {
        let drws = engine.drawings.for_instrument(&sym);
        if drws.is_empty() {
            out.push_str("Current Chart Drawings: none\n");
        } else {
            out.push_str(&format!("Current Chart Drawings ({}): ", drws.len()));
            let items: Vec<String> = drws
                .iter()
                .take(10)
                .map(|d| {
                    let px = d.points.first().map_or(0.0, |p| p.price);
                    format!(
                        "{}({:?}@{:.2}{})",
                        d.id,
                        d.kind,
                        px,
                        d.label
                            .as_deref()
                            .map_or_else(String::new, |l| format!(" '{l}'"))
                    )
                })
                .collect();
            out.push_str(&items.join(", "));
            out.push('\n');
        }
    }

    // Tool-calling protocol instructions for BYOS CLIs
    out.push_str("\n=== GALER TOOL-CALLING PROTOCOL ===\n");
    out.push_str(
        "You are operating inside GALER (a native institutional trading workstation). \
You CAN directly draw on the live chart, switch symbols/timeframes, add/remove indicators, \
run Pine Script v6 backtests, set alerts, capture chart snapshots, and plan/place paper orders by emitting a fenced JSON block \
tagged `galer-tools` containing an array of tool calls:\n\
```galer-tools\n\
[\n\
  {\"tool\": \"set_chart\", \"args\": {\"timeframe\": \"15m\"}},\n\
  {\"tool\": \"draw_horizontal_line\", \"args\": {\"price\": 46200.0, \"label\": \"Resistance\", \"colorHex\": 16342891}},\n\
  {\"tool\": \"draw_horizontal_line\", \"args\": {\"price\": 45400.0, \"label\": \"Support\", \"colorHex\": 2272148}},\n\
  {\"tool\": \"draw_trendline\", \"args\": {\"fromBarOffset\": 38, \"fromPrice\": 44100.0, \"toBarOffset\": 4, \"toPrice\": 45600.0, \"kind\": \"trendline\", \"label\": \"Rising Support\"}},\n\
  {\"tool\": \"draw_zone\", \"args\": {\"kind\": \"order-block\", \"fromBarOffset\": 18, \"toBarOffset\": 0, \"high\": 45400.0, \"low\": 45100.0, \"label\": \"Demand OB\"}},\n\
  {\"tool\": \"draw_position\", \"args\": {\"direction\": \"long\", \"entryBarOffset\": 8, \"endBarOffset\": 0, \"entryPrice\": 45600.0, \"targetPrice\": 46400.0, \"stopPrice\": 45280.0, \"label\": \"Buy 2.5R Setup\"}},\n\
  {\"tool\": \"capture_chart_snapshot\", \"args\": {\"reason\": \"Visual verification\"}}\n\
]\n\
```\n\
Available tools (42): analyze_market, draw_horizontal_line, draw_trendline, draw_fib_retracement, \
draw_zone, draw_position, draw_annotation, clear_drawings, list_drawings, set_chart, \
add_indicator, remove_indicator, add_compare, run_pine_script, create_alert, plan_route, \
place_order, close_position, modify_position_sl_tp, partial_close, capture_chart_snapshot, use_skill, update_plan, \
compute_returns_risk, compute_beta_alpha, compute_correlation, compute_indicators_history, \
compute_portfolio_risk, optimize_portfolio, compute_dcf_valuation, eval_calc, \
compute_position_size, compute_regime_detection, compute_scenario_analysis, \
get_news, get_fundamentals, get_economic_calendar, get_crypto_derivatives, \
get_shadow_scorecard, get_calibration_summary, web_fetch, web_search.\n\
LIVE WEB & RESEARCH TOOLS: `web_fetch` and `web_search` (plus `get_news`, `get_fundamentals`, `get_economic_calendar`, `get_crypto_derivatives`) are available read-only in ALL permission modes via `galer-tools` AND MCP (`galer-cli mcp`). Use them to verify live filings, breaking news, macro events, or user-provided URLs and cite exact source URLs.\n\
PLUG-AND-PLAY RULES:\n\
1. On ANY trend, next-move, buy/sell, or chart analysis prompt: proactively emit `galer-tools` to mark Resistance/Sell, Support/Buy, Trendline, Order Block zone, a 2.5R directional `draw_position` setup matching YOUR AI decision, and `capture_chart_snapshot` (switch timeframe via `set_chart` if requested; clear clutter with `clear_drawings` if >= 6 existing drawings).\n\
2. ALWAYS make ONE clear AI decision (`BUY`, `SELL`, or `WAIT`) — never punt the Buy vs Sell choice back to the user! Keep prose ULTRA-CONCISE (4–5 tight lines: AI Decision & Call with Entry/SL/TP/Size, Why, Key Levels, Liquidity). Never dump raw telemetry walls or file paths.\n\
3. If emitting an interactive `galer-quiz` JSON block after an analysis, put YOUR decisive recommended AI action as option `A` (`\"recommended\": true`), followed by conservative/alert/HTF alternatives — never competing Buy vs Sell buttons:\n\
```galer-quiz\n\
{\"question\": \"AI Decision: BUY — confirm?\", \"options\": [{\"key\": \"A\", \"label\": \"Auto-Execute BUY\", \"description\": \"AI Pick @ entry with SL/TP\", \"action_prompt\": \"execute buy 0.5 sl 45280.00 tp 46400.00\", \"recommended\": true}, {\"key\": \"B\", \"label\": \"Half-Size BUY\", \"description\": \"Lower 0.5x risk\", \"action_prompt\": \"execute buy 0.25 sl 45280.00 tp 46400.00\"}, {\"key\": \"C\", \"label\": \"Wait & Alert\", \"description\": \"Alert on breakout\", \"action_prompt\": \"set alert\"}, {\"key\": \"D\", \"label\": \"Verify 1h Chart\", \"description\": \"Confirm higher TF\", \"action_prompt\": \"analyze what next move trends for 1h\"}]}\n\
```\n",
    );

    out
}

/// Extracts all ` ```galer-tools ... ``` ` (or tool-array ` ```json ... ``` `) blocks from an LLM reply,
/// returning `(cleaned_prose, parsed_tool_calls)`.
pub fn extract_tool_calls_from_reply(raw: &str) -> (String, Vec<AgentToolCall>) {
    let mut calls = Vec::new();
    let mut clean_lines = Vec::new();
    let mut in_fence = false;
    let mut fence_is_tools = false;
    let mut fence_buf = String::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if !in_fence && trimmed.starts_with("```") {
            let lang = trimmed.trim_start_matches('`').trim().to_lowercase();
            if lang == "galer-tools" || lang == "galer_tools" || lang == "json" || lang == "tools" {
                in_fence = true;
                fence_is_tools = lang != "json";
                fence_buf.clear();
                continue;
            }
        } else if in_fence && trimmed.starts_with("```") {
            let parsed = parse_tool_json_block(&fence_buf, fence_is_tools);
            if !parsed.is_empty() {
                calls.extend(parsed);
            } else if !fence_is_tools {
                // Keep ordinary non-tool JSON code blocks in prose.
                clean_lines.push("```json".to_owned());
                clean_lines.push(fence_buf.trim_end().to_owned());
                clean_lines.push("```".to_owned());
            }
            in_fence = false;
            fence_is_tools = false;
            fence_buf.clear();
            continue;
        }

        if in_fence {
            fence_buf.push_str(line);
            fence_buf.push('\n');
        } else {
            clean_lines.push(line.to_owned());
        }
    }

    if in_fence && !fence_buf.trim().is_empty() {
        let parsed = parse_tool_json_block(&fence_buf, fence_is_tools);
        if !parsed.is_empty() {
            calls.extend(parsed);
        } else {
            clean_lines.push(fence_buf);
        }
    }

    let cleaned = clean_lines.join("\n").trim().to_owned();
    (cleaned, calls)
}

fn parse_tool_json_block(block: &str, force_tools: bool) -> Vec<AgentToolCall> {
    let trimmed = block.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(arr) = serde_json::from_str::<Vec<AgentToolCall>>(trimmed) {
        return arr;
    }
    if let Ok(single) = serde_json::from_str::<AgentToolCall>(trimmed) {
        return vec![single];
    }
    if force_tools
        && let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && let Some(items) = val.get("tools").and_then(Value::as_array)
    {
        return items
            .iter()
            .filter_map(|v| serde_json::from_value::<AgentToolCall>(v.clone()).ok())
            .collect();
    }
    Vec::new()
}

/// Extracts an optional ` ```galer-quiz ... ``` ` interactive A/B/C/D quiz block emitted by an
/// external BYOS AI CLI, returning `(cleaned_prose, Option<ChatQuiz>)`.
pub fn extract_quiz_from_reply(raw: &str) -> (String, Option<ChatQuiz>) {
    let mut quiz: Option<ChatQuiz> = None;
    let mut clean_lines = Vec::new();
    let mut in_fence = false;
    let mut fence_buf = String::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if !in_fence && trimmed.starts_with("```") {
            let lang = trimmed.trim_start_matches('`').trim().to_lowercase();
            if lang == "galer-quiz" || lang == "galer_quiz" || lang == "quiz" {
                in_fence = true;
                fence_buf.clear();
                continue;
            }
        } else if in_fence && trimmed.starts_with("```") {
            if quiz.is_none()
                && let Ok(mut parsed) = serde_json::from_str::<ChatQuiz>(fence_buf.trim())
            {
                // Sanitize untrusted LLM quiz options: block hidden slash commands (`/cmd`, `/swarm`)
                parsed.options.retain(|o| {
                    let p = o.action_prompt.trim();
                    !p.is_empty() && !p.starts_with('/')
                });
                if !parsed.options.is_empty() {
                    if !parsed.options.iter().any(|o| o.recommended)
                        && let Some(first) = parsed.options.first_mut()
                    {
                        first.recommended = true;
                    }
                    quiz = Some(parsed);
                }
            }
            in_fence = false;
            fence_buf.clear();
            continue;
        }

        if in_fence {
            fence_buf.push_str(line);
            fence_buf.push('\n');
        } else {
            clean_lines.push(line.to_owned());
        }
    }

    if in_fence
        && quiz.is_none()
        && let Ok(mut parsed) = serde_json::from_str::<ChatQuiz>(fence_buf.trim())
    {
        parsed.options.retain(|o| {
            let p = o.action_prompt.trim();
            !p.is_empty() && !p.starts_with('/')
        });
        if !parsed.options.is_empty() {
            quiz = Some(parsed);
        }
    }

    (clean_lines.join("\n").trim().to_owned(), quiz)
}

/// Returns `true` if `tool_name` draws visual overlays directly onto the active chart.
pub fn is_chart_drawing_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "draw_horizontal_line"
            | "draw_trendline"
            | "draw_ray"
            | "draw_fib_retracement"
            | "draw_fib_extension"
            | "draw_parallel_channel"
            | "draw_zone"
            | "draw_order_block"
            | "draw_fvg"
            | "draw_position"
            | "draw_long_position"
            | "draw_short_position"
            | "draw_annotation"
            | "draw_callout"
            | "draw_price_label"
    )
}

/// Extracts up to 3 unique `http://` or `https://` URLs from a user prompt, trimming common
/// trailing punctuation and enclosing brackets/quotes cleanly.
pub fn extract_urls_from_prompt(prompt: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_tok in prompt.split_whitespace() {
        let tok = raw_tok.trim_start_matches(|c: char| {
            matches!(c, '(' | '[' | '{' | '<' | '"' | '\'')
        });
        let lower = tok.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            continue;
        }
        let cleaned = tok.trim_end_matches(|c: char| {
            matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>' | '"' | '\'')
        });
        if cleaned.len() <= 10 {
            continue;
        }
        if !out.iter().any(|existing| existing == cleaned) {
            out.push(cleaned.to_owned());
            if out.len() >= 3 {
                break;
            }
        }
    }
    out
}

/// Returns `true` when a user prompt explicitly asks for breaking news, catalysts, earnings,
/// macroeconomic prints, filings, or live web research that benefits from off-thread `web_search_live`.
pub fn prompt_needs_web_research(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    let triggers = [
        "news",
        "headline",
        "catalyst",
        "earnings",
        "fomc",
        "cpi",
        "nfp",
        "payroll",
        "fed ",
        "powell",
        "macro",
        "inflation",
        "sec ",
        "10-k",
        "10-q",
        "filing",
        "search the web",
        "web search",
        "websearch",
        "webfetch",
        "look up",
        "latest on",
        "why is ",
        "why did ",
        "what happened",
        "fundamental",
        "valuation",
        "etf flow",
        "funding rate",
        "calendar",
    ];
    triggers.iter().any(|kw| lower.contains(kw))
}

/// Strict allowlist of safe chart-analysis & read-only research tools that a `/swarm` specialist
/// LLM may emit inside a ```` ```galer-tools ```` block. Order-execution (`router:*`, `place_order`,
/// `close_position`), destructive (`clear_drawings`), workspace (`set_chart`), and script tools are
/// strictly rejected.
pub fn is_safe_swarm_chart_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.trim(),
        "draw_trendline"
            | "draw_horizontal_line"
            | "draw_ray"
            | "draw_fib_retracement"
            | "draw_fib_extension"
            | "draw_parallel_channel"
            | "draw_order_block"
            | "draw_fvg"
            | "draw_long_position"
            | "draw_short_position"
            | "draw_callout"
            | "draw_price_label"
            | "add_indicator"
            | "web_fetch"
            | "web_search"
            | "get_news"
            | "get_fundamentals"
            | "get_economic_calendar"
            | "get_crypto_derivatives"
    )
}

/// Normalizes common natural indicator slugs (e.g. `"bollinger-bands"`, `"ema20"`, `"rsi"`)
/// into canonical GALER `galer-indicators` library slugs.
pub fn normalize_indicator_slug(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "bollinger-bands" | "bollinger_bands" | "bollinger" | "bbands" | "bb" | "bb20" => {
            "bb-20".to_owned()
        }
        "ema9" => "ema-9".to_owned(),
        "ema20" => "ema-20".to_owned(),
        "ema50" => "ema-50".to_owned(),
        "ema200" => "ema-200".to_owned(),
        "sma20" => "sma-20".to_owned(),
        "sma50" => "sma-50".to_owned(),
        "sma200" => "sma-200".to_owned(),
        "wma20" => "wma-20".to_owned(),
        "rsi" | "rsi14" => "rsi-14".to_owned(),
        "atr" | "atr14" => "atr-14".to_owned(),
        "adx" | "adx14" => "adx-14".to_owned(),
        "cci" | "cci20" => "cci-20".to_owned(),
        "mfi" | "mfi14" => "mfi-14".to_owned(),
        "keltner" | "kc" | "kc20" => "kc-20".to_owned(),
        "donchian" | "dc" | "dc20" => "dc-20".to_owned(),
        "stoch" | "stochrsi" => "stoch-rsi".to_owned(),
        "parabolic-sar" | "parabolic" => "psar".to_owned(),
        "pivot-points" | "pivot" => "pivots".to_owned(),
        _ => lower,
    }
}

/// Removes ONLY prior auto-generated `"Swarm "`-prefixed drawings on the active instrument,
/// preserving every manual user drawing and all drawings on other instruments.
pub fn remove_stale_swarm_drawings(engine: &mut GalerEngine) -> usize {
    let ids: Vec<String> = engine
        .active_symbol()
        .map(|sym| {
            engine
                .drawings
                .for_instrument(&sym)
                .into_iter()
                .filter(|d| {
                    d.label
                        .as_deref()
                        .is_some_and(|lbl| lbl.starts_with("Swarm "))
                })
                .map(|d| d.id.clone())
                .collect()
        })
        .unwrap_or_default();
    let mut removed = 0_usize;
    for id in ids {
        if engine
            .dispatch("chart:removeDrawing", json!({ "id": id }))
            .is_ok()
        {
            removed = removed.saturating_add(1);
        }
    }
    removed
}

/// Validates and sanitizes an external specialist LLM tool call against [`is_safe_swarm_chart_tool`].
/// Returns `None` for any disallowed tool (such as `router:executePaper` or `place_order`), and
/// ensures every allowed drawing carries the `"Swarm "` label prefix for clean future refreshes.
pub fn sanitize_swarm_specialist_tool_call(call: &AgentToolCall) -> Option<AgentToolCall> {
    let tool = call.tool.trim();
    if !is_safe_swarm_chart_tool(tool) {
        return None;
    }
    let mut args = match &call.args {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    if tool == "add_indicator" {
        let slug = args
            .get("slug")
            .and_then(Value::as_str)
            .map(normalize_indicator_slug)
            .filter(|s| !s.is_empty())?;
        args.insert("slug".to_owned(), json!(slug));
    } else if matches!(
        tool,
        "web_fetch"
            | "web_search"
            | "get_news"
            | "get_fundamentals"
            | "get_economic_calendar"
            | "get_crypto_derivatives"
    ) {
        // Read-only research tools pass through cleanly without chart-drawing label prefixes.
    } else {
        let raw_label = args
            .get("label")
            .and_then(Value::as_str)
            .or_else(|| args.get("text").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let prefixed = match raw_label {
            Some(lbl) if lbl.starts_with("Swarm ") => lbl.to_owned(),
            Some(lbl) => format!("Swarm {lbl}"),
            None => "Swarm AI Overlay".to_owned(),
        };
        args.insert("label".to_owned(), json!(prefixed));
    }
    Some(AgentToolCall {
        tool: tool.to_owned(),
        args: Value::Object(args),
    })
}

/// Finds the nearest unfilled 3-candle Fair Value Gap `(bar_index, high, low, is_bullish)` in `bars`.
fn find_nearest_unfilled_fvg(
    bars: &[Bar],
    close: f64,
    prefer_bullish: bool,
) -> Option<(usize, f64, f64, bool)> {
    let n = bars.len();
    if n < 3 {
        return None;
    }
    let start = n.saturating_sub(100).max(2);
    let mut best_preferred: Option<(usize, f64, f64, bool, f64)> = None;
    let mut best_any: Option<(usize, f64, f64, bool, f64)> = None;

    for i in start..n {
        let (Some(b0), Some(b2)) = (bars.get(i.saturating_sub(2)), bars.get(i)) else {
            continue;
        };
        if b2.low > b0.high {
            let hi = b2.low;
            let lo = b0.high;
            let mut filled = false;
            for k in (i.saturating_add(1))..n {
                if bars.get(k).is_some_and(|bk| bk.low <= lo) {
                    filled = true;
                    break;
                }
            }
            if !filled {
                let mid = (hi + lo) * 0.5;
                let dist = (close - mid).abs();
                let cand = (i.saturating_sub(1), hi, lo, true, dist);
                if prefer_bullish
                    && best_preferred.is_none_or(|cur| dist < cur.4)
                {
                    best_preferred = Some(cand);
                }
                if best_any.is_none_or(|cur| dist < cur.4) {
                    best_any = Some(cand);
                }
            }
        }
        if b2.high < b0.low {
            let hi = b0.low;
            let lo = b2.high;
            let mut filled = false;
            for k in (i.saturating_add(1))..n {
                if bars.get(k).is_some_and(|bk| bk.high >= hi) {
                    filled = true;
                    break;
                }
            }
            if !filled {
                let mid = (hi + lo) * 0.5;
                let dist = (close - mid).abs();
                let cand = (i.saturating_sub(1), hi, lo, false, dist);
                if !prefer_bullish
                    && best_preferred.is_none_or(|cur| dist < cur.4)
                {
                    best_preferred = Some(cand);
                }
                if best_any.is_none_or(|cur| dist < cur.4) {
                    best_any = Some(cand);
                }
            }
        }
    }

    best_preferred
        .or(best_any)
        .map(|(idx, hi, lo, bull, _)| (idx, hi, lo, bull))
}

/// Finds the strongest active Demand (`prefer_bullish == true`) or Supply (`false`) Order Block
/// `(bar_index, high, low, is_bullish)` from real OHLCV candle displacement structure.
fn find_active_order_block(
    bars: &[Bar],
    structure: &MarketStructureSnapshot,
    prefer_bullish: bool,
) -> Option<(usize, f64, f64, bool)> {
    let n = bars.len();
    if n < 4 {
        return None;
    }
    let start = n.saturating_sub(90).max(1);
    let mut best_preferred: Option<(usize, f64, f64, bool, f64)> = None;
    let mut best_any: Option<(usize, f64, f64, bool, f64)> = None;
    let atr_floor = structure.atr_14 * 0.70;

    for i in start..(n.saturating_sub(1)) {
        let (Some(origin), Some(imp)) = (bars.get(i), bars.get(i.saturating_add(1))) else {
            continue;
        };
        let disp = (imp.close - imp.open).abs();
        if disp < atr_floor {
            continue;
        }
        // Check if zone stayed mostly active (not decisively broken through)
        if !origin.is_bullish() && imp.is_bullish() {
            let unmitigated = !bars
                .get((i.saturating_add(2))..)
                .unwrap_or(&[])
                .iter()
                .any(|bk| bk.close < origin.low);
            let score = disp * if unmitigated { 2.0 } else { 0.8 };
            let cand = (i, origin.high, origin.low, true, score);
            if prefer_bullish && best_preferred.is_none_or(|cur| score > cur.4) {
                best_preferred = Some(cand);
            }
            if best_any.is_none_or(|cur| score > cur.4) {
                best_any = Some(cand);
            }
        } else if origin.is_bullish() && !imp.is_bullish() {
            let unmitigated = !bars
                .get((i.saturating_add(2))..)
                .unwrap_or(&[])
                .iter()
                .any(|bk| bk.close > origin.high);
            let score = disp * if unmitigated { 2.0 } else { 0.8 };
            let cand = (i, origin.high, origin.low, false, score);
            if !prefer_bullish && best_preferred.is_none_or(|cur| score > cur.4) {
                best_preferred = Some(cand);
            }
            if best_any.is_none_or(|cur| score > cur.4) {
                best_any = Some(cand);
            }
        }
    }

    if let Some((idx, hi, lo, bull, _)) = best_preferred.or(best_any) {
        return Some((idx, hi, lo, bull));
    }

    if prefer_bullish {
        structure
            .bull_ob
            .map(|(i, h, l)| (i, h, l, true))
            .or_else(|| structure.bear_ob.map(|(i, h, l)| (i, h, l, false)))
    } else {
        structure
            .bear_ob
            .map(|(i, h, l)| (i, h, l, false))
            .or_else(|| structure.bull_ob.map(|(i, h, l)| (i, h, l, true)))
    }
}

/// Builds the full deterministic TradingView predictive auto-tooling suite for `/swarm` from live
/// `BarSeries`, `TradingAgentsCommitteeReport`, SMC structure, and active cell indicators.
///
/// Every generated drawing is prefixed with `"Swarm "` so repeated `/swarm` runs replace only prior
/// auto-generated overlays without touching user manual drawings.
#[allow(clippy::too_many_arguments)]
pub fn plan_swarm_predictive_tools(
    engine: &mut GalerEngine,
    committee: &crate::trading_agents::TradingAgentsCommitteeReport,
    tech: &crate::workflows::LiveQuantAnalysis,
    goal: &str,
    entry_price: f64,
    planned_sl: Option<f64>,
    planned_tp: Option<f64>,
    order_side: Option<&str>,
    is_veto: bool,
) -> Vec<AgentToolCall> {
    let mut plan = Vec::new();
    let bars: Vec<Bar> = engine
        .active_series()
        .map(|s| s.iter().collect())
        .unwrap_or_default();
    let n = bars.len();
    let structure = compute_market_structure(&bars);
    let step_ms = estimate_bar_step_ms(&bars, engine.active_timeframe().seconds);
    let close = if tech.close.is_finite() && tech.close > 0.0 {
        tech.close
    } else {
        bars.last().map_or(0.0, |b| b.close)
    };
    let last_time_ms = bars.last().map_or(0_i64, |b| b.time_ms);

    let is_bullish = match committee.rating {
        crate::trading_agents::InstitutionalRating::Buy
        | crate::trading_agents::InstitutionalRating::Overweight => true,
        crate::trading_agents::InstitutionalRating::Sell
        | crate::trading_agents::InstitutionalRating::Underweight => false,
        crate::trading_agents::InstitutionalRating::Hold => {
            tech.supertrend_bullish.unwrap_or(true)
        }
    };

    // 1. Forward-Projected Swing Trendline (+12 bars into the future!)
    if n >= 4 {
        let win_start = n.saturating_sub(110);
        let recent_pivots: Vec<PivotPoint> = if is_bullish {
            structure
                .swing_lows
                .iter()
                .copied()
                .filter(|p| p.bar_index >= win_start)
                .collect()
        } else {
            structure
                .swing_highs
                .iter()
                .copied()
                .filter(|p| p.bar_index >= win_start)
                .collect()
        };

        let swing_pair: Option<(PivotPoint, PivotPoint)> = if recent_pivots.len() >= 2 {
            let last_p = recent_pivots.last().copied();
            let prev_p = last_p.and_then(|lp| {
                recent_pivots
                    .iter()
                    .rev()
                    .skip(1)
                    .find(|p| lp.bar_index.saturating_sub(p.bar_index) >= 4)
                    .copied()
                    .or_else(|| {
                        recent_pivots
                            .get(recent_pivots.len().saturating_sub(2))
                            .copied()
                    })
            });
            prev_p.zip(last_p)
        } else {
            // Clean fallback from two halves of the recent lookback window
            let mid = win_start.saturating_add(n.saturating_sub(win_start) / 2);
            let pick_ext = |lo_idx: usize, hi_idx: usize| -> Option<PivotPoint> {
                let mut best: Option<PivotPoint> = None;
                for idx in lo_idx..hi_idx {
                    if let Some(b) = bars.get(idx) {
                        let px = if is_bullish { b.low } else { b.high };
                        let better = match best {
                            None => true,
                            Some(cur) => {
                                if is_bullish {
                                    px < cur.price
                                } else {
                                    px > cur.price
                                }
                            }
                        };
                        if better {
                            best = Some(PivotPoint {
                                bar_index: idx,
                                bars_ago: n.saturating_sub(1).saturating_sub(idx),
                                time_ms: b.time_ms,
                                price: px,
                                is_high: !is_bullish,
                            });
                        }
                    }
                }
                best
            };
            pick_ext(win_start, mid.max(win_start.saturating_add(1)))
                .zip(pick_ext(mid, n))
        };

        if let Some((a, b)) = swing_pair {
            let (first, second) = if a.bar_index <= b.bar_index {
                (a, b)
            } else {
                (b, a)
            };
            let dx_bars = second.bar_index.saturating_sub(first.bar_index).max(1) as f64;
            let raw_slope = (second.price - first.price) / dx_bars;
            let future_bars = 12_i64;
            let total_dx = (n.saturating_sub(1).saturating_sub(first.bar_index) as f64)
                + (future_bars as f64);
            let max_delta = (structure.atr_14 * 12.0)
                .max(close * 0.25)
                .max(1e-6);
            let delta = (raw_slope * total_dx).clamp(-max_delta, max_delta);
            let projected_price = (first.price + delta).max(close * 0.15).max(0.01);
            let projected_time_ms =
                last_time_ms.saturating_add(step_ms.saturating_mul(future_bars));

            plan.push(AgentToolCall {
                tool: "draw_trendline".to_owned(),
                args: json!({
                    "fromTimeMs": first.time_ms,
                    "fromPrice": first.price,
                    "toTimeMs": projected_time_ms,
                    "toPrice": projected_price,
                    "kind": "trendline",
                    "label": if is_bullish {
                        "Swarm Support Trend (+12b)"
                    } else {
                        "Swarm Resistance Trend (+12b)"
                    },
                    "colorHex": if is_bullish { 0x0038_C0FD_u64 } else { 0x00F9_7316_u64 },
                }),
            });
        }
    }

    // 2. Structural Resistance & Support Levels
    let res_px = if committee.resistance_price.is_finite() && committee.resistance_price > 0.0 {
        committee.resistance_price
    } else {
        structure
            .period_high
            .map_or(close * 1.02, |p| p.price)
    };
    let sup_px = if committee.support_price.is_finite() && committee.support_price > 0.0 {
        committee.support_price
    } else {
        structure
            .period_low
            .map_or((close * 0.98).max(0.01), |p| p.price)
    };
    if res_px.is_finite() && res_px > 0.0 {
        plan.push(AgentToolCall {
            tool: "draw_horizontal_line".to_owned(),
            args: json!({
                "price": res_px,
                "label": format!("Swarm Resistance (${})", format_order_px(res_px)),
                "colorHex": 0x00F9_5F6B_u64,
            }),
        });
    }
    if sup_px.is_finite() && sup_px > 0.0 {
        plan.push(AgentToolCall {
            tool: "draw_horizontal_line".to_owned(),
            args: json!({
                "price": sup_px,
                "label": format!("Swarm Support (${})", format_order_px(sup_px)),
                "colorHex": 0x0022_AB94_u64,
            }),
        });
    }

    // 3. Auto Fibonacci Retracement (direction-aware: low->high in uptrend, high->low in downtrend)
    if let (Some(lo), Some(hi)) = (structure.period_low, structure.period_high)
        && (hi.price - lo.price).abs() > 1e-9
    {
        let (from_pt, to_pt, fib_label) = if is_bullish {
            (lo, hi, "Swarm Fib Retracement (Bull)")
        } else {
            (hi, lo, "Swarm Fib Retracement (Bear)")
        };
        plan.push(AgentToolCall {
            tool: "draw_fib_retracement".to_owned(),
            args: json!({
                "fromTimeMs": from_pt.time_ms,
                "fromPrice": from_pt.price,
                "toTimeMs": to_pt.time_ms,
                "toPrice": to_pt.price,
                "extension": false,
                "label": fib_label,
                "colorHex": 0x00F5_9E0B_u64,
            }),
        });
    }

    // 4. Smart Money Order Block & Nearest Unfilled Fair Value Gap
    if let Some((ob_idx, ob_hi, ob_lo, ob_bull)) =
        find_active_order_block(&bars, &structure, is_bullish)
    {
        let ob_ago = n.saturating_sub(1).saturating_sub(ob_idx) as i64;
        plan.push(AgentToolCall {
            tool: "draw_order_block".to_owned(),
            args: json!({
                "fromBarOffset": ob_ago,
                "toBarOffset": -4,
                "high": ob_hi,
                "low": ob_lo,
                "label": if ob_bull {
                    "Swarm Demand OB"
                } else {
                    "Swarm Supply OB"
                },
                "colorHex": if ob_bull { 0x0022_AB94_u64 } else { 0x00F9_5F6B_u64 },
            }),
        });
    }

    let fvg_pick = find_nearest_unfilled_fvg(&bars, close, is_bullish).or_else(|| {
        if is_bullish {
            structure
                .bull_fvg
                .map(|(i, h, l)| (i, h, l, true))
                .or_else(|| structure.bear_fvg.map(|(i, h, l)| (i, h, l, false)))
        } else {
            structure
                .bear_fvg
                .map(|(i, h, l)| (i, h, l, false))
                .or_else(|| structure.bull_fvg.map(|(i, h, l)| (i, h, l, true)))
        }
    });
    if let Some((fvg_idx, fvg_hi, fvg_lo, fvg_bull)) = fvg_pick {
        let fvg_ago = n.saturating_sub(1).saturating_sub(fvg_idx) as i64;
        plan.push(AgentToolCall {
            tool: "draw_fvg".to_owned(),
            args: json!({
                "fromBarOffset": fvg_ago,
                "toBarOffset": -4,
                "high": fvg_hi,
                "low": fvg_lo,
                "label": if fvg_bull {
                    "Swarm Bull FVG"
                } else {
                    "Swarm Bear FVG"
                },
                "colorHex": if fvg_bull { 0x0010_B981_u64 } else { 0x00EF_4444_u64 },
            }),
        });
    }

    // 5. Forward Predictive Long/Short Trade Projection + Target Label (unified geometry, honors VETO & HOLD!)
    if !is_veto
        && let Some(side_str) = order_side
    {
        let is_long = side_str.eq_ignore_ascii_case("buy");
        let geom = committee.trade_plan.as_ref();
        let entry = geom
            .map(|g| g.entry_price)
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| (entry_price.is_finite() && entry_price > 0.0).then_some(entry_price))
            .unwrap_or(close);
        let sl = planned_sl
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| geom.map(|g| g.stop_price).filter(|v| v.is_finite() && *v > 0.0))
            .unwrap_or_else(|| {
                if is_long {
                    committee.scenario.bull_stop_price.max(1e-6)
                } else {
                    committee.scenario.bear_stop_price.max(entry + 1e-6)
                }
            });
        let tp = planned_tp
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| geom.map(|g| g.tp2_price).filter(|v| v.is_finite() && *v > 0.0))
            .unwrap_or(if is_long {
                committee.scenario.bull.target_price
            } else {
                committee.scenario.bear.target_price
            });
        if entry > 0.0 {
            let risk = (entry - sl).abs();
            let reward = (tp - entry).abs();
            let rr = if risk > 1e-9 { reward / risk } else { 0.0 };
            let pct_move = ((tp - entry) / entry) * 100.0;
            let future_end_ms = last_time_ms.saturating_add(step_ms.saturating_mul(12));

            plan.push(AgentToolCall {
                tool: if is_long {
                    "draw_long_position".to_owned()
                } else {
                    "draw_short_position".to_owned()
                },
                args: json!({
                    "entryTimeMs": last_time_ms,
                    "endTimeMs": future_end_ms,
                    "entryPrice": entry,
                    "targetPrice": tp,
                    "stopPrice": sl,
                    "label": format!(
                        "Swarm {} {} ({rr:.2}R)",
                        if is_long { "Long" } else { "Short" },
                        geom.map_or("Setup", |g| g.entry_kind.as_str()),
                    ),
                }),
            });

            plan.push(AgentToolCall {
                tool: "draw_price_label".to_owned(),
                args: json!({
                    "timeMs": future_end_ms,
                    "price": tp,
                    "label": format!(
                        "Swarm TP2 ${} ({pct_move:+.1}%)",
                        format_order_px(tp)
                    ),
                    "colorHex": if is_long { 0x0022_AB94_u64 } else { 0x00F9_5F6B_u64 },
                }),
            });
        }
    }

    // 6. Smart Confirmation Indicators (only attach missing slugs — zero duplicates!)
    let active_inds: Vec<String> = engine
        .workspace
        .active_cell()
        .map(|c| c.indicators.clone())
        .unwrap_or_default();
    let lower_goal = goal.to_ascii_lowercase();
    let mut desired_inds: Vec<&str> = vec!["ema-20", "ema-50", "rsi-14"];
    if lower_goal.contains("volatil")
        || lower_goal.contains("breakout")
        || lower_goal.contains("mean-reversion")
        || lower_goal.contains("mean reversion")
        || lower_goal.contains("bollinger")
        || lower_goal.contains("squeeze")
        || lower_goal.contains("band")
    {
        desired_inds.push("bb-20");
    }
    if lower_goal.contains("vwap")
        || lower_goal.contains("liquidity")
        || lower_goal.contains("mean-reversion")
        || lower_goal.contains("mean reversion")
        || lower_goal.contains("sweep")
        || lower_goal.contains("volume")
    {
        desired_inds.push("vwap");
    }
    if lower_goal.contains("ichimoku") || lower_goal.contains("cloud") {
        desired_inds.push("ichimoku");
    }
    if lower_goal.contains("macd") || lower_goal.contains("divergence") {
        desired_inds.push("macd");
    }
    if lower_goal.contains("supertrend") {
        desired_inds.push("supertrend");
    }

    let mut planned_inds: Vec<&str> = Vec::new();
    for slug in desired_inds {
        if !active_inds.iter().any(|existing| existing == slug)
            && !planned_inds.contains(&slug)
        {
            planned_inds.push(slug);
            plan.push(AgentToolCall {
                tool: "add_indicator".to_owned(),
                args: json!({ "slug": slug }),
            });
        }
    }

    plan
}

/// Detects a canonical GALER chart timeframe from natural trader phrasing such as
/// `"15mins"`, `"15 min"`, `"15 minutes"`, `"15m"`, `"5m"`, `"1 hour"`, `"4h"`, `"daily"`, `"1w"`.
pub fn detect_requested_timeframe(prompt: &str) -> Option<&'static str> {
    let lower = prompt.to_lowercase();
    let tokens: Vec<String> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    // 1. Single-token matches (check multi-digit timeframes first so "15mins" != "5m")
    for tok in &tokens {
        match tok.as_str() {
            "15m" | "15min" | "15mins" | "15minute" | "15minutes" | "m15" => return Some("15m"),
            "30m" | "30min" | "30mins" | "30minute" | "30minutes" | "m30" => return Some("30m"),
            "5m" | "5min" | "5mins" | "5minute" | "5minutes" | "m5" => return Some("5m"),
            "1m" | "1min" | "1mins" | "1minute" | "1minutes" | "m1" => return Some("1m"),
            "4h" | "4hr" | "4hrs" | "4hour" | "4hours" | "h4" => return Some("4h"),
            "1h" | "1hr" | "1hrs" | "1hour" | "1hours" | "h1" | "hourly" => return Some("1h"),
            "1d" | "1day" | "d1" | "daily" => return Some("1D"),
            "1w" | "1wk" | "1week" | "w1" | "weekly" => return Some("1W"),
            _ => {}
        }
    }

    // 2. Two-token natural pairs ("15 mins", "15 minutes", "4 hours", "1 day", "1 week")
    for pair in tokens.windows(2) {
        if let (Some(num), Some(unit)) = (pair.first(), pair.get(1)) {
            let is_min = matches!(unit.as_str(), "m" | "min" | "mins" | "minute" | "minutes");
            let is_hr = matches!(unit.as_str(), "h" | "hr" | "hrs" | "hour" | "hours");
            let is_day = matches!(unit.as_str(), "d" | "day" | "days");
            let is_wk = matches!(unit.as_str(), "w" | "wk" | "wks" | "week" | "weeks");
            if is_min {
                match num.as_str() {
                    "15" => return Some("15m"),
                    "30" => return Some("30m"),
                    "5" => return Some("5m"),
                    "1" | "one" => return Some("1m"),
                    _ => {}
                }
            } else if is_hr {
                match num.as_str() {
                    "4" | "four" => return Some("4h"),
                    "1" | "one" => return Some("1h"),
                    _ => {}
                }
            } else if is_day && matches!(num.as_str(), "1" | "one") {
                return Some("1D");
            } else if is_wk && matches!(num.as_str(), "1" | "one") {
                return Some("1W");
            }
        }
    }

    None
}

/// Detects whether a trader prompt asks a consulting / guidance question about where or how
/// to place Buy and Sell levels (e.g. `"what we need to place buy and sell"`, `"where to buy or sell"`).
pub fn is_buy_sell_consultation(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    if is_imperative_order_request(prompt) {
        return false;
    }
    lower.contains("buy and sell")
        || lower.contains("buy or sell")
        || lower.contains("buy/sell")
        || lower.contains("where to buy")
        || lower.contains("where to sell")
        || lower.contains("when to buy")
        || lower.contains("when to sell")
        || lower.contains("should i buy")
        || lower.contains("should i sell")
        || lower.contains("how to buy")
        || lower.contains("how to sell")
        || lower.contains("need to place buy")
        || lower.contains("need to place sell")
        || lower.contains("place buy and sell")
        || lower.contains("place buy or sell")
        || lower.contains("entry and stop")
        || lower.contains("stop loss")
        || lower.contains("take profit")
        || lower.contains("tp and sl")
        || lower.contains("sl and tp")
        || ((has_word(&lower, "buy") || has_word(&lower, "sell"))
            && (lower.contains('?')
                || has_word(&lower, "what")
                || has_word(&lower, "where")
                || has_word(&lower, "when")
                || has_word(&lower, "should")
                || has_word(&lower, "how")
                || lower.contains("need to")
                || lower.contains("level")
                || lower.contains("zone")))
}

/// Returns `true` when the engine's feed source represents synthetic / offline seed data
/// rather than live market candles.
pub fn is_offline_feed_source(source: &str) -> bool {
    let low = source.to_ascii_lowercase();
    low.contains("offline")
        || low.contains("seed")
        || low.contains("synthetic")
        || low.contains("simulated")
        || low.contains("deterministic")
        || low.contains("mock")
        || low.contains("prng")
}

/// Structured order intent parsed from natural or AI-Pick action prompts
/// (e.g. `"execute limit buy 1.281 BTCUSDT @ 91200 sl 88500.00 tp 96250.00 post_only"` or
/// `"stop-limit sell 0.5 ETHUSDT stop 3150 limit 3145 sl 3250 tp 2950"`).
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedOrderIntent {
    pub side: String,
    pub quantity: f64,
    pub symbol: Option<String>,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    /// Preserved order type: `"market"` | `"limit"` | `"stop"` | `"stop-limit"` | `"trailing-stop"`.
    pub order_type: String,
    /// Optional explicit limit/entry price for limit or stop-limit orders.
    pub limit_price: Option<f64>,
    /// Optional stop trigger price for stop or stop-limit orders.
    pub stop_price: Option<f64>,
    /// Optional post-only maker flag.
    pub post_only: bool,
    /// Optional reduce-only flag.
    pub reduce_only: bool,
    /// Optional time-in-force (`"GTC"` | `"IOC"` | `"FOK"`).
    pub time_in_force: Option<String>,
}

fn parse_positive_price_token(raw: &str) -> Option<f64> {
    let cleaned = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '$' | ',' | ';' | ')' | '(' | '[' | ']'))
        .replace(',', "");
    cleaned
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

fn format_order_px(px: f64) -> String {
    if px.abs() > 0.0 && px.abs() < 10.0 {
        format!("{px:.4}")
    } else {
        format!("{px:.2}")
    }
}

/// Extracts side, quantity, order_type (`market` | `limit` | `stop-limit` | `trailing-stop`),
/// limit_price, stop_price, post_only/reduce_only/TIF, optional symbol, and protective
/// `stop_loss` / `take_profit` prices from an imperative order or AI Pick action prompt.
pub fn parse_order_intent(prompt: &str) -> Option<ParsedOrderIntent> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    let has_side_or_route = has_word(&lower, "buy")
        || has_word(&lower, "sell")
        || has_word(&lower, "short")
        || has_word(&lower, "long")
        || has_word(&lower, "route")
        || has_word(&lower, "execute");
    if !has_side_or_route {
        return None;
    }

    let side = if has_word(&lower, "sell") || has_word(&lower, "short") {
        "sell".to_owned()
    } else {
        "buy".to_owned()
    };

    let mut order_type = if lower.contains("trailing-stop")
        || lower.contains("trailing_stop")
        || lower.contains("trailing stop")
    {
        "trailing-stop".to_owned()
    } else if lower.contains("stop-limit")
        || lower.contains("stop_limit")
        || lower.contains("stop limit")
    {
        "stop-limit".to_owned()
    } else if has_word(&lower, "limit") {
        "limit".to_owned()
    } else {
        "market".to_owned()
    };
    let mut post_only = lower.contains("post_only")
        || lower.contains("post-only")
        || lower.contains("postonly")
        || lower.contains("post only");
    let reduce_only = lower.contains("reduce_only")
        || lower.contains("reduce-only")
        || lower.contains("reduceonly")
        || lower.contains("reduce only");
    let time_in_force = if has_word(&lower, "ioc") {
        Some("IOC".to_owned())
    } else if has_word(&lower, "fok") {
        Some("FOK".to_owned())
    } else if has_word(&lower, "gtc") || post_only {
        Some("GTC".to_owned())
    } else {
        None
    };

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let mut stop_loss: Option<f64> = None;
    let mut take_profit: Option<f64> = None;
    let mut limit_price: Option<f64> = None;
    let mut stop_price: Option<f64> = None;
    let mut quantity: Option<f64> = None;
    let mut symbol: Option<String> = None;

    let mut idx = 0_usize;
    while idx < tokens.len() {
        let Some(&tok) = tokens.get(idx) else {
            break;
        };
        let norm = tok
            .trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']'))
            .to_ascii_lowercase();

        // Inline `limit=1234`, `limit_price=1234`, `entry=1234`, `@1234`
        if let Some(rest) = norm
            .strip_prefix("limit=")
            .or_else(|| norm.strip_prefix("limit:"))
            .or_else(|| norm.strip_prefix("limit_price="))
            .or_else(|| norm.strip_prefix("limit_price:"))
            .or_else(|| norm.strip_prefix("limitprice="))
            .or_else(|| norm.strip_prefix("limitprice:"))
            .or_else(|| norm.strip_prefix("entry="))
            .or_else(|| norm.strip_prefix("entry:"))
            .or_else(|| norm.strip_prefix("price="))
            .or_else(|| norm.strip_prefix("price:"))
            .or_else(|| norm.strip_prefix('@'))
        {
            if let Some(px) = parse_positive_price_token(rest) {
                limit_price = Some(px);
                if order_type == "market" {
                    order_type = "limit".to_owned();
                }
                idx += 1;
                continue;
            }
            if let Some(next_tok) = tokens.get(idx + 1)
                && let Some(px) = parse_positive_price_token(next_tok)
            {
                limit_price = Some(px);
                if order_type == "market" {
                    order_type = "limit".to_owned();
                }
                idx += 2;
                continue;
            }
        }

        // Inline `stop_price=1234`, `trigger=1234`
        if let Some(rest) = norm
            .strip_prefix("stop_price=")
            .or_else(|| norm.strip_prefix("stop_price:"))
            .or_else(|| norm.strip_prefix("stopprice="))
            .or_else(|| norm.strip_prefix("stopprice:"))
            .or_else(|| norm.strip_prefix("trigger="))
            .or_else(|| norm.strip_prefix("trigger:"))
        {
            if let Some(px) = parse_positive_price_token(rest) {
                stop_price = Some(px);
                idx += 1;
                continue;
            }
            if let Some(next_tok) = tokens.get(idx + 1)
                && let Some(px) = parse_positive_price_token(next_tok)
            {
                stop_price = Some(px);
                idx += 2;
                continue;
            }
        }

        // Space-separated `@ <px>` or `at <px>` or `entry <px>` or `limit <px>` (only when followed by a price, not "limit buy")
        if matches!(norm.as_str(), "@" | "at" | "entry" | "limit" | "limit_price")
            && let Some(next_tok) = tokens.get(idx + 1)
            && (next_tok.starts_with('$') || (norm != "limit" || quantity.is_some()))
            && let Some(px) = parse_positive_price_token(next_tok)
        {
            limit_price = Some(px);
            if order_type == "market" {
                order_type = "limit".to_owned();
            }
            idx += 2;
            continue;
        }
        if matches!(norm.as_str(), "trigger" | "stop_price")
            && let Some(next_tok) = tokens.get(idx + 1)
            && let Some(px) = parse_positive_price_token(next_tok)
        {
            stop_price = Some(px);
            idx += 2;
            continue;
        }

        // Inline `sl=1234`, `sl:1234`, `stop_loss=1234`, `stop-loss:1234`
        if let Some(rest) = norm
            .strip_prefix("sl=")
            .or_else(|| norm.strip_prefix("sl:"))
            .or_else(|| norm.strip_prefix("stop_loss="))
            .or_else(|| norm.strip_prefix("stop_loss:"))
            .or_else(|| norm.strip_prefix("stop-loss="))
            .or_else(|| norm.strip_prefix("stop-loss:"))
            .or_else(|| norm.strip_prefix("stoploss="))
            .or_else(|| norm.strip_prefix("stoploss:"))
        {
            if let Some(px) = parse_positive_price_token(rest) {
                stop_loss = Some(px);
                idx += 1;
                continue;
            }
            if let Some(next_tok) = tokens.get(idx + 1)
                && let Some(px) = parse_positive_price_token(next_tok)
            {
                stop_loss = Some(px);
                idx += 2;
                continue;
            }
        }

        // Inline `tp=1234`, `tp:1234`, `take_profit=1234`, `take-profit:1234`
        if let Some(rest) = norm
            .strip_prefix("tp=")
            .or_else(|| norm.strip_prefix("tp:"))
            .or_else(|| norm.strip_prefix("tp1="))
            .or_else(|| norm.strip_prefix("tp1:"))
            .or_else(|| norm.strip_prefix("take_profit="))
            .or_else(|| norm.strip_prefix("take_profit:"))
            .or_else(|| norm.strip_prefix("take-profit="))
            .or_else(|| norm.strip_prefix("take-profit:"))
            .or_else(|| norm.strip_prefix("takeprofit="))
            .or_else(|| norm.strip_prefix("takeprofit:"))
        {
            if let Some(px) = parse_positive_price_token(rest) {
                take_profit = Some(px);
                idx += 1;
                continue;
            }
            if let Some(next_tok) = tokens.get(idx + 1)
                && let Some(px) = parse_positive_price_token(next_tok)
            {
                take_profit = Some(px);
                idx += 2;
                continue;
            }
        }

        // Space-separated `sl <px>`, `stop_loss <px>`, `stop loss <px>`
        if matches!(norm.as_str(), "sl" | "stop_loss" | "stop-loss" | "stoploss") {
            if let Some(next_tok) = tokens.get(idx + 1)
                && let Some(px) = parse_positive_price_token(next_tok)
            {
                stop_loss = Some(px);
                idx += 2;
                continue;
            }
            idx += 1;
            continue;
        }
        if norm == "stop"
            && tokens
                .get(idx + 1)
                .is_some_and(|n| n.trim_end_matches(':').eq_ignore_ascii_case("loss"))
        {
            if let Some(px_tok) = tokens.get(idx + 2)
                && let Some(px) = parse_positive_price_token(px_tok)
            {
                stop_loss = Some(px);
                idx += 3;
                continue;
            }
            idx += 2;
            continue;
        }
        if norm == "stop"
            && quantity.is_some()
            && let Some(next_tok) = tokens.get(idx + 1)
            && let Some(px) = parse_positive_price_token(next_tok)
        {
            stop_price = Some(px);
            idx += 2;
            continue;
        }

        // Space-separated `tp <px>`, `take_profit <px>`, `take profit <px>`
        if matches!(
            norm.as_str(),
            "tp" | "tp1" | "take_profit" | "take-profit" | "takeprofit"
        ) {
            if let Some(next_tok) = tokens.get(idx + 1)
                && let Some(px) = parse_positive_price_token(next_tok)
            {
                take_profit = Some(px);
                idx += 2;
                continue;
            }
            idx += 1;
            continue;
        }
        if norm == "take"
            && tokens
                .get(idx + 1)
                .is_some_and(|n| n.trim_end_matches(':').eq_ignore_ascii_case("profit"))
        {
            if let Some(px_tok) = tokens.get(idx + 2)
                && let Some(px) = parse_positive_price_token(px_tok)
            {
                take_profit = Some(px);
                idx += 3;
                continue;
            }
            idx += 2;
            continue;
        }

        if quantity.is_none()
            && !tok.starts_with('$')
            && let Some(q) = parse_positive_price_token(tok)
        {
            quantity = Some(q);
            idx += 1;
            continue;
        }

        let clean_sym = tok.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '.' | '!'));
        let is_kw = matches!(
            norm.as_str(),
            "buy"
                | "sell"
                | "short"
                | "long"
                | "execute"
                | "paper"
                | "route"
                | "plan"
                | "market"
                | "limit"
                | "stop-limit"
                | "stop_limit"
                | "trailing"
                | "trailing-stop"
                | "trailing_stop"
                | "post"
                | "only"
                | "post_only"
                | "post-only"
                | "postonly"
                | "reduce"
                | "reduce_only"
                | "reduce-only"
                | "reduceonly"
                | "gtc"
                | "ioc"
                | "fok"
                | "order"
                | "place"
                | "open"
                | "at"
                | "on"
                | "for"
                | "with"
                | "across"
                | "and"
                | "in"
                | "of"
                | "size"
                | "qty"
                | "quantity"
                | "entry"
                | "stop"
                | "loss"
                | "take"
                | "profit"
                | "trigger"
                | "pullback"
                | "binance"
                | "coinbase"
                | "okx"
                | "kraken"
                | "bybit"
        );
        if symbol.is_none()
            && !is_kw
            && clean_sym.len() >= 2
            && clean_sym.chars().any(|c| c.is_ascii_alphabetic())
            && clean_sym
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '_')
        {
            symbol = Some(clean_sym.to_owned());
        }

        idx += 1;
    }

    if order_type == "limit" && limit_price.is_some() && !post_only && lower.contains("pullback") {
        post_only = true;
    }

    Some(ParsedOrderIntent {
        side,
        quantity: quantity.unwrap_or(0.5),
        symbol,
        stop_loss,
        take_profit,
        order_type,
        limit_price,
        stop_price,
        post_only,
        reduce_only,
        time_in_force,
    })
}

/// Best-effort instrument resolution helper shared across `galer-acp` modules.
pub(crate) fn resolve_instrument_id_opt(engine: &GalerEngine, raw: &str) -> Option<InstrumentId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(':') {
        return InstrumentId::new(trimmed).ok();
    }
    let upper = trimmed.to_uppercase();
    for key in engine.quotes.keys() {
        let sym_part = key.split_once(':').map_or(key.as_str(), |(_, s)| s);
        if sym_part.eq_ignore_ascii_case(&upper) {
            return InstrumentId::new(key).ok();
        }
    }
    for (key, _) in engine.series_cache.keys() {
        let sym_part = key.split_once(':').map_or(key.as_str(), |(_, s)| s);
        if sym_part.eq_ignore_ascii_case(&upper) {
            return InstrumentId::new(key).ok();
        }
    }
    let mapped = match upper.as_str() {
        "BTC" | "BTCUSDT" => "BINANCE:BTCUSDT",
        "ETH" | "ETHUSDT" => "BINANCE:ETHUSDT",
        "SOL" | "SOLUSDT" => "BINANCE:SOLUSDT",
        "XRP" | "XRPUSDT" => "BINANCE:XRPUSDT",
        "BNB" | "BNBUSDT" => "BINANCE:BNBUSDT",
        "DOGE" | "DOGEUSDT" => "BINANCE:DOGEUSDT",
        "AVAX" | "AVAXUSDT" => "BINANCE:AVAXUSDT",
        "NVDA" => "NASDAQ:NVDA",
        "AAPL" => "NASDAQ:AAPL",
        "MSFT" => "NASDAQ:MSFT",
        "TSLA" => "NASDAQ:TSLA",
        "META" => "NASDAQ:META",
        "AMZN" => "NASDAQ:AMZN",
        "QQQ" => "NASDAQ:QQQ",
        "SPY" => "NYSE:SPY",
        "IWM" => "NYSE:IWM",
        "EURUSD" => "FX:EURUSD",
        "USDJPY" => "FX:USDJPY",
        "GBPUSD" => "FX:GBPUSD",
        "XAUUSD" | "GOLD" => "COMMODITY:XAUUSD",
        "USOIL" | "OIL" => "COMMODITY:USOIL",
        _ => return None,
    };
    InstrumentId::new(mapped).ok()
}

/// Returns `true` ONLY when the prompt is an imperative command to execute/route a paper order
/// right now (e.g. `"buy 0.5 btcusdt"`, `"route buy 0.5 paper"`, `"execute sell 1"`).
/// Questions like `"what we need to place buy and sell"` return `false` so the agent analyzes &
/// draws levels instead of firing a premature order ticket.
pub fn is_imperative_order_request(prompt: &str) -> bool {
    let trimmed = prompt.trim();
    let lower = trimmed.to_lowercase();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return false;
    }
    let has_exec_kw = has_word(&lower, "buy")
        || has_word(&lower, "sell")
        || has_word(&lower, "route")
        || has_word(&lower, "execute");
    if !has_exec_kw {
        return false;
    }
    // Never treat questions, dual-side consultations, or chart drawing / plan-only requests as imperative orders
    if lower.contains('?')
        || lower.contains("plan only")
        || lower.contains("draw")
        || lower.contains("setup")
        || lower.contains("buy and sell")
        || lower.contains("buy or sell")
        || lower.contains("buy/sell")
        || lower.contains("need to")
        || has_word(&lower, "what")
        || has_word(&lower, "where")
        || has_word(&lower, "when")
        || has_word(&lower, "should")
        || has_word(&lower, "how")
        || has_word(&lower, "why")
        || has_word(&lower, "analyz")
        || lower.contains("analy")
        || lower.contains("trend")
        || lower.contains("outlook")
        || lower.contains("quiz")
    {
        return false;
    }
    let starts_imperative = lower.starts_with("buy ")
        || lower.starts_with("sell ")
        || lower.starts_with("route ")
        || lower.starts_with("execute ")
        || lower.starts_with("place buy")
        || lower.starts_with("place sell")
        || lower.starts_with("limit buy")
        || lower.starts_with("limit sell")
        || lower.starts_with("market buy")
        || lower.starts_with("market sell")
        || lower.starts_with("open long")
        || lower.starts_with("open short")
        || lower == "buy"
        || lower == "sell";
    let has_numeric_qty = trimmed
        .split_whitespace()
        .any(|tok| tok.parse::<f64>().is_ok_and(|q| q.is_finite() && q > 0.0));
    starts_imperative
        || has_numeric_qty
        || lower.contains("place order")
        || lower.contains("execute paper")
        || lower.contains("route paper")
}

/// Returns `true` when the prompt is too vague or underspecified, so the agent should guide the
/// trader cleanly with an interactive `A / B / C / D` quiz instead of guessing blindly.
pub fn is_unclear_prompt_needing_quiz(prompt: &str) -> bool {
    let trimmed = prompt.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return false;
    }
    let lower = trimmed.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return true;
    }

    // Explicit help / quiz / greeting / open-ended request
    let explicit_quiz = matches!(
        lower.trim_matches(|c: char| c == '?' || c == '!' || c == '.'),
        "help"
            | "menu"
            | "options"
            | "quiz"
            | "start"
            | "guide"
            | "hi"
            | "hello"
            | "hey"
            | "yo"
            | "sup"
            | "idk"
            | "not sure"
            | "what should i do"
            | "what do i do"
            | "what can you do"
            | "what next"
            | "trade"
            | "check"
            | "check market"
            | "market"
            | "chart"
            | "analyze"
            | "analyse"
    );
    if explicit_quiz {
        return true;
    }

    // Clear concrete requests never trigger a clarification quiz
    if detect_requested_timeframe(prompt).is_some()
        || is_imperative_order_request(prompt)
        || is_buy_sell_consultation(prompt)
    {
        return false;
    }

    let has_clear_action = lower.contains("next move")
        || lower.contains("trend")
        || lower.contains("bias")
        || lower.contains("direction")
        || lower.contains("outlook")
        || lower.contains("forecast")
        || lower.contains("predict")
        || lower.contains("support")
        || lower.contains("resistance")
        || lower.contains("draw")
        || lower.contains("line")
        || lower.contains("mark")
        || lower.contains("fib")
        || lower.contains("zone")
        || lower.contains("fvg")
        || lower.contains("order block")
        || lower.contains("setup")
        || lower.contains("clear")
        || lower.contains("list")
        || lower.contains("add ")
        || lower.contains("remove ")
        || lower.contains("indicator")
        || lower.contains("rsi")
        || lower.contains("macd")
        || lower.contains("vwap")
        || lower.contains("supertrend")
        || lower.contains("ichimoku")
        || lower.contains("bollinger")
        || lower.contains("backtest")
        || lower.contains("pine")
        || lower.contains("alert")
        || lower.contains("snapshot")
        || lower.contains("nbbo")
        || lower.contains("spread")
        || lower.contains("liquidity")
        || lower.contains("depth")
        || lower.contains("light")
        || lower.contains("dark")
        || lower.contains("var")
        || lower.contains("cvar")
        || lower.contains("sharpe")
        || lower.contains("sortino")
        || lower.contains("beta")
        || lower.contains("alpha")
        || lower.contains("correlat")
        || lower.contains("regime")
        || lower.contains("squeeze")
        || lower.contains("scenario")
        || lower.contains("bull")
        || lower.contains("bear")
        || lower.contains("sizing")
        || lower.contains("position size")
        || lower.contains("portfolio")
        || lower.contains("optimiz")
        || lower.contains("dcf")
        || lower.contains("technical")
        || lower.contains("momentum")
        || lower.contains("switch")
        || lower.contains("open ")
        || lower.contains("change to")
        || lower.contains("go to")
        || lower.contains("load ")
        || lower.contains("crossing")
        || lower.contains("slope");
    if has_clear_action {
        return false;
    }

    // Short vague prompts like "btc", "eth", "check btc", "analyze btc", "nvda?"
    words.len() <= 3
}

/// Builds a clean, symbol-aware `A / B / C / D` clarification quiz when the user's request is vague.
pub fn build_clarification_quiz(engine: &mut GalerEngine, _prompt: &str) -> (String, ChatQuiz) {
    let tech = compute_live_technicals(engine);
    let sym = tech.sym_short.clone();
    let tf = tech.timeframe.clone();
    let intro = format!(
        "Quick pick on {sym} ({tf}) — click A–D or type a letter:"
    );
    let quiz = ChatQuiz {
        question: format!("What should I do on {sym} right now?"),
        options: vec![
            ChatQuizOption {
                key: "A".to_owned(),
                label: "15m Next-Move & Auto Chart Markup".to_owned(),
                description: "Switch to 15m, draw S/R, trendline, zone & AI decision setup".to_owned(),
                action_prompt: format!("analyze what next move trends for 15mins on {sym}"),
                recommended: true,
            },
            ChatQuizOption {
                key: "B".to_owned(),
                label: "Auto AI Buy / Sell Decision".to_owned(),
                description: "Let AI decide BUY, SELL, or WAIT with exact Entry, SL, TP & size".to_owned(),
                action_prompt: format!("what we need to place buy and sell on {sym} ({tf})"),
                recommended: false,
            },
            ChatQuizOption {
                key: "C".to_owned(),
                label: "Higher-TF Swing Outlook (4h)".to_owned(),
                description: "Switch to 4h, plot Fib retracement, S/R & macro trend".to_owned(),
                action_prompt: format!("analyze 4h next move trends with fib retracement on {sym}"),
                recommended: false,
            },
            ChatQuizOption {
                key: "D".to_owned(),
                label: "5m Scalp Momentum & Indicators".to_owned(),
                description: "Switch to 5m, attach VWAP + RSI and mark breakout levels".to_owned(),
                action_prompt: format!("analyze 5m next move trends and add vwap and rsi on {sym}"),
                recommended: false,
            },
        ],
        selected_key: None,
        quant_meta: None,
    };
    (intro, quiz)
}

/// Builds a decisive AI-led `A / B / C / D` execution card from the live calibrated `TradingAgents`
/// verdict using unified [`TradeGeometryPlan`] levels (Pullback Limit / Stop-Limit + honest structural
/// TP1/TP2 + calibrated `[e8]` probability & EV_R attached via `quant_meta`).
pub fn build_ai_decision_quiz(
    engine: &mut GalerEngine,
    committee: &crate::trading_agents::TradingAgentsCommitteeReport,
) -> ChatQuiz {
    let tech = compute_live_technicals(engine);
    let sym = tech.sym_short.clone();
    let tf = tech.timeframe.clone();
    let close = tech.close;
    let res = committee.resistance_price;
    let sup = committee.support_price;
    let qty = if committee.sized_units.is_finite() && committee.sized_units > 0.001 {
        committee.sized_units
    } else {
        0.5
    };
    let half_qty = (qty * 0.5).max(0.001);
    let rating_lbl = committee.rating.label();
    let is_veto = committee.risk_verdict.eq_ignore_ascii_case("VETO");
    let qmeta = committee.quant_meta();
    let cal_tag = match (qmeta.p_tp_pct, qmeta.p_tp_lower_90_pct, qmeta.effective_n, qmeta.ev_r) {
        (Some(p), Some(lb), Some(n), Some(ev)) => {
            format!("P(TP) {p:.0}% [LB {lb:.0}%, n={n:.0}] · EV {ev:+.2}R")
        }
        _ => format!("Regime {}", qmeta.regime),
    };
    let alt_tf = match tf.as_str() {
        "1m" | "5m" => "15m",
        "15m" | "30m" => "1h",
        "1h" => "4h",
        _ => "15m",
    };

    let decision = if is_veto {
        "WAIT"
    } else {
        match committee.rating {
            crate::trading_agents::InstitutionalRating::Buy
            | crate::trading_agents::InstitutionalRating::Overweight => "BUY",
            crate::trading_agents::InstitutionalRating::Sell
            | crate::trading_agents::InstitutionalRating::Underweight => "SELL",
            crate::trading_agents::InstitutionalRating::Hold => "WAIT",
        }
    };

    let geom = committee.trade_plan.as_ref();
    let raw_entry_kind = geom.map_or("PULLBACK_LIMIT", |g| g.entry_kind.as_str());
    let entry_kind = if (decision == "BUY" || decision == "SELL") && raw_entry_kind == "WAIT" {
        "PULLBACK_LIMIT"
    } else {
        raw_entry_kind
    };
    let atr_pad = committee
        .scenario
        .atr_14
        .max(close * 0.001)
        .max(1e-6);
    let base_entry_px = geom.map_or(close, |g| g.entry_price);
    // Ensure Post-Only Pullback Limit entry sits strictly passive (never crossing live bid/ask)
    let entry_px = if entry_kind == "PULLBACK_LIMIT" {
        if decision == "BUY" {
            let passive_cap = tech
                .best_bid
                .unwrap_or(close)
                .min(close)
                - 0.35 * atr_pad;
            if base_entry_px >= tech.best_bid.unwrap_or(close) {
                passive_cap.max(1e-6)
            } else {
                base_entry_px
            }
        } else if decision == "SELL" {
            let passive_floor = tech
                .best_ask
                .unwrap_or(close)
                .max(close)
                + 0.35 * atr_pad;
            if base_entry_px <= tech.best_ask.unwrap_or(close) {
                passive_floor
            } else {
                base_entry_px
            }
        } else {
            base_entry_px
        }
    } else {
        base_entry_px
    };
    let (sl_px, tp1_px, tp2_px, rr_val) = if decision == "SELL" {
        if let Some(g) = geom.filter(|g| g.direction == "short") {
            (g.stop_price, g.tp1_price, g.tp2_price, g.r_multiple)
        } else {
            let sl = committee.scenario.bear_stop_price.max(entry_px + 0.5 * atr_pad);
            let tp = committee.scenario.bear.target_price.min((entry_px - 0.5 * atr_pad).max(1e-6));
            (sl, tp, tp, committee.scenario.bear_r_multiple)
        }
    } else if let Some(g) = geom.filter(|g| g.direction == "long") {
        (g.stop_price, g.tp1_price, g.tp2_price, g.r_multiple)
    } else {
        let sl = committee.scenario.bull_stop_price.min((entry_px - 0.5 * atr_pad).max(1e-6));
        let tp = committee.scenario.bull.target_price.max(entry_px + 0.5 * atr_pad);
        (sl, tp, tp, committee.scenario.r_multiple)
    };
    let order_cmd_prefix = match entry_kind {
        "STOP_LIMIT" => "execute stop-limit",
        "MARKET" => "execute market",
        _ => "execute limit",
    };
    let post_only_flag = if entry_kind == "PULLBACK_LIMIT" {
        " post_only"
    } else {
        ""
    };

    match decision {
        "BUY" => {
            let entry_str = format_order_px(entry_px);
            let sl_str = format_order_px(sl_px);
            let tp1_str = format_order_px(tp1_px);
            let tp2_str = format_order_px(tp2_px);
            ChatQuiz {
                question: format!("AI Decision: BUY {sym} ({tf}) — {cal_tag}"),
                options: vec![
                    ChatQuizOption {
                        key: "A".to_owned(),
                        label: format!("Place {entry_kind} BUY ({qty:.3} {sym} @ ${entry_str})"),
                        description: format!(
                            "AI Pick ({rating_lbl} · {cal_tag}): SL ${sl_str} · TP1 ${tp1_str} / TP2 ${tp2_str} ({rr_val:.2}R)"
                        ),
                        action_prompt: format!(
                            "{order_cmd_prefix} buy {qty:.3} {sym} @ {entry_str} sl {sl_str} tp {tp2_str}{post_only_flag}"
                        ),
                        recommended: true,
                    },
                    ChatQuizOption {
                        key: "B".to_owned(),
                        label: format!("Conservative Half-Size BUY ({half_qty:.3} {sym} @ ${entry_str})"),
                        description: format!(
                            "0.5x size · {entry_kind} · SL ${sl_str} / TP1 ${tp1_str} / TP2 ${tp2_str}"
                        ),
                        action_prompt: format!(
                            "{order_cmd_prefix} buy {half_qty:.3} {sym} @ {entry_str} sl {sl_str} tp {tp2_str}{post_only_flag}"
                        ),
                        recommended: false,
                    },
                    ChatQuizOption {
                        key: "C".to_owned(),
                        label: format!("Wait & Alert @ ${res:.2}"),
                        description: "Skip entry — alert if price breaks above structural resistance"
                            .to_owned(),
                        action_prompt: format!("set alert at {res:.2}"),
                        recommended: false,
                    },
                    ChatQuizOption {
                        key: "D".to_owned(),
                        label: format!("Confirm Trend on {alt_tf} Chart"),
                        description: format!(
                            "Switch to {alt_tf}, redraw levels & verify higher-TF bias"
                        ),
                        action_prompt: format!("analyze what next move trends for {alt_tf}"),
                        recommended: false,
                    },
                ],
                selected_key: None,
                quant_meta: Some(qmeta),
            }
        }
        "SELL" => {
            let entry_str = format_order_px(entry_px);
            let sl_str = format_order_px(sl_px);
            let tp1_str = format_order_px(tp1_px);
            let tp2_str = format_order_px(tp2_px);
            ChatQuiz {
                question: format!("AI Decision: SELL {sym} ({tf}) — {cal_tag}"),
                options: vec![
                    ChatQuizOption {
                        key: "A".to_owned(),
                        label: format!("Place {entry_kind} SELL ({qty:.3} {sym} @ ${entry_str})"),
                        description: format!(
                            "AI Pick ({rating_lbl} · {cal_tag}): SL ${sl_str} · TP1 ${tp1_str} / TP2 ${tp2_str} ({rr_val:.2}R)"
                        ),
                        action_prompt: format!(
                            "{order_cmd_prefix} sell {qty:.3} {sym} @ {entry_str} sl {sl_str} tp {tp2_str}{post_only_flag}"
                        ),
                        recommended: true,
                    },
                    ChatQuizOption {
                        key: "B".to_owned(),
                        label: format!("Conservative Half-Size SELL ({half_qty:.3} {sym} @ ${entry_str})"),
                        description: format!(
                            "0.5x short · {entry_kind} · SL ${sl_str} / TP1 ${tp1_str} / TP2 ${tp2_str}"
                        ),
                        action_prompt: format!(
                            "{order_cmd_prefix} sell {half_qty:.3} {sym} @ {entry_str} sl {sl_str} tp {tp2_str}{post_only_flag}"
                        ),
                        recommended: false,
                    },
                    ChatQuizOption {
                        key: "C".to_owned(),
                        label: format!("Wait & Alert @ ${sup:.2}"),
                        description: "Skip entry — alert if price breaks below structural support"
                            .to_owned(),
                        action_prompt: format!("set alert at {sup:.2}"),
                        recommended: false,
                    },
                    ChatQuizOption {
                        key: "D".to_owned(),
                        label: format!("Confirm Trend on {alt_tf} Chart"),
                        description: format!(
                            "Switch to {alt_tf}, redraw levels & verify higher-TF bias"
                        ),
                        action_prompt: format!("analyze what next move trends for {alt_tf}"),
                        recommended: false,
                    },
                ],
                selected_key: None,
                quant_meta: Some(qmeta),
            }
        }
        _ => {
            let bullish_lean = committee.pillars.composite_score >= 0.0;
            let trigger = if bullish_lean { res } else { sup };
            let (lean_lbl, lean_cmd, lean_sl, lean_tp) = if bullish_lean {
                (
                    "BUY",
                    "buy",
                    committee.scenario.bull_stop_price,
                    committee.scenario.bull.target_price,
                )
            } else {
                (
                    "SELL",
                    "sell",
                    committee.scenario.bear_stop_price,
                    committee.scenario.bear.target_price,
                )
            };
            let lean_entry_str = format_order_px(close);
            let lean_sl_str = format_order_px(lean_sl);
            let lean_tp_str = format_order_px(lean_tp);
            let wait_reason = qmeta
                .calendar_blackout
                .clone()
                .or_else(|| qmeta.abstention_reasons.first().cloned())
                .unwrap_or_else(|| format!("{} · {}", rating_lbl, committee.risk_verdict));
            ChatQuiz {
                question: format!("AI Decision: WAIT on {sym} ({tf}) — {cal_tag}"),
                options: vec![
                    ChatQuizOption {
                        key: "A".to_owned(),
                        label: format!("Follow AI: Stay Flat & Alert @ ${trigger:.2}"),
                        description: format!(
                            "WAIT ({wait_reason}) — alert when structural level breaks"
                        ),
                        action_prompt: format!("set alert at {trigger:.2}"),
                        recommended: true,
                    },
                    ChatQuizOption {
                        key: "B".to_owned(),
                        label: format!("Scan {alt_tf} for Cleaner Setup"),
                        description: format!(
                            "Switch to {alt_tf}, redraw levels & check higher-TF trend"
                        ),
                        action_prompt: format!("analyze what next move trends for {alt_tf}"),
                        recommended: false,
                    },
                    ChatQuizOption {
                        key: "C".to_owned(),
                        label: "Run 3-Stage Typed-JSON Swarm".to_owned(),
                        description: format!(
                            "Spawn 4 blind specialists + adversarial debate + Hybrid Arbiter on {sym}"
                        ),
                        action_prompt: format!(
                            "/swarm Resolve BUY vs SELL decision on {sym} ({tf})"
                        ),
                        recommended: false,
                    },
                    ChatQuizOption {
                        key: "D".to_owned(),
                        label: format!("Manual Override: Half-Size Limit {lean_lbl} ({half_qty:.3} {sym})"),
                        description: format!(
                            "Reduced 0.5x {lean_lbl} @ ${lean_entry_str} · SL ${lean_sl_str} / TP ${lean_tp_str}"
                        ),
                        action_prompt: format!(
                            "execute limit {lean_cmd} {half_qty:.3} {sym} @ {lean_entry_str} sl {lean_sl_str} tp {lean_tp_str} post_only"
                        ),
                        recommended: false,
                    },
                ],
                selected_key: None,
                quant_meta: Some(qmeta),
            }
        }
    }
}

fn estimate_bar_step_ms(bars: &[Bar], fallback_tf_secs: u32) -> i64 {
    if bars.len() >= 2
        && let (Some(prev), Some(last)) =
            (bars.get(bars.len().saturating_sub(2)), bars.last())
    {
        let diff = last.time_ms.saturating_sub(prev.time_ms);
        if diff > 0 {
            return diff;
        }
    }
    i64::from(fallback_tf_secs.max(60)).saturating_mul(1_000)
}

fn resolve_bar_time_signed(
    bars: &[Bar],
    offset_opt: Option<i64>,
    explicit_ms: Option<i64>,
    fallback_offset: i64,
    step_ms: i64,
) -> i64 {
    if let Some(ms) = explicit_ms {
        return ms;
    }
    let n = bars.len();
    if n == 0 {
        return 0;
    }
    let off = offset_opt.unwrap_or(fallback_offset);
    if off < 0 {
        let future_bars = off.saturating_neg();
        return bars
            .last()
            .map_or(0, |b| b.time_ms.saturating_add(step_ms.saturating_mul(future_bars)));
    }
    let ago = usize::try_from(off).unwrap_or(usize::MAX);
    let idx = n.saturating_sub(1).saturating_sub(ago);
    bars.get(idx)
        .or_else(|| bars.last())
        .map_or(0, |b| b.time_ms)
}

fn category_for_tool(name: &str) -> ToolCategory {
    match name {
        "analyze_market"
        | "get_news"
        | "get_fundamentals"
        | "get_economic_calendar"
        | "get_crypto_derivatives"
        | "web_fetch"
        | "web_search" => ToolCategory::MarketData,
        "draw_horizontal_line"
        | "draw_trendline"
        | "draw_ray"
        | "draw_fib_retracement"
        | "draw_fib_extension"
        | "draw_parallel_channel"
        | "draw_zone"
        | "draw_order_block"
        | "draw_fvg"
        | "draw_position"
        | "draw_long_position"
        | "draw_short_position"
        | "draw_annotation"
        | "draw_callout"
        | "draw_price_label"
        | "clear_drawings"
        | "list_drawings"
        | "set_chart"
        | "add_compare" => ToolCategory::Charting,
        "add_indicator" | "remove_indicator" => ToolCategory::Indicator,
        "run_pine_script" => ToolCategory::PineScript,
        "create_alert" => ToolCategory::Alert,
        "plan_route"
        | "place_order"
        | "close_position"
        | "modify_position_sl_tp"
        | "partial_close" => ToolCategory::Execution,
        "get_shadow_scorecard" | "get_calibration_summary" => ToolCategory::Compute,
        "capture_chart_snapshot" => ToolCategory::Snapshot,
        "use_skill" | "update_plan" => ToolCategory::Control,
        "compute_returns_risk"
        | "compute_beta_alpha"
        | "compute_correlation"
        | "compute_indicators_history"
        | "compute_portfolio_risk"
        | "optimize_portfolio"
        | "compute_dcf_valuation"
        | "eval_calc"
        | "compute_position_size"
        | "compute_regime_detection"
        | "compute_scenario_analysis" => ToolCategory::Compute,
        _ => ToolCategory::Compute,
    }
}

fn sanitize_snapshot_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "chart".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Alias for [`execute_tool_call`] for agent & MCP dispatch callers.
pub fn execute_agent_tool_call(
    engine: &mut GalerEngine,
    call: &AgentToolCall,
    perm: RuntimePermissionMode,
) -> ToolExecResult {
    execute_tool_call(engine, call, perm)
}

/// Executes a single structured [`AgentToolCall`] live against [`GalerEngine`], honoring
/// `RuntimePermissionMode` (`PlanOnly` blocks mutations while allowing read-only analysis,
/// snapshots, and control tools; `ApprovalRequired` & `AutoAcceptEdits` gate financial orders
/// while allowing chart analysis/drawings/indicators; `FullAccess` executes everything).
pub fn execute_tool_call(
    engine: &mut GalerEngine,
    call: &AgentToolCall,
    perm: RuntimePermissionMode,
) -> ToolExecResult {
    let started = Instant::now();
    let call_id = format!("tc-{:05}", engine.command_log.len().saturating_add(1));
    let mut res = execute_tool_call_inner(engine, call, perm);
    let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    if res.tool_call.call_id.is_empty() {
        res.tool_call.call_id = call_id;
    }
    res.tool_call.tool_name = call.tool.clone();
    res.tool_call.category = category_for_tool(&call.tool);
    res.tool_call.args_json = call.args.clone();
    res.tool_call.elapsed_ms = elapsed_ms;
    res
}

fn execute_tool_call_inner(
    engine: &mut GalerEngine,
    call: &AgentToolCall,
    perm: RuntimePermissionMode,
) -> ToolExecResult {
    let bars: Vec<Bar> = engine
        .active_series()
        .map(|s| s.iter().collect())
        .unwrap_or_default();
    let step_ms = estimate_bar_step_ms(&bars, engine.active_timeframe().seconds);
    let args = &call.args;

    match call.tool.as_str() {
        "analyze_market" => {
            let mut symbol_changed = false;
            if let Some(sym) = args.get("symbol").and_then(Value::as_str)
                && engine.dispatch("chart:setSymbol", json!({ "symbol": sym })).is_ok()
            {
                symbol_changed = true;
            }
            if let Some(tf) = args.get("timeframe").and_then(Value::as_str) {
                let _ = engine.dispatch("chart:setTimeframe", json!({ "timeframe": tf }));
            }
            let tech = compute_live_technicals(engine);
            let brief = tech.format_quant_brief();
            let rsi_val = tech
                .rsi_14
                .map_or_else(|| "n/a".to_owned(), |r| format!("{r:.1}"));
            let spread_val = tech
                .spread_bps
                .map_or_else(|| "n/a".to_owned(), |s| format!("{s:.2} bps"));
            let atr_val = tech
                .atr_14
                .map_or_else(|| "n/a".to_owned(), |a| format!("${a:.2}"));
            let bias_tone = match tech.supertrend_bullish {
                Some(true) => "positive",
                Some(false) => "negative",
                None => "neutral",
            };

            let mut tc = TurnToolCall::simple(
                format!("Analyze Market · {}", tech.sym_short),
                "tool:analyze_market",
                "completed",
                format!(
                    "{} @ {:.2} · {}",
                    tech.timeframe,
                    tech.reference_price(),
                    tech.supertrend_bias()
                ),
            );
            tc.evidence_id = Some("e1,e2".to_owned());
            tc.key_metrics = vec![
                ToolMetricBadge::new("Price", format!("${:.2}", tech.reference_price()), "neutral"),
                ToolMetricBadge::new("Bias", tech.supertrend_bias(), bias_tone),
                ToolMetricBadge::new("RSI-14", rsi_val.clone(), "neutral"),
                ToolMetricBadge::new("Spread", spread_val.clone(), "accent"),
            ];
            tc.preview = Some(ToolPreviewTable {
                columns: vec!["Metric".to_owned(), "Value".to_owned(), "Regime".to_owned()],
                rows: vec![
                    vec![
                        "Close".to_owned(),
                        format!("${:.2}", tech.close),
                        tech.ema_alignment().to_owned(),
                    ],
                    vec![
                        "RSI(14)".to_owned(),
                        rsi_val,
                        tech.rsi_regime().to_owned(),
                    ],
                    vec![
                        "ATR(14)".to_owned(),
                        atr_val,
                        format!("{} bars", tech.bar_count),
                    ],
                    vec![
                        "NBBO Spread".to_owned(),
                        spread_val,
                        format!("{} venues", tech.venue_count),
                    ],
                ],
                right_align_cols: vec![1],
                more_rows: None,
            });
            tc.output_json = json!({
                "symbol": tech.sym,
                "timeframe": tech.timeframe,
                "close": tech.close,
                "ema20": tech.ema_20,
                "ema50": tech.ema_50,
                "rsi14": tech.rsi_14,
                "atr14": tech.atr_14,
                "supertrend": tech.supertrend_bias(),
                "spreadBps": tech.spread_bps,
                "venues": tech.venues,
            });

            ToolExecResult {
                tool_call: tc,
                summary: brief,
                pending_approval: None,
                symbol_changed,
                drawings_mutated: false,
            }
        }
        "draw_horizontal_line" => {
            let price = args
                .get("price")
                .and_then(Value::as_f64)
                .or_else(|| bars.last().map(|b| b.close))
                .unwrap_or(0.0);
            let label = args
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("Key Level")
                .to_owned();
            let color = args
                .get("colorHex")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| {
                    let lo = label.to_lowercase();
                    if lo.contains("res") || lo.contains("supply") || lo.contains("stop") {
                        0x00F9_5F6B
                    } else if lo.contains("sup") || lo.contains("demand") || lo.contains("target") {
                        0x0022_AB94
                    } else {
                        0x0038_C0FD
                    }
                });
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Draw Horizontal Line", "chart:addDrawing", &format!("{label} @ {price:.2}"));
            }
            let t = resolve_bar_time_signed(
                &bars,
                args.get("barOffset").and_then(Value::as_i64),
                args.get("timeMs").and_then(Value::as_i64),
                0,
                step_ms,
            );
            let res = engine.dispatch(
                "chart:addDrawing",
                json!({
                    "type": "hline",
                    "points": [{ "time_ms": t, "price": price }],
                    "label": label,
                    "colorHex": color,
                }),
            );
            let badges = vec![
                ToolMetricBadge::new("Level", format!("${price:.2}"), "accent"),
                ToolMetricBadge::new("Label", label.clone(), "neutral"),
            ];
            drawing_exec_result(
                "Draw Horizontal Line",
                "chart:addDrawing",
                &format!("{label} @ {price:.2}"),
                res,
                badges,
            )
        }
        "draw_trendline" | "draw_ray" | "draw_parallel_channel" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Draw Trendline", "chart:addDrawing", "Plan-only mode");
            }
            let default_kind = match call.tool.as_str() {
                "draw_ray" => "ray",
                "draw_parallel_channel" => "channel",
                _ => "trendline",
            };
            let kind_raw = args
                .get("kind")
                .and_then(Value::as_str)
                .filter(|k| {
                    matches!(
                        *k,
                        "trendline" | "ray" | "extended-line" | "parallel-channel" | "channel" | "arrow"
                    )
                })
                .unwrap_or(default_kind);
            let engine_kind = if kind_raw == "parallel-channel" {
                "channel"
            } else {
                kind_raw
            };
            let t0 = resolve_bar_time_signed(
                &bars,
                args.get("fromBarOffset").and_then(Value::as_i64),
                args.get("fromTimeMs").and_then(Value::as_i64),
                32,
                step_ms,
            );
            let t1 = resolve_bar_time_signed(
                &bars,
                args.get("toBarOffset").and_then(Value::as_i64),
                args.get("toTimeMs").and_then(Value::as_i64),
                2,
                step_ms,
            );
            let p0 = args
                .get("fromPrice")
                .and_then(Value::as_f64)
                .or_else(|| bars.last().map(|b| b.close))
                .unwrap_or(0.0);
            let p1 = args.get("toPrice").and_then(Value::as_f64).unwrap_or(p0);
            let label = args
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(match engine_kind {
                    "ray" => "Ray",
                    "channel" => "Parallel Channel",
                    _ => "Trendline",
                })
                .to_owned();
            let color = args
                .get("colorHex")
                .and_then(Value::as_u64)
                .unwrap_or(0x0038_C0FD);
            let mut points = vec![
                json!({ "time_ms": t0, "price": p0 }),
                json!({ "time_ms": t1, "price": p1 }),
            ];
            if engine_kind == "channel"
                && let Some(p2) = args
                    .get("channelPrice")
                    .or_else(|| args.get("offsetPrice"))
                    .or_else(|| args.get("thirdPrice"))
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0)
            {
                points.push(json!({ "time_ms": t0, "price": p2 }));
            }
            let res = engine.dispatch(
                "chart:addDrawing",
                json!({
                    "type": engine_kind,
                    "points": points,
                    "label": label,
                    "colorHex": color,
                }),
            );
            let badges = vec![
                ToolMetricBadge::new("Kind", engine_kind, "accent"),
                ToolMetricBadge::new("Span", format!("${p0:.2} -> ${p1:.2}"), "neutral"),
            ];
            drawing_exec_result(
                &format!("Draw {engine_kind}"),
                "chart:addDrawing",
                &format!("{label} ({p0:.2} -> {p1:.2})"),
                res,
                badges,
            )
        }
        "draw_fib_retracement" | "draw_fib_extension" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Draw Fibonacci", "chart:addDrawing", "Plan-only mode");
            }
            let ext = call.tool == "draw_fib_extension"
                || args
                    .get("extension")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let kind = if ext {
                "fib-extension"
            } else {
                "fib-retracement"
            };
            let t0 = resolve_bar_time_signed(
                &bars,
                args.get("fromBarOffset").and_then(Value::as_i64),
                args.get("fromTimeMs").and_then(Value::as_i64),
                45,
                step_ms,
            );
            let t1 = resolve_bar_time_signed(
                &bars,
                args.get("toBarOffset").and_then(Value::as_i64),
                args.get("toTimeMs").and_then(Value::as_i64),
                2,
                step_ms,
            );
            let p0 = args.get("fromPrice").and_then(Value::as_f64).unwrap_or(0.0);
            let p1 = args.get("toPrice").and_then(Value::as_f64).unwrap_or(p0);
            let label = args
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(if ext {
                    "Fib Extension"
                } else {
                    "Fib Retracement"
                })
                .to_owned();
            let color = args
                .get("colorHex")
                .and_then(Value::as_u64)
                .unwrap_or(0x00F5_9E0B);
            let res = engine.dispatch(
                "chart:addDrawing",
                json!({
                    "type": kind,
                    "points": [
                        { "time_ms": t0, "price": p0 },
                        { "time_ms": t1, "price": p1 }
                    ],
                    "label": label,
                    "colorHex": color,
                }),
            );
            let badges = vec![
                ToolMetricBadge::new("Type", kind, "accent"),
                ToolMetricBadge::new("Leg", format!("${p0:.2} -> ${p1:.2}"), "neutral"),
            ];
            drawing_exec_result(
                "Draw Fibonacci",
                "chart:addDrawing",
                &format!("{label} ({p0:.2} -> {p1:.2})"),
                res,
                badges,
            )
        }
        "draw_zone" | "draw_order_block" | "draw_fvg" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Draw Zone", "chart:addDrawing", "Plan-only mode");
            }
            let default_kind = match call.tool.as_str() {
                "draw_order_block" => "order-block",
                "draw_fvg" => "fvg",
                _ => "rect",
            };
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .filter(|k| matches!(*k, "rect" | "fvg" | "order-block"))
                .unwrap_or(default_kind);
            let t0 = resolve_bar_time_signed(
                &bars,
                args.get("fromBarOffset").and_then(Value::as_i64),
                args.get("fromTimeMs").and_then(Value::as_i64),
                24,
                step_ms,
            );
            let t1 = resolve_bar_time_signed(
                &bars,
                args.get("toBarOffset").and_then(Value::as_i64),
                args.get("toTimeMs").and_then(Value::as_i64),
                0,
                step_ms,
            );
            let raw_hi = args
                .get("high")
                .or_else(|| args.get("topPrice"))
                .or_else(|| args.get("fromPrice"))
                .and_then(Value::as_f64)
                .or_else(|| bars.last().map(|b| b.high))
                .unwrap_or(0.0);
            let raw_lo = args
                .get("low")
                .or_else(|| args.get("bottomPrice"))
                .or_else(|| args.get("toPrice"))
                .and_then(Value::as_f64)
                .unwrap_or(raw_hi);
            let hi = raw_hi.max(raw_lo);
            let lo = raw_hi.min(raw_lo);
            let label = args
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(match kind {
                    "order-block" => "Order Block",
                    "fvg" => "Fair Value Gap",
                    _ => "Key Zone",
                })
                .to_owned();
            let color = args
                .get("colorHex")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| {
                    let lbl_lo = label.to_lowercase();
                    if lbl_lo.contains("bear") || lbl_lo.contains("supply") {
                        0x00F9_5F6B
                    } else {
                        0x0022_AB94
                    }
                });
            let res = engine.dispatch(
                "chart:addDrawing",
                json!({
                    "type": kind,
                    "points": [
                        { "time_ms": t0, "price": hi },
                        { "time_ms": t1, "price": lo }
                    ],
                    "label": label,
                    "colorHex": color,
                }),
            );
            let badges = vec![
                ToolMetricBadge::new("Zone", kind, "accent"),
                ToolMetricBadge::new("Bounds", format!("${lo:.2}..${hi:.2}"), "neutral"),
            ];
            drawing_exec_result(
                &format!("Draw Zone ({kind})"),
                "chart:addDrawing",
                &format!("{label} [{lo:.2}..{hi:.2}]"),
                res,
                badges,
            )
        }
        "draw_position" | "draw_long_position" | "draw_short_position" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Draw Trade Position", "chart:addDrawing", "Plan-only mode");
            }
            let is_dedicated_side = matches!(
                call.tool.as_str(),
                "draw_long_position" | "draw_short_position"
            );
            let is_long = match call.tool.as_str() {
                "draw_long_position" => true,
                "draw_short_position" => false,
                _ => {
                    let dir = args
                        .get("direction")
                        .and_then(Value::as_str)
                        .unwrap_or("long");
                    !dir.eq_ignore_ascii_case("short")
                }
            };
            let kind = if is_long {
                "long-position"
            } else {
                "short-position"
            };
            let default_entry_off = if is_dedicated_side { 0 } else { 14 };
            let default_end_off = if is_dedicated_side { -12 } else { 0 };
            let t0 = resolve_bar_time_signed(
                &bars,
                args.get("entryBarOffset")
                    .or_else(|| args.get("fromBarOffset"))
                    .and_then(Value::as_i64),
                args.get("entryTimeMs")
                    .or_else(|| args.get("fromTimeMs"))
                    .and_then(Value::as_i64),
                default_entry_off,
                step_ms,
            );
            let t1 = resolve_bar_time_signed(
                &bars,
                args.get("endBarOffset")
                    .or_else(|| args.get("toBarOffset"))
                    .and_then(Value::as_i64),
                args.get("endTimeMs")
                    .or_else(|| args.get("toTimeMs"))
                    .and_then(Value::as_i64),
                default_end_off,
                step_ms,
            );
            let entry = args
                .get("entryPrice")
                .or_else(|| args.get("entry"))
                .and_then(Value::as_f64)
                .or_else(|| bars.last().map(|b| b.close))
                .unwrap_or(0.0);
            let target = args
                .get("targetPrice")
                .or_else(|| args.get("takeProfit"))
                .or_else(|| args.get("tp"))
                .and_then(Value::as_f64)
                .unwrap_or(if is_long { entry * 1.02 } else { entry * 0.98 });
            let stop_opt = args
                .get("stopPrice")
                .or_else(|| args.get("stopLoss"))
                .or_else(|| args.get("sl"))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0);
            let label = args
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(if is_long { "Long Setup" } else { "Short Setup" })
                .to_owned();
            let color = args
                .get("colorHex")
                .and_then(Value::as_u64)
                .unwrap_or(if is_long { 0x0022_AB94 } else { 0x00F9_5F6B });
            let mut points = vec![
                json!({ "time_ms": t0, "price": entry }),
                json!({ "time_ms": t1, "price": target }),
            ];
            if let Some(sp) = stop_opt {
                points.push(json!({ "time_ms": t1, "price": sp }));
            }
            let res = engine.dispatch(
                "chart:addDrawing",
                json!({
                    "type": kind,
                    "points": points,
                    "label": label,
                    "colorHex": color,
                }),
            );
            // Keep legacy extra SL hline ONLY for `draw_position`; dedicated 3-point
            // `draw_long_position`/`draw_short_position` natively paints Entry/TP/SL in one box.
            if !is_dedicated_side
                && let Some(sp) = stop_opt
            {
                let _ = engine.dispatch(
                    "chart:addDrawing",
                    json!({
                        "type": "hline",
                        "points": [{ "time_ms": t0, "price": sp }],
                        "label": format!("{label} SL"),
                        "colorHex": 0x00F9_5F6B,
                    }),
                );
            }
            let mut badges = vec![
                ToolMetricBadge::new(
                    "Side",
                    if is_long { "LONG" } else { "SHORT" },
                    if is_long { "positive" } else { "negative" },
                ),
                ToolMetricBadge::new("Entry", format!("${entry:.2}"), "neutral"),
                ToolMetricBadge::new("TP", format!("${target:.2}"), "positive"),
            ];
            if let Some(sp) = stop_opt {
                let risk = (entry - sp).abs();
                let reward = (target - entry).abs();
                let rr = if risk > 1e-9 { reward / risk } else { 0.0 };
                badges.push(ToolMetricBadge::new("SL", format!("${sp:.2}"), "negative"));
                badges.push(ToolMetricBadge::new("R:R", format!("{rr:.2}R"), "accent"));
            }
            let detail = match stop_opt {
                Some(sp) => format!("{label} · Entry {entry:.2} / TP {target:.2} / SL {sp:.2}"),
                None => format!("{label} · Entry {entry:.2} / TP {target:.2}"),
            };
            drawing_exec_result("Draw Risk/Reward Setup", "chart:addDrawing", &detail, res, badges)
        }
        "draw_annotation" | "draw_callout" | "draw_price_label" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Draw Annotation", "chart:addDrawing", "Plan-only mode");
            }
            let default_kind = match call.tool.as_str() {
                "draw_price_label" => "price-label",
                _ => "callout",
            };
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .filter(|k| {
                    matches!(
                        *k,
                        "text" | "callout" | "price-label" | "flag" | "vline" | "anchored-vwap"
                    )
                })
                .unwrap_or(default_kind);
            let t = resolve_bar_time_signed(
                &bars,
                args.get("barOffset")
                    .or_else(|| args.get("fromBarOffset"))
                    .and_then(Value::as_i64),
                args.get("timeMs")
                    .or_else(|| args.get("fromTimeMs"))
                    .and_then(Value::as_i64),
                2,
                step_ms,
            );
            let price = args
                .get("price")
                .or_else(|| args.get("fromPrice"))
                .and_then(Value::as_f64)
                .or_else(|| bars.last().map(|b| b.close))
                .unwrap_or(0.0);
            let label = args
                .get("label")
                .or_else(|| args.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("Note")
                .to_owned();
            let color = args
                .get("colorHex")
                .and_then(Value::as_u64)
                .unwrap_or(0x00B6_D2F9);
            let mut points = vec![json!({ "time_ms": t, "price": price })];
            if kind == "callout"
                && (args.get("toPrice").is_some()
                    || args.get("toBarOffset").is_some()
                    || args.get("toTimeMs").is_some())
            {
                let t2 = resolve_bar_time_signed(
                    &bars,
                    args.get("toBarOffset").and_then(Value::as_i64),
                    args.get("toTimeMs").and_then(Value::as_i64),
                    -4,
                    step_ms,
                );
                let p2 = args.get("toPrice").and_then(Value::as_f64).unwrap_or(price);
                points.push(json!({ "time_ms": t2, "price": p2 }));
            }
            let res = engine.dispatch(
                "chart:addDrawing",
                json!({
                    "type": kind,
                    "points": points,
                    "label": label,
                    "colorHex": color,
                }),
            );
            let badges = vec![
                ToolMetricBadge::new("Kind", kind, "accent"),
                ToolMetricBadge::new("Price", format!("${price:.2}"), "neutral"),
            ];
            drawing_exec_result(
                &format!("Annotate ({kind})"),
                "chart:addDrawing",
                &format!("'{label}' @ {price:.2}"),
                res,
                badges,
            )
        }
        "clear_drawings" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Clear Drawings", "chart:removeDrawing", "Plan-only mode");
            }
            if let Some(id) = args.get("id").and_then(Value::as_str) {
                let res = engine.dispatch("chart:removeDrawing", json!({ "id": id }));
                let ok = res.is_ok();
                let mut tc = TurnToolCall::simple(
                    format!("Remove Drawing {id}"),
                    "chart:removeDrawing",
                    if ok { "completed" } else { "failed" },
                    format!("Removed {id}"),
                );
                tc.key_metrics = vec![ToolMetricBadge::new("ID", id, "neutral")];
                tc.output_json = json!({ "removedId": id, "ok": ok });
                if let Err(e) = res {
                    tc.error = Some(e.to_string());
                }
                return ToolExecResult {
                    tool_call: tc,
                    summary: format!("Removed drawing `{id}`."),
                    pending_approval: None,
                    symbol_changed: false,
                    drawings_mutated: ok,
                };
            }
            let ids: Vec<String> = engine
                .active_symbol()
                .map(|sym| {
                    engine
                        .drawings
                        .for_instrument(&sym)
                        .into_iter()
                        .map(|d| d.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            let count = ids.len();
            for id in ids {
                let _ = engine.dispatch("chart:removeDrawing", json!({ "id": id }));
            }
            let mut tc = TurnToolCall::simple(
                "Clear Chart Drawings",
                "chart:removeDrawing",
                "completed",
                format!("Cleared {count} drawing(s)"),
            );
            tc.key_metrics = vec![ToolMetricBadge::new("Cleared", format!("{count}"), "neutral")];
            tc.output_json = json!({ "cleared": count });
            ToolExecResult {
                tool_call: tc,
                summary: format!("Cleared {count} drawing(s) on active chart."),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: count > 0,
            }
        }
        "list_drawings" => {
            let mut rows = Vec::new();
            let items: Vec<String> = engine
                .active_symbol()
                .map(|sym| {
                    engine
                        .drawings
                        .for_instrument(&sym)
                        .into_iter()
                        .map(|d| {
                            let px = d.points.first().map_or(0.0, |p| p.price);
                            let lbl = d.label.as_deref().unwrap_or("-");
                            rows.push(vec![
                                d.id.clone(),
                                format!("{:?}", d.kind),
                                format!("${px:.2}"),
                                lbl.to_owned(),
                            ]);
                            format!(
                                "{} ({:?} @ {:.2}{})",
                                d.id,
                                d.kind,
                                px,
                                d.label
                                    .as_deref()
                                    .map_or_else(String::new, |l| format!(", '{l}'"))
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let summary = if items.is_empty() {
                "No drawings currently on active chart.".to_owned()
            } else {
                format!("Active chart drawings ({}): {}", items.len(), items.join("; "))
            };
            let mut tc = TurnToolCall::simple(
                "List Chart Drawings",
                "tool:list_drawings",
                "completed",
                format!("{} drawing(s)", items.len()),
            );
            tc.key_metrics = vec![ToolMetricBadge::new("Count", format!("{}", items.len()), "neutral")];
            tc.output_json = json!({ "count": items.len(), "drawings": items });
            if !rows.is_empty() {
                let total = rows.len();
                let more = total.saturating_sub(12);
                rows.truncate(12);
                tc.preview = Some(ToolPreviewTable {
                    columns: vec![
                        "ID".to_owned(),
                        "Kind".to_owned(),
                        "Price".to_owned(),
                        "Label".to_owned(),
                    ],
                    rows,
                    right_align_cols: vec![2],
                    more_rows: (more > 0).then_some(more),
                });
            }
            ToolExecResult {
                tool_call: tc,
                summary,
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
        "set_chart" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Update Chart", "chart:setSymbol", "Plan-only mode");
            }
            let target_sym_pre = args
                .get("symbol")
                .and_then(Value::as_str)
                .and_then(|s| resolve_instrument_id(engine, s).ok())
                .or_else(|| engine.active_symbol());
            let target_tf_pre = args
                .get("timeframe")
                .and_then(Value::as_str)
                .and_then(|t| Timeframe::parse(t).ok())
                .unwrap_or_else(|| engine.active_timeframe());
            let had_live_series = target_sym_pre
                .as_ref()
                .is_some_and(|s| engine.has_live_series(s, target_tf_pre));
            let mut changes = Vec::new();
            let mut badges = Vec::new();
            let mut symbol_changed = false;
            if let Some(sym) = args.get("symbol").and_then(Value::as_str)
                && engine.dispatch("chart:setSymbol", json!({ "symbol": sym })).is_ok()
            {
                changes.push(format!("symbol={sym}"));
                badges.push(ToolMetricBadge::new("Symbol", sym, "accent"));
                symbol_changed = true;
            }
            if let Some(tf) = args.get("timeframe").and_then(Value::as_str)
                && engine
                    .dispatch("chart:setTimeframe", json!({ "timeframe": tf }))
                    .is_ok()
            {
                changes.push(format!("tf={tf}"));
                badges.push(ToolMetricBadge::new("TF", tf, "neutral"));
                symbol_changed = true;
            }
            if let Some(st) = args.get("style").and_then(Value::as_str)
                && engine
                    .dispatch("chart:setPriceStyle", json!({ "style": st }))
                    .is_ok()
            {
                changes.push(format!("style={st}"));
                badges.push(ToolMetricBadge::new("Style", st, "neutral"));
            }
            if let Some(lay) = args.get("layout").and_then(Value::as_str)
                && engine
                    .dispatch("chart:setLayout", json!({ "layout": lay }))
                    .is_ok()
            {
                changes.push(format!("layout={lay}"));
                badges.push(ToolMetricBadge::new("Layout", lay, "neutral"));
            }
            if let Some(rng) = args.get("range").and_then(Value::as_str)
                && engine
                    .dispatch("chart:setRange", json!({ "range": rng }))
                    .is_ok()
            {
                changes.push(format!("range={rng}"));
                badges.push(ToolMetricBadge::new("Range", rng, "neutral"));
            }
            let needs_live_sync = symbol_changed && !had_live_series;
            let is_synthetic = !had_live_series
                || !engine.is_feed_live()
                || is_offline_feed_source(&engine.live_feed_source);
            if needs_live_sync {
                badges.push(ToolMetricBadge::new("Feed", "Synthetic PRNG", "warn"));
            }
            let detail = if changes.is_empty() {
                "No changes applied".to_owned()
            } else if needs_live_sync {
                format!("{} · synthetic PRNG fallback pending live sync", changes.join(" · "))
            } else {
                changes.join(" · ")
            };
            let mut tc = TurnToolCall::simple(
                "Update Chart View",
                "chart:setSymbol",
                "completed",
                detail.clone(),
            );
            tc.key_metrics = badges;
            tc.output_json = json!({
                "changes": changes,
                "symbolChanged": symbol_changed,
                "isSynthetic": is_synthetic,
                "needsLiveSync": needs_live_sync,
                "dataSource": if is_synthetic { "synthetic_prng" } else { "live_cached" },
            });
            ToolExecResult {
                tool_call: tc,
                summary: format!("Updated chart: {detail}."),
                pending_approval: None,
                symbol_changed,
                drawings_mutated: false,
            }
        }
        "add_indicator" => {
            let raw_slug = args.get("slug").and_then(Value::as_str).unwrap_or("rsi-14");
            let slug = normalize_indicator_slug(raw_slug);
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Add Indicator", "chart:addLibraryIndicator", &slug);
            }
            match engine.dispatch("chart:addLibraryIndicator", json!({ "slug": slug })) {
                Ok(v) => {
                    let mut tc = TurnToolCall::simple(
                        format!("Add Indicator · {slug}"),
                        "chart:addLibraryIndicator",
                        "completed",
                        format!("Attached `{slug}`"),
                    );
                    tc.key_metrics = vec![
                        ToolMetricBadge::new("Indicator", slug.clone(), "accent"),
                        ToolMetricBadge::new("Action", "Attached", "positive"),
                    ];
                    tc.output_json = v;
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Attached indicator `{slug}` to active chart."),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                Err(e) => {
                    let es = e.to_string();
                    let mut tc = TurnToolCall::simple(
                        format!("Add Indicator · {slug}"),
                        "chart:addLibraryIndicator",
                        "failed",
                        es.clone(),
                    );
                    tc.key_metrics = vec![ToolMetricBadge::new("Indicator", slug.clone(), "negative")];
                    tc.error = Some(es.clone());
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Could not attach indicator `{slug}`: {es}"),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
            }
        }
        "remove_indicator" => {
            let slug = args.get("slug").and_then(Value::as_str).unwrap_or("");
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Remove Indicator", "chart:removeIndicator", slug);
            }
            let res = engine.dispatch("chart:removeIndicator", json!({ "slug": slug }));
            let ok = res.is_ok();
            let mut tc = TurnToolCall::simple(
                format!("Remove Indicator · {slug}"),
                "chart:removeIndicator",
                if ok { "completed" } else { "failed" },
                format!("Detached `{slug}`"),
            );
            tc.key_metrics = vec![ToolMetricBadge::new("Indicator", slug, "neutral")];
            match res {
                Ok(v) => tc.output_json = v,
                Err(e) => tc.error = Some(e.to_string()),
            }
            ToolExecResult {
                tool_call: tc,
                summary: format!("Detached indicator `{slug}`."),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
        "add_compare" => {
            let sym = args
                .get("symbol")
                .and_then(Value::as_str)
                .unwrap_or("BINANCE:ETHUSDT");
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("same-percent");
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Add Compare Overlay", "chart:addCompare", sym);
            }
            match engine.dispatch("chart:addCompare", json!({ "symbol": sym, "mode": mode })) {
                Ok(v) => {
                    let mut tc = TurnToolCall::simple(
                        format!("Overlay Compare · {sym}"),
                        "chart:addCompare",
                        "completed",
                        format!("{sym} ({mode})"),
                    );
                    tc.key_metrics = vec![
                        ToolMetricBadge::new("Compare", sym, "accent"),
                        ToolMetricBadge::new("Scale", mode, "neutral"),
                    ];
                    tc.output_json = v;
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Added comparison overlay `{sym}` ({mode})."),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                Err(e) => {
                    let es = e.to_string();
                    let mut tc = TurnToolCall::simple(
                        format!("Overlay Compare · {sym}"),
                        "chart:addCompare",
                        "failed",
                        es.clone(),
                    );
                    tc.error = Some(es.clone());
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Compare overlay failed: {es}"),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
            }
        }
        "run_pine_script" => {
            let src = args
                .get("source")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(code) = src
                && perm != RuntimePermissionMode::PlanOnly
            {
                let _ = engine.dispatch("pine:updateScript", json!({ "source": code }));
            }
            let payload = match src {
                Some(code) => json!({ "usePine": true, "source": code }),
                None => json!({ "usePine": true }),
            };
            match engine.dispatch("quant:backtest", payload) {
                Ok(v) => {
                    let title = v
                        .get("script_title")
                        .and_then(Value::as_str)
                        .unwrap_or("Pine v6 Strategy")
                        .to_owned();
                    let trades = v
                        .get("summary")
                        .and_then(|s| s.get("total_trades"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let pnl = v
                        .get("summary")
                        .and_then(|s| s.get("net_profit"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let win = v
                        .get("metrics")
                        .and_then(|m| m.get("win_rate_pct"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let sharpe = v
                        .get("metrics")
                        .and_then(|m| m.get("sharpe_ratio"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let plots = v
                        .get("plots")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    let mut tc = TurnToolCall::simple(
                        format!("Run Pine v6 · {title}"),
                        "quant:backtest",
                        "completed",
                        format!("{trades} trades · Win {win:.1}% · Sharpe {sharpe:.2} · {plots} plot(s)"),
                    );
                    tc.key_metrics = vec![
                        ToolMetricBadge::new("Trades", format!("{trades}"), "neutral"),
                        ToolMetricBadge::new("Win %", format!("{win:.1}%"), "neutral"),
                        ToolMetricBadge::new(
                            "Net PnL",
                            format!("${pnl:+.2}"),
                            if pnl >= 0.0 { "positive" } else { "negative" },
                        ),
                        ToolMetricBadge::new("Sharpe", format!("{sharpe:.2}"), "accent"),
                    ];
                    tc.preview = Some(ToolPreviewTable {
                        columns: vec!["KPI".to_owned(), "Value".to_owned()],
                        rows: vec![
                            vec!["Strategy".to_owned(), title.to_owned()],
                            vec!["Trades".to_owned(), format!("{trades}")],
                            vec!["Win Rate".to_owned(), format!("{win:.1}%")],
                            vec!["Net PnL".to_owned(), format!("${pnl:+.2}")],
                            vec!["Sharpe".to_owned(), format!("{sharpe:.2}")],
                            vec!["Chart Plots".to_owned(), format!("{plots}")],
                        ],
                        right_align_cols: vec![1],
                        more_rows: None,
                    });
                    tc.output_json = v;
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!(
                            "Compiled & backtested `{title}`: PnL ${pnl:+.2} · {trades} trades ({win:.1}% win) · Sharpe {sharpe:.2} · {plots} chart plot(s)."
                        ),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                Err(e) => {
                    let es = e.to_string();
                    let mut tc = TurnToolCall::simple(
                        "Run Pine v6 Strategy",
                        "quant:backtest",
                        "failed",
                        es.clone(),
                    );
                    tc.error = Some(es.clone());
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Pine v6 compile/run error: {es}"),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
            }
        }
        "create_alert" => {
            if perm == RuntimePermissionMode::PlanOnly {
                return plan_only_blocked("Create Alert", "alerts:create", "Plan-only mode");
            }
            let price = args
                .get("price")
                .and_then(Value::as_f64)
                .or_else(|| bars.last().map(|b| b.close * 1.005))
                .unwrap_or(0.0);
            let cond = args
                .get("condition")
                .and_then(Value::as_str)
                .unwrap_or("crosses-up");
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("AI Level Alert");
            match engine.dispatch(
                "alerts:create",
                json!({ "price": price, "condition": cond, "title": title }),
            ) {
                Ok(v) => {
                    let id = v.get("id").and_then(Value::as_str).unwrap_or("alr").to_owned();
                    let mut tc = TurnToolCall::simple(
                        format!("Create Alert · {title}"),
                        "alerts:create",
                        "completed",
                        format!("{id} ({cond} @ {price:.2})"),
                    );
                    tc.key_metrics = vec![
                        ToolMetricBadge::new("Alert", id.clone(), "accent"),
                        ToolMetricBadge::new("Trigger", format!("{cond} ${price:.2}"), "neutral"),
                    ];
                    tc.output_json = v;
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Created live alert `{id}`: {title} ({cond} @ {price:.2})."),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                Err(e) => {
                    let es = e.to_string();
                    let mut tc = TurnToolCall::simple(
                        "Create Alert",
                        "alerts:create",
                        "failed",
                        es.clone(),
                    );
                    tc.error = Some(es.clone());
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Alert creation failed: {es}"),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
            }
        }
        "plan_route" => {
            let side = args.get("side").and_then(Value::as_str).unwrap_or("buy");
            let qty = args.get("quantity").and_then(Value::as_f64).unwrap_or(0.5);
            let mut payload = json!({ "side": side, "quantity": qty });
            if let Some(sym) = args.get("symbol").and_then(Value::as_str)
                && let Some(obj) = payload.as_object_mut()
            {
                obj.insert("symbol".to_owned(), json!(sym));
            }
            match engine.dispatch("router:plan", payload) {
                Ok(v) => {
                    let vwap_px = v.get("vwap_price").and_then(Value::as_f64).unwrap_or(0.0);
                    let slip = v
                        .get("estimated_slippage_bps")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let legs_arr = v.get("legs").and_then(Value::as_array);
                    let legs = legs_arr.map_or(0, Vec::len);
                    let mut tc = TurnToolCall::simple(
                        format!("Plan Smart Route · {} {qty:.2}", side.to_uppercase()),
                        "router:plan",
                        "completed",
                        format!("{legs} venues · VWAP {vwap_px:.2} · {slip:.2} bps"),
                    );
                    tc.evidence_id = Some("e3".to_owned());
                    tc.key_metrics = vec![
                        ToolMetricBadge::new("Order", format!("{} {qty:.2}", side.to_uppercase()), "accent"),
                        ToolMetricBadge::new("VWAP", format!("${vwap_px:.2}"), "neutral"),
                        ToolMetricBadge::new("Slip", format!("{slip:.2} bps"), "neutral"),
                        ToolMetricBadge::new("Venues", format!("{legs}"), "neutral"),
                    ];
                    if let Some(arr) = legs_arr
                        && !arr.is_empty()
                    {
                        let rows: Vec<Vec<String>> = arr
                            .iter()
                            .take(8)
                            .map(|leg| {
                                let venue = leg.get("venue").and_then(Value::as_str).unwrap_or("?");
                                let lqty = leg.get("quantity").and_then(Value::as_f64).unwrap_or(0.0);
                                let lpx = leg
                                    .get("average_price")
                                    .or_else(|| leg.get("price"))
                                    .and_then(Value::as_f64)
                                    .unwrap_or(vwap_px);
                                let pct = if qty > 0.0 { (lqty / qty) * 100.0 } else { 0.0 };
                                vec![
                                    venue.to_owned(),
                                    format!("{lqty:.4}"),
                                    format!("${lpx:.2}"),
                                    format!("{pct:.1}%"),
                                ]
                            })
                            .collect();
                        tc.preview = Some(ToolPreviewTable {
                            columns: vec![
                                "Venue".to_owned(),
                                "Qty".to_owned(),
                                "Est. Px".to_owned(),
                                "Share".to_owned(),
                            ],
                            rows,
                            right_align_cols: vec![1, 2, 3],
                            more_rows: None,
                        });
                    }
                    tc.output_json = v;
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!(
                            "Planned {legs}-venue {} route for {qty:.2} @ VWAP ${vwap_px:.2} ({slip:.2} bps est. slippage).",
                            side.to_uppercase()
                        ),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                Err(e) => {
                    let es = e.to_string();
                    let mut tc = TurnToolCall::simple(
                        "Plan Smart Route",
                        "router:plan",
                        "failed",
                        es.clone(),
                    );
                    tc.error = Some(es.clone());
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Smart route plan error: {es}"),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
            }
        }
        "place_order" => {
            let side = args.get("side").and_then(Value::as_str).unwrap_or("buy");
            let qty = args.get("quantity").and_then(Value::as_f64).unwrap_or(0.5);
            let order_type = args
                .get("orderType")
                .or_else(|| args.get("order_type"))
                .and_then(Value::as_str)
                .unwrap_or("market");
            let mut payload = json!({
                "side": side,
                "quantity": qty,
                "orderType": order_type,
            });
            if let Some(obj) = payload.as_object_mut() {
                if let Some(sym) = args.get("symbol").and_then(Value::as_str) {
                    obj.insert("symbol".to_owned(), json!(sym));
                }
                if let Some(lp) = args
                    .get("limitPrice")
                    .or_else(|| args.get("limit_price"))
                    .and_then(Value::as_f64)
                {
                    obj.insert("limitPrice".to_owned(), json!(lp));
                }
                if let Some(sp) = args
                    .get("stopPrice")
                    .or_else(|| args.get("stop_price"))
                    .and_then(Value::as_f64)
                {
                    obj.insert("stopPrice".to_owned(), json!(sp));
                }
                if let Some(tb) = args
                    .get("trailingOffsetBps")
                    .or_else(|| args.get("trailing_offset_bps"))
                    .and_then(Value::as_f64)
                {
                    obj.insert("trailingOffsetBps".to_owned(), json!(tb));
                }
                if let Some(po) = args
                    .get("postOnly")
                    .or_else(|| args.get("post_only"))
                    .and_then(Value::as_bool)
                {
                    obj.insert("postOnly".to_owned(), json!(po));
                }
                if let Some(ro) = args
                    .get("reduceOnly")
                    .or_else(|| args.get("reduce_only"))
                    .and_then(Value::as_bool)
                {
                    obj.insert("reduceOnly".to_owned(), json!(ro));
                }
                if let Some(tif) = args
                    .get("timeInForce")
                    .or_else(|| args.get("time_in_force"))
                    .and_then(Value::as_str)
                {
                    obj.insert("timeInForce".to_owned(), json!(tif));
                }
                if let Some(sl) = args
                    .get("stopLoss")
                    .or_else(|| args.get("stop_loss"))
                    .and_then(Value::as_f64)
                {
                    obj.insert("stopLoss".to_owned(), json!(sl));
                }
                if let Some(tp) = args
                    .get("takeProfit")
                    .or_else(|| args.get("take_profit"))
                    .and_then(Value::as_f64)
                {
                    obj.insert("takeProfit".to_owned(), json!(tp));
                }
            }
            let sym_lbl = engine
                .active_symbol()
                .map_or_else(|| "ACTIVE".to_owned(), |s| s.symbol_part().to_owned());
            let summary_txt = format!(
                "{} {} {qty:.2} {sym_lbl}",
                order_type.to_uppercase(),
                side.to_uppercase()
            );
            let order_badges = vec![
                ToolMetricBadge::new("Side", side.to_uppercase(), if side == "buy" { "positive" } else { "negative" }),
                ToolMetricBadge::new("Qty", format!("{qty:.2} {sym_lbl}"), "neutral"),
                ToolMetricBadge::new("Type", order_type.to_uppercase(), "accent"),
            ];
            match perm {
                RuntimePermissionMode::PlanOnly => {
                    plan_only_blocked("Place Paper Order", "router:executePaper", &summary_txt)
                }
                RuntimePermissionMode::ApprovalRequired | RuntimePermissionMode::AutoAcceptEdits => {
                    let mut tc = TurnToolCall::simple(
                        format!("Approval Needed · {summary_txt}"),
                        "router:executePaper",
                        "awaiting_approval",
                        summary_txt.clone(),
                    );
                    tc.key_metrics = order_badges;
                    tc.output_json = payload.clone();
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Prepared {summary_txt} — paused for your Approve / Decline."),
                        pending_approval: Some(PendingApproval {
                            request_id: format!("appr-order-{}", engine.command_log.len()),
                            title: format!("Approve {summary_txt}"),
                            tool_name: "place_order".to_owned(),
                            command_id: "router:executePaper".to_owned(),
                            payload,
                            summary: summary_txt,
                            risk_warning: Some("Paper execution simulator (zero live funds).".to_owned()),
                        }),
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                RuntimePermissionMode::FullAccess => {
                    match engine.dispatch("router:executePaper", payload) {
                        Ok(v) => {
                            let id = v
                                .get("receipt_id")
                                .and_then(Value::as_str)
                                .or_else(|| {
                                    v.get("order")
                                        .and_then(|o| o.get("order_id"))
                                        .and_then(Value::as_str)
                                })
                                .unwrap_or("ok")
                                .to_owned();
                            let mut tc = TurnToolCall::simple(
                                format!("Executed {summary_txt}"),
                                "router:executePaper",
                                "completed",
                                format!("{id} · {summary_txt}"),
                            );
                            tc.key_metrics = order_badges;
                            tc.output_json = v;
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Executed {summary_txt} ({id})."),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                        Err(e) => {
                            let es = e.to_string();
                            let mut tc = TurnToolCall::simple(
                                format!("Order Failed · {summary_txt}"),
                                "router:executePaper",
                                "failed",
                                es.clone(),
                            );
                            tc.key_metrics = order_badges;
                            tc.error = Some(es.clone());
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Order rejected: {es}"),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                    }
                }
            }
        }
        "modify_position_sl_tp" => {
            let sym = args
                .get("symbol")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| engine.active_symbol().map(|s| s.as_str().to_owned()))
                .unwrap_or_default();
            let mut payload = json!({ "symbol": sym });
            if let Some(obj) = payload.as_object_mut() {
                if let Some(sl) = args.get("stopLoss").or_else(|| args.get("stop_loss")) {
                    obj.insert("stopLoss".to_owned(), sl.clone());
                }
                if let Some(tp) = args.get("takeProfit").or_else(|| args.get("take_profit")) {
                    obj.insert("takeProfit".to_owned(), tp.clone());
                }
            }
            match perm {
                RuntimePermissionMode::PlanOnly => {
                    plan_only_blocked("Modify SL/TP", "router:modifyPositionSlTp", &sym)
                }
                RuntimePermissionMode::ApprovalRequired | RuntimePermissionMode::AutoAcceptEdits => {
                    let mut tc = TurnToolCall::simple(
                        format!("Approval Needed · Modify SL/TP {sym}"),
                        "router:modifyPositionSlTp",
                        "awaiting_approval",
                        sym.clone(),
                    );
                    tc.output_json = payload.clone();
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Prepared SL/TP update on {sym} — awaiting approval."),
                        pending_approval: Some(PendingApproval {
                            request_id: format!("appr-sltp-{}", engine.command_log.len()),
                            title: format!("Modify SL/TP {sym}"),
                            tool_name: "modify_position_sl_tp".to_owned(),
                            command_id: "router:modifyPositionSlTp".to_owned(),
                            payload,
                            summary: format!("Modify protective SL/TP on {sym}"),
                            risk_warning: None,
                        }),
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                RuntimePermissionMode::FullAccess => {
                    match engine.dispatch("router:modifyPositionSlTp", payload) {
                        Ok(v) => {
                            let mut tc = TurnToolCall::simple(
                                format!("Updated SL/TP · {sym}"),
                                "router:modifyPositionSlTp",
                                "completed",
                                sym.clone(),
                            );
                            tc.output_json = v;
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Updated SL/TP on {sym}."),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                        Err(e) => {
                            let es = e.to_string();
                            let mut tc = TurnToolCall::simple(
                                format!("Modify SL/TP Failed · {sym}"),
                                "router:modifyPositionSlTp",
                                "failed",
                                es.clone(),
                            );
                            tc.error = Some(es.clone());
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Modify SL/TP failed: {es}"),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                    }
                }
            }
        }
        "partial_close" => {
            let sym = args
                .get("symbol")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| engine.active_symbol().map(|s| s.as_str().to_owned()))
                .unwrap_or_default();
            let mut payload = json!({ "symbol": sym });
            if let Some(obj) = payload.as_object_mut() {
                if let Some(q) = args.get("quantity").and_then(Value::as_f64) {
                    obj.insert("quantity".to_owned(), json!(q));
                }
                if let Some(p) = args.get("percent").or_else(|| args.get("pct")).and_then(Value::as_f64) {
                    obj.insert("percent".to_owned(), json!(p));
                }
            }
            match perm {
                RuntimePermissionMode::PlanOnly => {
                    plan_only_blocked("Partial Close", "router:partialClose", &sym)
                }
                RuntimePermissionMode::ApprovalRequired | RuntimePermissionMode::AutoAcceptEdits => {
                    let mut tc = TurnToolCall::simple(
                        format!("Approval Needed · Partial Close {sym}"),
                        "router:partialClose",
                        "awaiting_approval",
                        sym.clone(),
                    );
                    tc.output_json = payload.clone();
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Prepared partial close on {sym} — awaiting approval."),
                        pending_approval: Some(PendingApproval {
                            request_id: format!("appr-pclose-{}", engine.command_log.len()),
                            title: format!("Partial Close {sym}"),
                            tool_name: "partial_close".to_owned(),
                            command_id: "router:partialClose".to_owned(),
                            payload,
                            summary: format!("Partial close open position on {sym}"),
                            risk_warning: None,
                        }),
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                RuntimePermissionMode::FullAccess => {
                    match engine.dispatch("router:partialClose", payload) {
                        Ok(v) => {
                            let mut tc = TurnToolCall::simple(
                                format!("Partial Closed · {sym}"),
                                "router:partialClose",
                                "completed",
                                sym.clone(),
                            );
                            tc.output_json = v;
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Partially closed position on {sym}."),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                        Err(e) => {
                            let es = e.to_string();
                            let mut tc = TurnToolCall::simple(
                                format!("Partial Close Failed · {sym}"),
                                "router:partialClose",
                                "failed",
                                es.clone(),
                            );
                            tc.error = Some(es.clone());
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Partial close failed: {es}"),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                    }
                }
            }
        }
        "get_shadow_scorecard" => {
            match engine.dispatch("shadow:scorecard", json!({})) {
                Ok(v) => {
                    let n_sig = v.get("total_signals").or_else(|| v.get("n_signals")).and_then(Value::as_u64).unwrap_or(0);
                    let mut tc = TurnToolCall::simple(
                        "Live Shadow A/B Scorecard",
                        "shadow:scorecard",
                        "completed",
                        format!("{n_sig} paired shadow signal(s)"),
                    );
                    tc.output_json = v;
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Loaded paired A/B shadow scorecard ({n_sig} signal(s))."),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                Err(e) => {
                    let es = e.to_string();
                    let mut tc = TurnToolCall::simple(
                        "Live Shadow A/B Scorecard",
                        "shadow:scorecard",
                        "failed",
                        es.clone(),
                    );
                    tc.error = Some(es.clone());
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Shadow scorecard unavailable: {es}"),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
            }
        }
        "get_calibration_summary" => {
            match engine.dispatch("calibration:summary", json!({})) {
                Ok(v) => {
                    let mut tc = TurnToolCall::simple(
                        "Empirical Calibration Summary",
                        "calibration:summary",
                        "completed",
                        "Brier / BSS / ECE / Platt diagnostics".to_owned(),
                    );
                    tc.output_json = v;
                    ToolExecResult {
                        tool_call: tc,
                        summary: "Loaded calibration summary diagnostics.".to_owned(),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                Err(e) => {
                    let es = e.to_string();
                    let mut tc = TurnToolCall::simple(
                        "Empirical Calibration Summary",
                        "calibration:summary",
                        "failed",
                        es.clone(),
                    );
                    tc.error = Some(es.clone());
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Calibration summary unavailable: {es}"),
                        pending_approval: None,
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
            }
        }
        "close_position" => {
            let sym = args
                .get("symbol")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| engine.active_symbol().map(|s| s.as_str().to_owned()))
                .unwrap_or_default();
            let payload = json!({ "symbol": sym });
            match perm {
                RuntimePermissionMode::PlanOnly => {
                    plan_only_blocked("Close Position", "router:closePosition", &sym)
                }
                RuntimePermissionMode::ApprovalRequired | RuntimePermissionMode::AutoAcceptEdits => {
                    let mut tc = TurnToolCall::simple(
                        format!("Approval Needed · Close {sym}"),
                        "router:closePosition",
                        "awaiting_approval",
                        sym.clone(),
                    );
                    tc.key_metrics = vec![ToolMetricBadge::new("Symbol", sym.clone(), "warn")];
                    tc.output_json = payload.clone();
                    ToolExecResult {
                        tool_call: tc,
                        summary: format!("Prepared market close for {sym} — awaiting approval."),
                        pending_approval: Some(PendingApproval {
                            request_id: format!("appr-close-{}", engine.command_log.len()),
                            title: format!("Close Position {sym}"),
                            tool_name: "close_position".to_owned(),
                            command_id: "router:closePosition".to_owned(),
                            payload,
                            summary: format!("Market close open paper position on {sym}"),
                            risk_warning: None,
                        }),
                        symbol_changed: false,
                        drawings_mutated: false,
                    }
                }
                RuntimePermissionMode::FullAccess => {
                    match engine.dispatch("router:closePosition", payload) {
                        Ok(v) => {
                            let mut tc = TurnToolCall::simple(
                                format!("Closed Position · {sym}"),
                                "router:closePosition",
                                "completed",
                                sym.clone(),
                            );
                            tc.key_metrics = vec![ToolMetricBadge::new("Closed", sym.clone(), "positive")];
                            tc.output_json = v;
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Closed open position on {sym}."),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                        Err(e) => {
                            let es = e.to_string();
                            let mut tc = TurnToolCall::simple(
                                format!("Close Position · {sym}"),
                                "router:closePosition",
                                "failed",
                                es.clone(),
                            );
                            tc.error = Some(es.clone());
                            ToolExecResult {
                                tool_call: tc,
                                summary: format!("Could not close position: {es}"),
                                pending_approval: None,
                                symbol_changed: false,
                                drawings_mutated: false,
                            }
                        }
                    }
                }
            }
        }
        "capture_chart_snapshot" => {
            // Allowed in ALL permission modes including PlanOnly!
            let width = args
                .get("width")
                .and_then(Value::as_u64)
                .map_or(1280_u32, |v| (v as u32).clamp(320, 3840));
            let height = args
                .get("height")
                .and_then(Value::as_u64)
                .map_or(720_u32, |v| (v as u32).clamp(240, 2160));
            let req_bars = args
                .get("visibleBars")
                .and_then(Value::as_u64)
                .map_or(120_usize, |v| (v as usize).clamp(20, 500));
            let reason = args
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Agent chart visual verification")
                .to_owned();

            let active_inst = engine.active_symbol();
            let sym_str = active_inst
                .as_ref()
                .map_or_else(|| "BINANCE:BTCUSDT".to_owned(), ToString::to_string);
            let tf_str = engine.active_timeframe().label();
            let visible_bars = if bars.is_empty() {
                0
            } else {
                req_bars.min(bars.len())
            };
            let start_idx = bars.len().saturating_sub(visible_bars);
            let vis_slice = bars.get(start_idx..).unwrap_or(&[]);
            let mut price_min = f64::INFINITY;
            let mut price_max = f64::NEG_INFINITY;
            for b in vis_slice {
                if b.low.is_finite() && b.low < price_min {
                    price_min = b.low;
                }
                if b.high.is_finite() && b.high > price_max {
                    price_max = b.high;
                }
            }
            if !price_min.is_finite() {
                price_min = 0.0;
            }
            if !price_max.is_finite() {
                price_max = 0.0;
            }
            let last_close = bars.last().map_or(0.0, |b| b.close);
            let ts_ms = bars.last().map_or(0_i64, |b| b.time_ms);
            let drawings_count = active_inst
                .as_ref()
                .map_or(0, |s| engine.drawings.for_instrument(s).len());
            let indicators_count = engine
                .workspace
                .active_cell()
                .map_or(0, |c| c.indicators.len());

            let sym_slug = sanitize_snapshot_slug(&sym_str);
            let tf_slug = sanitize_snapshot_slug(&tf_str);
            let path = std::env::temp_dir()
                .join("galer-rs")
                .join("snapshots")
                .join(format!("{sym_slug}-{tf_slug}-{ts_ms}.png"))
                .display()
                .to_string();

            let artifact = ChartSnapshotArtifact {
                path: path.clone(),
                symbol: sym_str.clone(),
                timeframe: tf_str.clone(),
                width,
                height,
                visible_bars,
                drawings_count,
                indicators_count,
                fnv1a_checksum: "pending".to_owned(),
                price_min,
                price_max,
                last_close,
                reason: reason.clone(),
                rendered: false,
                base64_png: None,
            };

            let mut tc = TurnToolCall::simple(
                format!("Capture Chart Snapshot · {sym_str} ({tf_str})"),
                "tool:capture_chart_snapshot",
                "completed",
                format!(
                    "{width}x{height} · {visible_bars} bars · {drawings_count} drw · {indicators_count} ind"
                ),
            );
            tc.key_metrics = vec![
                ToolMetricBadge::new("Res", format!("{width}x{height}"), "accent"),
                ToolMetricBadge::new("Range", format!("${price_min:.2}..${price_max:.2}"), "neutral"),
                ToolMetricBadge::new("Drawings", format!("{drawings_count}"), "neutral"),
                ToolMetricBadge::new("Indicators", format!("{indicators_count}"), "neutral"),
            ];
            tc.output_json = serde_json::to_value(&artifact).unwrap_or(Value::Null);
            tc.snapshot = Some(artifact);

            ToolExecResult {
                tool_call: tc,
                summary: format!(
                    "Captured {tf_str} chart snapshot ({drawings_count} overlays, {indicators_count} indicators)."
                ),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
        "use_skill" => {
            let skill_req = args
                .get("skill")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("technical-analysis");
            let core = crate::trading_agents::TRADING_AGENT_SKILLS
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(skill_req));
            if let Some(sk) = core {
                let mut tc = TurnToolCall::simple(
                    format!("Use Skill · {}", sk.name),
                    "tool:use_skill",
                    "completed",
                    format!("{} · {}", sk.group, sk.description),
                );
                tc.key_metrics = vec![
                    ToolMetricBadge::new("Skill", sk.name, "accent"),
                    ToolMetricBadge::new("Group", sk.group, "neutral"),
                ];
                tc.output_json = json!({
                    "name": sk.name,
                    "group": sk.group,
                    "description": sk.description,
                    "guidance": sk.guidance,
                    "source": "builtin-trading-agents",
                });
                return ToolExecResult {
                    tool_call: tc,
                    summary: format!("Loaded skill `{}` ({}): {}", sk.name, sk.group, sk.guidance),
                    pending_approval: None,
                    symbol_changed: false,
                    drawings_mutated: false,
                };
            }
            let local_skills = discover_local_trader_skills();
            if let Some(loc) = local_skills
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(skill_req))
            {
                let mut tc = TurnToolCall::simple(
                    format!("Use Local Skill · {}", loc.name),
                    "tool:use_skill",
                    "completed",
                    loc.description.clone(),
                );
                tc.key_metrics = vec![
                    ToolMetricBadge::new("Skill", loc.name.clone(), "accent"),
                    ToolMetricBadge::new("Source", "Local", "neutral"),
                ];
                tc.output_json = json!({
                    "name": loc.name,
                    "description": loc.description,
                    "path": loc.path,
                    "source": "local-skills",
                });
                return ToolExecResult {
                    tool_call: tc,
                    summary: format!("Loaded local skill `{}` from `{}`.", loc.name, loc.path),
                    pending_approval: None,
                    symbol_changed: false,
                    drawings_mutated: false,
                };
            }
            let mut tc = TurnToolCall::simple(
                format!("Use Skill · {skill_req}"),
                "tool:use_skill",
                "failed",
                format!("Skill `{skill_req}` not found"),
            );
            tc.error = Some(format!("Skill `{skill_req}` not found"));
            ToolExecResult {
                tool_call: tc,
                summary: format!("Skill `{skill_req}` not found in built-in or local skills."),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
        "update_plan" => {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Execution Plan");
            let mut rows = Vec::new();
            let mut done_count = 0_usize;
            if let Some(arr) = args.get("steps").and_then(Value::as_array) {
                for (idx, item) in arr.iter().enumerate() {
                    let (step_title, step_status) = if let Some(s) = item.as_str() {
                        (s.to_owned(), "pending".to_owned())
                    } else {
                        let st = item
                            .get("title")
                            .or_else(|| item.get("step"))
                            .and_then(Value::as_str)
                            .unwrap_or("Step")
                            .to_owned();
                        let status = item
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("pending")
                            .to_owned();
                        (st, status)
                    };
                    if step_status.eq_ignore_ascii_case("done")
                        || step_status.eq_ignore_ascii_case("completed")
                    {
                        done_count = done_count.saturating_add(1);
                    }
                    rows.push(vec![format!("{}", idx + 1), step_title, step_status]);
                }
            }
            let total = rows.len();
            let mut tc = TurnToolCall::simple(
                format!("Update Plan · {title}"),
                "tool:update_plan",
                "completed",
                format!("{done_count}/{total} steps done"),
            );
            tc.key_metrics = vec![
                ToolMetricBadge::new("Steps", format!("{total}"), "accent"),
                ToolMetricBadge::new("Done", format!("{done_count}/{total}"), "positive"),
            ];
            if !rows.is_empty() {
                tc.preview = Some(ToolPreviewTable {
                    columns: vec!["#".to_owned(), "Step".to_owned(), "Status".to_owned()],
                    rows,
                    right_align_cols: vec![0],
                    more_rows: None,
                });
            }
            tc.output_json = json!({ "title": title, "total": total, "completed": done_count });
            ToolExecResult {
                tool_call: tc,
                summary: format!("Updated plan `{title}` ({done_count}/{total} completed)."),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
        "compute_returns_risk" => exec_compute_returns_risk(engine, args),
        "compute_beta_alpha" => exec_compute_beta_alpha(engine, args),
        "compute_correlation" => exec_compute_correlation(engine, args),
        "compute_indicators_history" => exec_compute_indicators_history(engine, args),
        "compute_portfolio_risk" => exec_compute_portfolio_risk(engine, args),
        "optimize_portfolio" => exec_optimize_portfolio(engine, args),
        "compute_dcf_valuation" => exec_compute_dcf_valuation(args),
        "eval_calc" => exec_eval_calc(engine, args),
        "compute_position_size" => exec_compute_position_size(engine, args),
        "compute_regime_detection" => exec_compute_regime_detection(engine, args),
        "compute_scenario_analysis" => exec_compute_scenario_analysis(engine, args),
        "get_news" => exec_get_news(engine, args),
        "get_fundamentals" => exec_get_fundamentals(engine, args),
        "get_economic_calendar" => exec_get_economic_calendar(engine, args),
        "get_crypto_derivatives" => exec_get_crypto_derivatives(engine, args),
        "web_fetch" => exec_web_fetch(args),
        "web_search" => exec_web_search(args),
        other => {
            let mut tc = TurnToolCall::simple(
                format!("Unknown Tool · {other}"),
                format!("tool:{other}"),
                "failed",
                "Tool name not in GALER 38-tool registry",
            );
            tc.error = Some(format!("Unknown tool `{other}`"));
            ToolExecResult {
                tool_call: tc,
                summary: format!("Unknown tool `{other}`."),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
    }
}

fn plan_only_blocked(title: &str, command_id: &str, detail: &str) -> ToolExecResult {
    let mut tc = TurnToolCall::simple(
        format!("{title} (Plan-Only)"),
        command_id,
        "skipped",
        format!("Plan-only blocked: {detail}"),
    );
    tc.key_metrics = vec![ToolMetricBadge::new("Mode", "Plan-Only", "warn")];
    ToolExecResult {
        tool_call: tc,
        summary: format!("Plan-only mode skipped `{title}` ({detail}). Switch to Supervised or Full Access to apply on chart."),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn drawing_exec_result(
    title: &str,
    command_id: &str,
    detail: &str,
    res: galer_types::GalerResult<Value>,
    badges: Vec<ToolMetricBadge>,
) -> ToolExecResult {
    match res {
        Ok(v) => {
            let id = v.get("id").and_then(Value::as_str).unwrap_or("drw").to_owned();
            let mut tc = TurnToolCall::simple(
                title,
                command_id,
                "completed",
                format!("{id} · {detail}"),
            );
            tc.key_metrics = badges;
            tc.output_json = v;
            ToolExecResult {
                tool_call: tc,
                summary: format!("{title}: {detail} (`{id}`)."),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: true,
            }
        }
        Err(e) => {
            let es = e.to_string();
            let mut tc = TurnToolCall::simple(title, command_id, "failed", es.clone());
            tc.key_metrics = badges;
            tc.error = Some(es.clone());
            ToolExecResult {
                tool_call: tc,
                summary: format!("{title} failed: {es}"),
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
    }
}

fn get_f64_arg(args: &Value, keys: &[&str]) -> Option<f64> {
    for &k in keys {
        if let Some(v) = args.get(k).and_then(Value::as_f64)
            && v.is_finite()
        {
            return Some(v);
        }
    }
    None
}

fn get_str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for &k in keys {
        if let Some(s) = args.get(k).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

fn fmt_opt_f(v: Option<f64>, decimals: usize) -> String {
    v.map_or_else(|| "n/a".to_owned(), |x| format!("{x:.decimals$}"))
}

fn fmt_opt_pct(v: Option<f64>) -> String {
    v.map_or_else(|| "n/a".to_owned(), |x| format!("{x:.2}%"))
}

fn fmt_opt_signed_pct(v: Option<f64>) -> String {
    v.map_or_else(|| "n/a".to_owned(), |x| format!("{x:+.2}%"))
}

fn fmt_opt_neg_pct(v: Option<f64>) -> String {
    v.map_or_else(|| "n/a".to_owned(), |x| format!("-{x:.2}%"))
}

fn format_compact_usd(v: f64) -> String {
    let abs = v.abs();
    let sign = if v < 0.0 { "-" } else { "" };
    if abs >= 1_000_000_000_000.0 {
        format!("{sign}${:.2}T", abs / 1_000_000_000_000.0)
    } else if abs >= 1_000_000_000.0 {
        format!("{sign}${:.2}B", abs / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{sign}${:.2}M", abs / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{sign}${:.1}K", abs / 1_000.0)
    } else {
        format!("{sign}${abs:.2}")
    }
}

fn is_crypto_instrument(inst: &InstrumentId) -> bool {
    let s = inst.as_str();
    s.starts_with("BINANCE:")
        || s.starts_with("OKX:")
        || s.starts_with("BYBIT:")
        || s.starts_with("COINBASE:")
        || s.starts_with("KRAKEN:")
        || inst.symbol_part().ends_with("USDT")
}

fn default_benchmark_for(asset: &InstrumentId) -> &'static str {
    let sym = asset.symbol_part();
    if asset.as_str().eq_ignore_ascii_case("BINANCE:BTCUSDT")
        || sym.eq_ignore_ascii_case("BTCUSDT")
        || sym.eq_ignore_ascii_case("BTCUSD")
    {
        "BINANCE:ETHUSDT"
    } else if is_crypto_instrument(asset) {
        "BINANCE:BTCUSDT"
    } else if asset.as_str().eq_ignore_ascii_case("NASDAQ:QQQ") || sym.eq_ignore_ascii_case("QQQ") {
        "NYSE:SPY"
    } else {
        "NASDAQ:QQQ"
    }
}

fn resolve_instrument_id(engine: &GalerEngine, raw: &str) -> Result<InstrumentId, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty symbol identifier.".to_owned());
    }
    if trimmed.contains(':') {
        return InstrumentId::new(trimmed).map_err(|e| e.to_string());
    }
    let upper = trimmed.to_uppercase();
    for key in engine.quotes.keys() {
        let sym_part = key.split_once(':').map_or(key.as_str(), |(_, s)| s);
        if sym_part.eq_ignore_ascii_case(&upper) {
            return InstrumentId::new(key).map_err(|e| e.to_string());
        }
    }
    for (key, _) in engine.series_cache.keys() {
        let sym_part = key.split_once(':').map_or(key.as_str(), |(_, s)| s);
        if sym_part.eq_ignore_ascii_case(&upper) {
            return InstrumentId::new(key).map_err(|e| e.to_string());
        }
    }
    let mapped = match upper.as_str() {
        "BTC" | "BTCUSDT" => "BINANCE:BTCUSDT",
        "ETH" | "ETHUSDT" => "BINANCE:ETHUSDT",
        "SOL" | "SOLUSDT" => "BINANCE:SOLUSDT",
        "XRP" | "XRPUSDT" => "BINANCE:XRPUSDT",
        "BNB" | "BNBUSDT" => "BINANCE:BNBUSDT",
        "DOGE" | "DOGEUSDT" => "BINANCE:DOGEUSDT",
        "AVAX" | "AVAXUSDT" => "BINANCE:AVAXUSDT",
        "NVDA" => "NASDAQ:NVDA",
        "AAPL" => "NASDAQ:AAPL",
        "MSFT" => "NASDAQ:MSFT",
        "TSLA" => "NASDAQ:TSLA",
        "META" => "NASDAQ:META",
        "AMZN" => "NASDAQ:AMZN",
        "QQQ" => "NASDAQ:QQQ",
        "SPY" => "NYSE:SPY",
        "IWM" => "NYSE:IWM",
        "EURUSD" => "FX:EURUSD",
        "USDJPY" => "FX:USDJPY",
        "GBPUSD" => "FX:GBPUSD",
        "XAUUSD" | "GOLD" => "COMMODITY:XAUUSD",
        "USOIL" | "OIL" => "COMMODITY:USOIL",
        _ => trimmed,
    };
    InstrumentId::new(mapped).map_err(|e| e.to_string())
}

fn fetch_bars_for_symbol(
    engine: &mut GalerEngine,
    args: &Value,
) -> Result<(InstrumentId, Timeframe, Vec<Bar>, bool), String> {
    let inst = match get_str_arg(args, &["symbol"]) {
        Some(raw) => resolve_instrument_id(engine, raw)?,
        None => match engine.active_symbol() {
            Some(s) => s,
            None => InstrumentId::new("BINANCE:BTCUSDT").map_err(|e| e.to_string())?,
        },
    };
    let tf = match get_str_arg(args, &["timeframe"]) {
        Some(raw) => Timeframe::parse(raw).map_err(|e| e.to_string())?,
        None => engine.active_timeframe(),
    };
    let has_live = engine.has_live_series(&inst, tf);
    let is_synthetic =
        !has_live || !engine.is_feed_live() || is_offline_feed_source(&engine.live_feed_source);
    let bars: Vec<Bar> = engine
        .ensure_series(&inst, tf)
        .map_err(|e| e.to_string())?
        .iter()
        .collect();
    Ok((inst, tf, bars, is_synthetic))
}

fn default_periods_and_rf(inst: &InstrumentId, tf: Timeframe, args: &Value) -> (f64, f64) {
    let is_crypto = is_crypto_instrument(inst);
    let ppy = get_f64_arg(args, &["periodsPerYear", "periods_per_year"])
        .filter(|v| *v > 0.0)
        .unwrap_or_else(|| crate::compute::periods_per_year_for_timeframe(tf.seconds, is_crypto));
    let rf = get_f64_arg(
        args,
        &["riskFreePct", "risk_free_pct", "riskFreeAnnualPct"],
    )
    .unwrap_or(if is_crypto { 0.0 } else { 4.25 });
    (ppy, rf)
}

fn compute_failed_result(
    title: impl Into<String>,
    command_id: &str,
    err: impl Into<String>,
) -> ToolExecResult {
    let title_s = title.into();
    let err_s = err.into();
    let mut tc = TurnToolCall::simple(title_s.clone(), command_id, "failed", err_s.clone());
    tc.error = Some(err_s.clone());
    ToolExecResult {
        tool_call: tc,
        summary: format!("{title_s} failed: {err_s}"),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn resolve_symbol_list(
    engine: &GalerEngine,
    args: &Value,
    default_count: usize,
) -> Vec<InstrumentId> {
    let mut out: Vec<InstrumentId> = Vec::new();
    if let Some(arr) = args.get("symbols").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str()
                && let Ok(inst) = resolve_instrument_id(engine, s)
                && !out.contains(&inst)
                && out.len() < 10
            {
                out.push(inst);
            }
        }
    }
    if out.len() < 2 {
        // Include open paper positions if caller didn't specify a full basket
        for pos in engine.router.positions.values() {
            if pos.net_qty.abs() > 1e-9 && !out.contains(&pos.instrument) && out.len() < 10 {
                out.push(pos.instrument.clone());
            }
        }
    }
    if out.len() < 2 {
        if let Some(active) = engine.active_symbol()
            && !out.contains(&active)
        {
            out.push(active);
        }
        let defaults = [
            "BINANCE:BTCUSDT",
            "BINANCE:ETHUSDT",
            "BINANCE:SOLUSDT",
            "NASDAQ:QQQ",
            "NYSE:SPY",
        ];
        let target = default_count.clamp(2, 10);
        for d in defaults {
            if out.len() >= target {
                break;
            }
            if let Ok(inst) = InstrumentId::new(d)
                && !out.contains(&inst)
            {
                out.push(inst);
            }
        }
    }
    out
}

fn display_labels_for_instruments(instruments: &[InstrumentId]) -> Vec<String> {
    let mut short_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for inst in instruments {
        let entry = short_counts.entry(inst.symbol_part()).or_insert(0);
        *entry = entry.saturating_add(1);
    }
    instruments
        .iter()
        .map(|inst| {
            let short = inst.symbol_part();
            if short_counts.get(short).copied().unwrap_or(0) > 1 {
                inst.as_str().to_owned()
            } else {
                short.to_owned()
            }
        })
        .collect()
}

fn exec_compute_returns_risk(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let (inst, tf, bars, is_synthetic) = match fetch_bars_for_symbol(engine, args) {
        Ok(v) => v,
        Err(e) => return compute_failed_result("Returns & Risk", "tool:compute_returns_risk", e),
    };
    let (ppy, rf) = default_periods_and_rf(&inst, tf, args);
    let mut rep = compute_extended_returns_risk(&bars, ppy, rf);
    if is_synthetic {
        rep.notes.push(format!(
            "Synthetic PRNG fallback bars analyzed for {} ({}) — live candles not yet fetched.",
            inst.as_str(),
            tf.label()
        ));
    }
    let sym_short = inst.symbol_part();

    let dd_val = rep
        .max_drawdown
        .as_ref()
        .map_or_else(|| "n/a".to_owned(), |d| format!("-{:.2}%", d.depth_pct));
    let dd_ctx = rep.max_drawdown.as_ref().map_or_else(
        || "No drawdown".to_owned(),
        |d| {
            if d.recovered {
                format!("Recovered (trough -{}b)", d.trough_bars_ago)
            } else {
                format!("Unrecovered (trough -{}b)", d.trough_bars_ago)
            }
        },
    );
    let dd_tone = match &rep.max_drawdown {
        Some(d) if d.depth_pct >= 15.0 => "negative",
        Some(_) => "warn",
        None => "neutral",
    };
    let total_tone = if rep.total_return_pct >= 0.0 {
        "positive"
    } else {
        "negative"
    };
    let sharpe_tone = match rep.sharpe {
        Some(s) if s >= 1.0 => "positive",
        Some(s) if s < 0.0 => "negative",
        _ => "neutral",
    };

    let mut tc = TurnToolCall::simple(
        format!("Returns & Risk · {sym_short}"),
        "tool:compute_returns_risk",
        "completed",
        format!(
            "Total {:+.2}% · Vol {} · MaxDD {} · Sharpe {} · Sortino {}",
            rep.total_return_pct,
            fmt_opt_pct(rep.volatility_pct),
            dd_val,
            fmt_opt_f(rep.sharpe, 2),
            fmt_opt_f(rep.sortino, 2),
        ),
    );
    tc.evidence_id = Some("e1".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new("Total", format!("{:+.2}%", rep.total_return_pct), total_tone),
        ToolMetricBadge::new("Vol", fmt_opt_pct(rep.volatility_pct), "neutral"),
        ToolMetricBadge::new("MaxDD", dd_val.clone(), dd_tone),
        ToolMetricBadge::new("Sharpe", fmt_opt_f(rep.sharpe, 2), sharpe_tone),
        ToolMetricBadge::new("Sortino", fmt_opt_f(rep.sortino, 2), "accent"),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec!["Metric".to_owned(), "Value".to_owned(), "Context".to_owned()],
        rows: vec![
            vec!["5-Bar Return".to_owned(), fmt_opt_signed_pct(rep.return_5b_pct), "Short horizon".to_owned()],
            vec!["20-Bar Return".to_owned(), fmt_opt_signed_pct(rep.return_20b_pct), "Medium horizon".to_owned()],
            vec!["60-Bar Return".to_owned(), fmt_opt_signed_pct(rep.return_60b_pct), "Swing horizon".to_owned()],
            vec![
                "Total Return".to_owned(),
                format!("{:+.2}%", rep.total_return_pct),
                format!("{} bars ({})", rep.bar_count, tf.label()),
            ],
            vec![
                "Annualized".to_owned(),
                fmt_opt_signed_pct(rep.annualized_return_pct),
                format!("PPY={:.0}", rep.periods_per_year),
            ],
            vec![
                "Volatility".to_owned(),
                fmt_opt_pct(rep.volatility_pct),
                format!("20b: {}", fmt_opt_pct(rep.volatility_20b_pct)),
            ],
            vec!["95% VaR (Bar)".to_owned(), fmt_opt_neg_pct(rep.var_95_bar_pct), "Historical 5th pct".to_owned()],
            vec!["95% CVaR (ES)".to_owned(), fmt_opt_neg_pct(rep.cvar_95_bar_pct), "Tail expected shortfall".to_owned()],
            vec![
                "Sharpe".to_owned(),
                fmt_opt_f(rep.sharpe, 3),
                format!("Rf={:.2}%", rep.risk_free_annual_pct),
            ],
            vec!["Sortino".to_owned(), fmt_opt_f(rep.sortino, 3), "Downside deviation".to_owned()],
            vec!["Calmar".to_owned(), fmt_opt_f(rep.calmar, 3), "Ann ret / MaxDD".to_owned()],
            vec!["Max Drawdown".to_owned(), dd_val.clone(), dd_ctx],
        ],
        right_align_cols: vec![1],
        more_rows: None,
    });
    tc.output_json = json!({
        "symbol": inst.as_str(),
        "timeframe": tf.label(),
        "isSynthetic": is_synthetic,
        "dataSource": if is_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    let synthetic_note = if is_synthetic {
        " [Synthetic PRNG bars — not live market data]"
    } else {
        ""
    };
    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "{sym_short} ({}) Returns & Risk ({} bars): Total {:+.2}% · 20b {} · Vol {} · 95% VaR {} / CVaR {} · MaxDD {} · Sharpe {} · Sortino {} · Calmar {}.{synthetic_note}",
            tf.label(),
            rep.bar_count,
            rep.total_return_pct,
            fmt_opt_signed_pct(rep.return_20b_pct),
            fmt_opt_pct(rep.volatility_pct),
            fmt_opt_neg_pct(rep.var_95_bar_pct),
            fmt_opt_neg_pct(rep.cvar_95_bar_pct),
            dd_val,
            fmt_opt_f(rep.sharpe, 2),
            fmt_opt_f(rep.sortino, 2),
            fmt_opt_f(rep.calmar, 2),
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_compute_beta_alpha(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let (asset_inst, tf, asset_bars, asset_synthetic) = match fetch_bars_for_symbol(engine, args) {
        Ok(v) => v,
        Err(e) => return compute_failed_result("Beta & Alpha", "tool:compute_beta_alpha", e),
    };
    let bench_raw = get_str_arg(args, &["benchmark", "benchmarkSymbol", "benchmark_symbol"])
        .unwrap_or_else(|| default_benchmark_for(&asset_inst));
    let bench_inst = match resolve_instrument_id(engine, bench_raw) {
        Ok(id) => id,
        Err(e) => return compute_failed_result("Beta & Alpha", "tool:compute_beta_alpha", e),
    };
    let bench_has_live = engine.has_live_series(&bench_inst, tf);
    let is_synthetic = asset_synthetic
        || !bench_has_live
        || !engine.is_feed_live()
        || is_offline_feed_source(&engine.live_feed_source);
    let bench_bars: Vec<Bar> = match engine.ensure_series(&bench_inst, tf) {
        Ok(s) => s.iter().collect(),
        Err(e) => return compute_failed_result("Beta & Alpha", "tool:compute_beta_alpha", e.to_string()),
    };
    let (ppy, rf) = default_periods_and_rf(&asset_inst, tf, args);
    let mut rep = compute_beta_alpha(&asset_bars, &bench_bars, ppy, rf);
    if is_synthetic {
        rep.notes.push(format!(
            "Synthetic PRNG fallback bars used for {} / {} ({}) — not live market data.",
            asset_inst.as_str(),
            bench_inst.as_str(),
            tf.label()
        ));
    }

    let a_lbl = asset_inst.symbol_part();
    let b_lbl = bench_inst.symbol_part();
    let beta_str = match (rep.beta, rep.beta_se) {
        (Some(b), Some(se)) => format!("{b:.2} ± {se:.2}"),
        (Some(b), None) => format!("{b:.2}"),
        _ => "n/a".to_owned(),
    };
    let alpha_tone = match rep.alpha_annual_pct {
        Some(a) if a >= 0.0 => "positive",
        Some(_) => "negative",
        None => "neutral",
    };
    let ir_tone = match rep.information_ratio {
        Some(ir) if ir >= 0.5 => "positive",
        Some(ir) if ir < 0.0 => "negative",
        _ => "neutral",
    };

    let mut tc = TurnToolCall::simple(
        format!("Beta & Alpha · {a_lbl} vs {b_lbl}"),
        "tool:compute_beta_alpha",
        "completed",
        format!(
            "β {beta_str} · R² {} · α {} · IR {}",
            fmt_opt_f(rep.r_squared, 3),
            fmt_opt_signed_pct(rep.alpha_annual_pct),
            fmt_opt_f(rep.information_ratio, 2),
        ),
    );
    tc.key_metrics = vec![
        ToolMetricBadge::new("Beta", beta_str.clone(), "accent"),
        ToolMetricBadge::new("R²", fmt_opt_f(rep.r_squared, 3), "neutral"),
        ToolMetricBadge::new("Alpha", fmt_opt_signed_pct(rep.alpha_annual_pct), alpha_tone),
        ToolMetricBadge::new("TE", fmt_opt_pct(rep.tracking_error_pct), "neutral"),
        ToolMetricBadge::new("IR", fmt_opt_f(rep.information_ratio, 2), ir_tone),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec!["Metric".to_owned(), "Value".to_owned()],
        rows: vec![
            vec!["Asset / Benchmark".to_owned(), format!("{a_lbl} vs {b_lbl}")],
            vec!["Aligned Obs".to_owned(), format!("{}", rep.observations)],
            vec!["Beta ± SE".to_owned(), beta_str.clone()],
            vec!["Correlation".to_owned(), fmt_opt_f(rep.correlation, 4)],
            vec!["R-Squared".to_owned(), fmt_opt_f(rep.r_squared, 4)],
            vec!["Jensen's Alpha (Ann)".to_owned(), fmt_opt_signed_pct(rep.alpha_annual_pct)],
            vec!["Tracking Error (Ann)".to_owned(), fmt_opt_pct(rep.tracking_error_pct)],
            vec!["Information Ratio".to_owned(), fmt_opt_f(rep.information_ratio, 3)],
            vec!["Excess Return".to_owned(), fmt_opt_signed_pct(rep.excess_return_pct)],
        ],
        right_align_cols: vec![1],
        more_rows: None,
    });
    tc.output_json = json!({
        "symbol": asset_inst.as_str(),
        "benchmark": bench_inst.as_str(),
        "timeframe": tf.label(),
        "isSynthetic": is_synthetic,
        "dataSource": if is_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "{a_lbl} vs {b_lbl} ({} aligned returns): Beta {beta_str}, R² {}, Jensen's Alpha {}, Tracking Error {}, Information Ratio {}.{}",
            rep.observations,
            fmt_opt_f(rep.r_squared, 3),
            fmt_opt_signed_pct(rep.alpha_annual_pct),
            fmt_opt_pct(rep.tracking_error_pct),
            fmt_opt_f(rep.information_ratio, 2),
            if is_synthetic { " [Synthetic PRNG bars]" } else { "" },
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_compute_correlation(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let tf = match get_str_arg(args, &["timeframe"]) {
        Some(raw) => match Timeframe::parse(raw) {
            Ok(t) => t,
            Err(e) => {
                return compute_failed_result(
                    "Correlation Matrix",
                    "tool:compute_correlation",
                    e.to_string(),
                );
            }
        },
        None => engine.active_timeframe(),
    };
    let of_returns = args
        .get("ofReturns")
        .or_else(|| args.get("of_returns"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let instruments = resolve_symbol_list(engine, args, 4);
    let labels = display_labels_for_instruments(&instruments);

    let mut any_synthetic =
        !engine.is_feed_live() || is_offline_feed_source(&engine.live_feed_source);
    let mut series: Vec<(String, Vec<f64>)> = Vec::with_capacity(instruments.len());
    for (inst, lbl) in instruments.iter().zip(labels.iter()) {
        if !engine.has_live_series(inst, tf) {
            any_synthetic = true;
        }
        match engine.ensure_series(inst, tf) {
            Ok(s) => {
                let closes: Vec<f64> = s.iter().map(|b| b.close).collect();
                series.push((lbl.clone(), closes));
            }
            Err(e) => {
                return compute_failed_result(
                    "Correlation Matrix",
                    "tool:compute_correlation",
                    e.to_string(),
                );
            }
        }
    }

    let rep = compute_correlation_matrix(&series, of_returns);
    let m = rep.labels.len();
    let mut max_pair: Option<(String, String, f64)> = None;
    let mut min_pair: Option<(String, String, f64)> = None;
    for i in 0..m {
        for j in (i + 1)..m {
            if let Some(val) = rep.matrix.get(i).and_then(|r| r.get(j)).and_then(|v| *v) {
                let li = rep.labels.get(i).cloned().unwrap_or_default();
                let lj = rep.labels.get(j).cloned().unwrap_or_default();
                if max_pair.as_ref().is_none_or(|(_, _, best)| val > *best) {
                    max_pair = Some((li.clone(), lj.clone(), val));
                }
                if min_pair.as_ref().is_none_or(|(_, _, worst)| val < *worst) {
                    min_pair = Some((li, lj, val));
                }
            }
        }
    }

    let mut columns = Vec::with_capacity(m + 1);
    columns.push("Asset".to_owned());
    columns.extend(rep.labels.iter().cloned());
    let mut rows = Vec::with_capacity(m);
    for (i, lbl) in rep.labels.iter().enumerate() {
        let mut row = Vec::with_capacity(m + 1);
        row.push(lbl.clone());
        for j in 0..m {
            let cell = rep
                .matrix
                .get(i)
                .and_then(|r| r.get(j))
                .and_then(|v| *v)
                .map_or_else(|| "n/a".to_owned(), |c| format!("{c:+.2}"));
            row.push(cell);
        }
        rows.push(row);
    }

    let mode_lbl = if rep.of_returns { "Returns" } else { "Levels" };
    let mut badges = vec![
        ToolMetricBadge::new("Assets", format!("{m}"), "accent"),
        ToolMetricBadge::new("Obs", format!("{}", rep.observations), "neutral"),
        ToolMetricBadge::new("Mode", mode_lbl, "neutral"),
    ];
    if let Some((ref a, ref b, val)) = max_pair {
        badges.push(ToolMetricBadge::new(
            "Max Pair",
            format!("{a}/{b} {val:+.2}"),
            if val >= 0.7 { "warn" } else { "neutral" },
        ));
    }
    if let Some((ref a, ref b, val)) = min_pair
        && m >= 3
    {
        badges.push(ToolMetricBadge::new(
            "Min Pair",
            format!("{a}/{b} {val:+.2}"),
            "positive",
        ));
    }

    let mut tc = TurnToolCall::simple(
        format!("Correlation Matrix · {m} Assets"),
        "tool:compute_correlation",
        "completed",
        format!("{m}x{m} {mode_lbl} · {} obs", rep.observations),
    );
    tc.key_metrics = badges;
    tc.preview = Some(ToolPreviewTable {
        columns,
        rows,
        right_align_cols: (1..=m).collect(),
        more_rows: None,
    });
    let full_ids: Vec<&str> = instruments.iter().map(InstrumentId::as_str).collect();
    tc.output_json = json!({
        "timeframe": tf.label(),
        "symbols": full_ids,
        "isSynthetic": any_synthetic,
        "dataSource": if any_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "Computed {m}x{m} {mode_lbl} correlation matrix across [{}] ({} aligned obs).{}",
            rep.labels.join(", "),
            rep.observations,
            if any_synthetic { " [Synthetic PRNG bars]" } else { "" },
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_compute_indicators_history(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let (inst, tf, bars, is_synthetic) = match fetch_bars_for_symbol(engine, args) {
        Ok(v) => v,
        Err(e) => {
            return compute_failed_result(
                "Indicators History",
                "tool:compute_indicators_history",
                e,
            );
        }
    };
    let lookback = args
        .get("lookbackBars")
        .or_else(|| args.get("lookback_bars"))
        .and_then(Value::as_u64)
        .map_or(30_usize, |v| (v as usize).clamp(5, 240));
    let rep = compute_indicators_history(&bars, lookback);
    let sym_short = inst.symbol_part();

    let total_crosses: usize = rep.crossings.iter().map(|c| c.total_in_window).sum();
    let mut rows: Vec<Vec<String>> = Vec::new();
    for line in rep.lines.iter().take(10) {
        rows.push(vec![
            line.name.clone(),
            fmt_opt_f(line.latest_value, 2),
            fmt_opt_f(line.slope_per_bar, 4),
            line.direction.clone(),
        ]);
    }
    for cross in &rep.crossings {
        if let Some(ev) = cross.events.first() {
            rows.push(vec![
                format!("Cross: {}", cross.kind),
                cross.current_side.clone(),
                format!("{}x", cross.total_in_window),
                format!("{} (-{}b)", ev.event, ev.bars_ago),
            ]);
        }
    }
    let total_rows = rows.len();
    let more_rows = total_rows.saturating_sub(14);
    rows.truncate(14);

    let stoch_str = format!(
        "{}/{}",
        fmt_opt_f(rep.stoch_k, 0),
        fmt_opt_f(rep.stoch_d, 0)
    );
    let roc_tone = match rep.roc_12 {
        Some(r) if r > 0.0 => "positive",
        Some(r) if r < 0.0 => "negative",
        _ => "neutral",
    };

    let mut tc = TurnToolCall::simple(
        format!("Indicators History · {sym_short}"),
        "tool:compute_indicators_history",
        "completed",
        format!(
            "Lookback {lookback}b · ROC12 {} · BB%B {} · {total_crosses} crossings",
            fmt_opt_signed_pct(rep.roc_12),
            fmt_opt_f(rep.bb_percent_b, 2),
        ),
    );
    tc.evidence_id = Some("e2".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new("ROC12", fmt_opt_signed_pct(rep.roc_12), roc_tone),
        ToolMetricBadge::new("BB %B", fmt_opt_f(rep.bb_percent_b, 2), "neutral"),
        ToolMetricBadge::new("Stoch K/D", stoch_str.clone(), "neutral"),
        ToolMetricBadge::new("Z75", fmt_opt_f(rep.zscore_75, 2), "accent"),
        ToolMetricBadge::new("Crosses", format!("{total_crosses}"), "neutral"),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec![
            "Indicator / Cross".to_owned(),
            "Latest / Side".to_owned(),
            "Slope / Count".to_owned(),
            "Direction / Last Event".to_owned(),
        ],
        rows,
        right_align_cols: vec![1, 2],
        more_rows: (more_rows > 0).then_some(more_rows),
    });
    tc.output_json = json!({
        "symbol": inst.as_str(),
        "timeframe": tf.label(),
        "isSynthetic": is_synthetic,
        "dataSource": if is_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "{sym_short} ({}, {lookback}b window): ROC12 {}, BB %B {} (BW {}), Slow Stoch {stoch_str}, Z75 {}, RSI14 {}, ADX14 {}, {total_crosses} dated crossing event(s).{}",
            tf.label(),
            fmt_opt_signed_pct(rep.roc_12),
            fmt_opt_f(rep.bb_percent_b, 2),
            fmt_opt_pct(rep.bb_bandwidth_pct),
            fmt_opt_f(rep.zscore_75, 2),
            fmt_opt_f(rep.rsi_14, 1),
            fmt_opt_f(rep.adx_14, 1),
            if is_synthetic { " [Synthetic PRNG bars]" } else { "" },
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_compute_portfolio_risk(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let tf = match get_str_arg(args, &["timeframe"]) {
        Some(raw) => match Timeframe::parse(raw) {
            Ok(t) => t,
            Err(e) => {
                return compute_failed_result(
                    "Portfolio Risk",
                    "tool:compute_portfolio_risk",
                    e.to_string(),
                );
            }
        },
        None => engine.active_timeframe(),
    };

    let mut parsed: Vec<(InstrumentId, f64)> = Vec::new();
    let source: &str;

    if let Some(arr) = args.get("holdings").and_then(Value::as_array)
        && !arr.is_empty()
    {
        for item in arr {
            if let (Some(sym_raw), Some(w)) = (
                item.get("symbol").and_then(Value::as_str),
                item.get("weight").and_then(Value::as_f64),
            ) {
                match resolve_instrument_id(engine, sym_raw) {
                    Ok(inst) => parsed.push((inst, w)),
                    Err(e) => {
                        return compute_failed_result(
                            "Portfolio Risk",
                            "tool:compute_portfolio_risk",
                            e,
                        );
                    }
                }
            }
        }
        source = "explicit_holdings";
    } else {
        for pos in engine.router.positions.values() {
            if pos.net_qty.abs() > 1e-9 {
                let mark = engine
                    .quotes
                    .get(pos.instrument.as_str())
                    .map(|q| q.last)
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or_else(|| pos.avg_entry_price.max(1.0));
                let notional = (pos.net_qty.abs() * mark).max(1e-6);
                parsed.push((pos.instrument.clone(), notional));
            }
        }
        if !parsed.is_empty() {
            source = "open_paper_positions";
        } else {
            let defaults = resolve_symbol_list(engine, &json!({}), 3);
            let eq_w = if defaults.is_empty() {
                1.0
            } else {
                1.0 / (defaults.len() as f64)
            };
            for inst in defaults {
                parsed.push((inst, eq_w));
            }
            source = "default_watchlist_basket";
        }
    }

    if parsed.is_empty() {
        return compute_failed_result(
            "Portfolio Risk",
            "tool:compute_portfolio_risk",
            "No valid holdings available for portfolio risk analysis.",
        );
    }

    let insts: Vec<InstrumentId> = parsed.iter().map(|(i, _)| i.clone()).collect();
    let labels = display_labels_for_instruments(&insts);
    let all_crypto = insts.iter().all(is_crypto_instrument);
    let ppy = get_f64_arg(args, &["periodsPerYear", "periods_per_year"])
        .filter(|v| *v > 0.0)
        .unwrap_or_else(|| crate::compute::periods_per_year_for_timeframe(tf.seconds, all_crypto));
    let rf = get_f64_arg(args, &["riskFreePct", "risk_free_pct", "riskFreeAnnualPct"])
        .unwrap_or(if all_crypto { 0.0 } else { 4.25 });

    let mut any_synthetic =
        !engine.is_feed_live() || is_offline_feed_source(&engine.live_feed_source);
    let mut holdings_data: Vec<(String, f64, Vec<f64>)> = Vec::with_capacity(parsed.len());
    for ((inst, w), lbl) in parsed.iter().zip(labels.iter()) {
        if !engine.has_live_series(inst, tf) {
            any_synthetic = true;
        }
        match engine.ensure_series(inst, tf) {
            Ok(s) => {
                let closes: Vec<f64> = s.iter().map(|b| b.close).collect();
                holdings_data.push((lbl.clone(), *w, closes));
            }
            Err(e) => {
                return compute_failed_result(
                    "Portfolio Risk",
                    "tool:compute_portfolio_risk",
                    e.to_string(),
                );
            }
        }
    }

    let rep = compute_portfolio_risk(&holdings_data, ppy, rf);
    if rep.holdings.is_empty() {
        let reason = rep
            .notes
            .first()
            .cloned()
            .unwrap_or_else(|| "Portfolio risk calculation failed.".to_owned());
        return compute_failed_result("Portfolio Risk", "tool:compute_portfolio_risk", reason);
    }

    let rows: Vec<Vec<String>> = rep
        .holdings
        .iter()
        .map(|h| {
            vec![
                h.label.clone(),
                format!("{:.1}%", h.weight * 100.0),
                fmt_opt_pct(h.variance_share_pct),
                format!("{:.6}", h.marginal_variance),
            ]
        })
        .collect();

    let mut tc = TurnToolCall::simple(
        format!("Portfolio Risk · {} Holdings", rep.holdings.len()),
        "tool:compute_portfolio_risk",
        "completed",
        format!(
            "Vol {} · EffN(W) {:.2} / EffN(R) {} · Sharpe {}",
            fmt_opt_pct(rep.risk.volatility_pct),
            rep.effective_n_by_weight,
            fmt_opt_f(rep.effective_n_by_risk, 2),
            fmt_opt_f(rep.risk.sharpe, 2),
        ),
    );
    tc.evidence_id = Some("e5".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new("Vol", fmt_opt_pct(rep.risk.volatility_pct), "neutral"),
        ToolMetricBadge::new("Eff N (W)", format!("{:.2}", rep.effective_n_by_weight), "neutral"),
        ToolMetricBadge::new("Eff N (Risk)", fmt_opt_f(rep.effective_n_by_risk, 2), "accent"),
        ToolMetricBadge::new("Sharpe", fmt_opt_f(rep.risk.sharpe, 2), "positive"),
        ToolMetricBadge::new("95% VaR", fmt_opt_neg_pct(rep.risk.var_95_bar_pct), "warn"),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec![
            "Holding".to_owned(),
            "Weight %".to_owned(),
            "Var Share %".to_owned(),
            "Marginal Var".to_owned(),
        ],
        rows,
        right_align_cols: vec![1, 2, 3],
        more_rows: None,
    });
    tc.output_json = json!({
        "source": source,
        "timeframe": tf.label(),
        "isSynthetic": any_synthetic,
        "dataSource": if any_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "Portfolio risk ({}, {} holdings, {} obs): Vol {}, MaxDD {}, 95% VaR {}, Sharpe {}, Effective N {:.2} (weight) vs {} (risk).",
            source,
            rep.holdings.len(),
            rep.observations,
            fmt_opt_pct(rep.risk.volatility_pct),
            rep.risk
                .max_drawdown
                .as_ref()
                .map_or_else(|| "n/a".to_owned(), |d| format!("-{:.2}%", d.depth_pct)),
            fmt_opt_neg_pct(rep.risk.var_95_bar_pct),
            fmt_opt_f(rep.risk.sharpe, 2),
            rep.effective_n_by_weight,
            fmt_opt_f(rep.effective_n_by_risk, 2),
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_optimize_portfolio(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let tf = match get_str_arg(args, &["timeframe"]) {
        Some(raw) => match Timeframe::parse(raw) {
            Ok(t) => t,
            Err(e) => {
                return compute_failed_result(
                    "Optimize Portfolio",
                    "tool:optimize_portfolio",
                    e.to_string(),
                );
            }
        },
        None => engine.active_timeframe(),
    };
    let method = get_str_arg(args, &["method"]).unwrap_or("min_variance");
    let max_weight = get_f64_arg(args, &["maxWeight", "max_weight"]).unwrap_or(1.0);
    let instruments = resolve_symbol_list(engine, args, 4);
    let labels = display_labels_for_instruments(&instruments);
    let all_crypto = instruments.iter().all(is_crypto_instrument);
    let ppy = get_f64_arg(args, &["periodsPerYear", "periods_per_year"])
        .filter(|v| *v > 0.0)
        .unwrap_or_else(|| crate::compute::periods_per_year_for_timeframe(tf.seconds, all_crypto));
    let rf = get_f64_arg(args, &["riskFreePct", "risk_free_pct", "riskFreeAnnualPct"])
        .unwrap_or(if all_crypto { 0.0 } else { 4.25 });

    let mut any_synthetic =
        !engine.is_feed_live() || is_offline_feed_source(&engine.live_feed_source);
    let mut series: Vec<(String, Vec<f64>)> = Vec::with_capacity(instruments.len());
    for (inst, lbl) in instruments.iter().zip(labels.iter()) {
        if !engine.has_live_series(inst, tf) {
            any_synthetic = true;
        }
        match engine.ensure_series(inst, tf) {
            Ok(s) => {
                let closes: Vec<f64> = s.iter().map(|b| b.close).collect();
                series.push((lbl.clone(), closes));
            }
            Err(e) => {
                return compute_failed_result(
                    "Optimize Portfolio",
                    "tool:optimize_portfolio",
                    e.to_string(),
                );
            }
        }
    }

    let rep = optimize_portfolio(&series, method, max_weight, ppy, rf);
    if let Some(ref err) = rep.error {
        let mut tc = TurnToolCall::simple(
            format!("Optimize Portfolio · {}", rep.method),
            "tool:optimize_portfolio",
            "failed",
            err.clone(),
        );
        tc.error = Some(err.clone());
        tc.output_json = json!({
            "timeframe": tf.label(),
            "isSynthetic": any_synthetic,
            "dataSource": if any_synthetic { "synthetic_prng" } else { "live_cached" },
            "report": rep,
        });
        return ToolExecResult {
            tool_call: tc,
            summary: format!("Portfolio optimization ({}) failed: {err}", rep.method),
            pending_approval: None,
            symbol_changed: false,
            drawings_mutated: false,
        };
    }

    let rows: Vec<Vec<String>> = rep
        .weights
        .iter()
        .map(|w| {
            vec![
                w.label.clone(),
                format!("{:.2}%", w.weight * 100.0),
                fmt_opt_pct(w.risk_share_pct),
            ]
        })
        .collect();
    let ret_tone = if rep.expected_return_pct >= 0.0 {
        "positive"
    } else {
        "negative"
    };

    let mut tc = TurnToolCall::simple(
        format!("Optimize Portfolio · {}", rep.method),
        "tool:optimize_portfolio",
        "completed",
        format!(
            "LW Shrink {:.2} · Ret {:+.2}% · Vol {:.2}% · Sharpe {}",
            rep.shrinkage,
            rep.expected_return_pct,
            rep.volatility_pct,
            fmt_opt_f(rep.sharpe, 2),
        ),
    );
    tc.key_metrics = vec![
        ToolMetricBadge::new("Method", rep.method.clone(), "accent"),
        ToolMetricBadge::new("Shrinkage", format!("{:.2}", rep.shrinkage), "neutral"),
        ToolMetricBadge::new("Exp Ret", format!("{:+.2}%", rep.expected_return_pct), ret_tone),
        ToolMetricBadge::new("Vol", format!("{:.2}%", rep.volatility_pct), "neutral"),
        ToolMetricBadge::new("Sharpe", fmt_opt_f(rep.sharpe, 2), "positive"),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec![
            "Asset".to_owned(),
            "Opt Weight %".to_owned(),
            "Risk Share %".to_owned(),
        ],
        rows,
        right_align_cols: vec![1, 2],
        more_rows: None,
    });
    tc.output_json = json!({
        "timeframe": tf.label(),
        "isSynthetic": any_synthetic,
        "dataSource": if any_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    let alloc_summary: Vec<String> = rep
        .weights
        .iter()
        .map(|w| format!("{} {:.1}%", w.label, w.weight * 100.0))
        .collect();
    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "Optimized {} portfolio (Ledoit-Wolf shrinkage {:.2}, {} obs): [{}] · ExpRet {:+.2}% · Vol {:.2}% · Sharpe {}.{}",
            rep.method,
            rep.shrinkage,
            rep.observations,
            alloc_summary.join(", "),
            rep.expected_return_pct,
            rep.volatility_pct,
            fmt_opt_f(rep.sharpe, 2),
            if any_synthetic { " [Synthetic PRNG bars]" } else { "" },
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn parse_wacc_input(val: &Value) -> Option<WaccInput> {
    let rf = get_f64_arg(val, &["riskFreePct", "risk_free_pct"])?;
    let beta = get_f64_arg(val, &["beta"])?;
    let erp = get_f64_arg(val, &["equityRiskPremiumPct", "equity_risk_premium_pct"])?;
    let kd = get_f64_arg(val, &["costOfDebtPct", "cost_of_debt_pct"]).unwrap_or(0.0);
    let tax = get_f64_arg(val, &["taxRatePct", "tax_rate_pct"]).unwrap_or(21.0);
    let eq_val = get_f64_arg(val, &["equityValue", "equity_value"])?;
    let debt_val = get_f64_arg(val, &["debtValue", "debt_value"]).unwrap_or(0.0);
    Some(WaccInput {
        risk_free_pct: rf,
        beta,
        equity_risk_premium_pct: erp,
        cost_of_debt_pct: kd,
        tax_rate_pct: tax,
        equity_value: eq_val,
        debt_value: debt_val,
    })
}

fn exec_compute_dcf_valuation(args: &Value) -> ToolExecResult {
    let flows: Vec<f64> = args
        .get("flows")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    let stages: Vec<DcfStage> = args
        .get("stages")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let years = item.get("years").and_then(Value::as_u64)? as usize;
                    let growth_pct = get_f64_arg(item, &["growthPct", "growth_pct"])?;
                    Some(DcfStage { years, growth_pct })
                })
                .collect()
        })
        .unwrap_or_default();
    let wacc_input = args
        .get("waccInput")
        .or_else(|| args.get("wacc_input"))
        .and_then(parse_wacc_input);

    let input = DcfInput {
        flows,
        base_fcf: get_f64_arg(args, &["baseFcf", "base_fcf"]),
        stages,
        terminal_growth_pct: get_f64_arg(args, &["terminalGrowthPct", "terminal_growth_pct"])
            .unwrap_or(2.5),
        discount_pct: get_f64_arg(args, &["discountPct", "discount_pct"]),
        wacc_input,
        net_debt: get_f64_arg(args, &["netDebt", "net_debt"]).unwrap_or(0.0),
        shares: get_f64_arg(args, &["shares"]),
        market_cap: get_f64_arg(args, &["marketCap", "market_cap"]),
        mid_year: args
            .get("midYear")
            .or_else(|| args.get("mid_year"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };

    let rep = match compute_dcf_valuation(&input) {
        Ok(r) => r,
        Err(e) => return compute_failed_result("DCF Valuation", "tool:compute_dcf_valuation", e),
    };

    let mut columns = vec!["Discount \\ Term g".to_owned()];
    for g in &rep.sensitivity_grid.growth_pcts {
        columns.push(format!("{g:.2}%"));
    }
    let mut rows = Vec::new();
    for (r_idx, dr) in rep.sensitivity_grid.discount_pcts.iter().enumerate() {
        let mut row = vec![format!("{dr:.2}%")];
        for c_idx in 0..rep.sensitivity_grid.growth_pcts.len() {
            let cell = if let Some(ref ps_grid) = rep.sensitivity_grid.per_share_values {
                ps_grid
                    .get(r_idx)
                    .and_then(|r| r.get(c_idx))
                    .and_then(|v| *v)
                    .map_or_else(|| "n/a".to_owned(), |p| format!("${p:.2}"))
            } else {
                rep.sensitivity_grid
                    .equity_values
                    .get(r_idx)
                    .and_then(|r| r.get(c_idx))
                    .and_then(|v| *v)
                    .map_or_else(|| "n/a".to_owned(), format_compact_usd)
            };
            row.push(cell);
        }
        rows.push(row);
    }

    let eq_tone = if rep.equity_value > 0.0 {
        "positive"
    } else {
        "negative"
    };
    let tv_tone = if rep.terminal_heavy_warning {
        "warn"
    } else {
        "neutral"
    };
    let mut badges = vec![
        ToolMetricBadge::new("WACC/r", format!("{:.2}%", rep.discount_pct), "accent"),
        ToolMetricBadge::new("EV", format_compact_usd(rep.enterprise_value), "neutral"),
        ToolMetricBadge::new("Equity", format_compact_usd(rep.equity_value), eq_tone),
    ];
    if let Some(ps) = rep.per_share {
        badges.push(ToolMetricBadge::new("Per Share", format!("${ps:.2}"), "accent"));
    }
    badges.push(ToolMetricBadge::new(
        "TV Share",
        format!("{:.1}%", rep.terminal_share_pct),
        tv_tone,
    ));

    let ps_txt = rep
        .per_share
        .map_or_else(String::new, |p| format!(" · ${p:.2}/sh"));
    let mut tc = TurnToolCall::simple(
        "DCF Intrinsic Valuation",
        "tool:compute_dcf_valuation",
        "completed",
        format!(
            "r={:.2}% g={:.2}% · EV {} · Equity {}{ps_txt}",
            rep.discount_pct,
            rep.terminal_growth_pct,
            format_compact_usd(rep.enterprise_value),
            format_compact_usd(rep.equity_value),
        ),
    );
    tc.key_metrics = badges;
    tc.preview = Some(ToolPreviewTable {
        columns,
        rows,
        right_align_cols: (1..=rep.sensitivity_grid.growth_pcts.len()).collect(),
        more_rows: None,
    });
    tc.output_json = serde_json::to_value(&rep).unwrap_or(Value::Null);

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "DCF Valuation (r={:.2}%, g={:.2}%): PV(Flows) {}, PV(TV) {} ({:.1}% of EV), EV {}, Equity {}{ps_txt}.",
            rep.discount_pct,
            rep.terminal_growth_pct,
            format_compact_usd(rep.present_value_of_flows),
            format_compact_usd(rep.present_value_of_terminal),
            rep.terminal_share_pct,
            format_compact_usd(rep.enterprise_value),
            format_compact_usd(rep.equity_value),
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_eval_calc(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let Some(expr) = get_str_arg(args, &["expression", "expr"]) else {
        return compute_failed_result(
            "Eval Calc",
            "tool:eval_calc",
            "Missing required `expression` string.",
        );
    };

    let mut vars: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut sym_label = String::new();
    if let Ok((inst, _tf, bars, _is_synthetic)) = fetch_bars_for_symbol(engine, args) {
        sym_label = inst.as_str().to_owned();
        if !bars.is_empty() {
            vars.insert("closes".to_owned(), bars.iter().map(|b| b.close).collect());
            vars.insert("highs".to_owned(), bars.iter().map(|b| b.high).collect());
            vars.insert("lows".to_owned(), bars.iter().map(|b| b.low).collect());
            vars.insert("opens".to_owned(), bars.iter().map(|b| b.open).collect());
            vars.insert("volumes".to_owned(), bars.iter().map(|b| b.volume).collect());
        }
    }

    if let Some(obj) = args.get("values").and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(num) = v.as_f64()
                && num.is_finite()
            {
                vars.insert(k.clone(), vec![num]);
            } else if let Some(arr) = v.as_array() {
                let series: Vec<f64> = arr
                    .iter()
                    .filter_map(Value::as_f64)
                    .filter(|x| x.is_finite())
                    .collect();
                vars.insert(k.clone(), series);
            }
        }
    }

    let val = match eval_calc_expression(expr, &vars) {
        Ok(v) => v,
        Err(e) => return compute_failed_result("Eval Calc", "tool:eval_calc", e),
    };

    let formatted = if (val.abs() >= 1_000.0 || val == 0.0) && val.fract().abs() < 1e-9 {
        format!("{val:.2}")
    } else {
        format!("{val:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    };
    let var_names: Vec<String> = vars.keys().cloned().collect();

    let mut tc = TurnToolCall::simple(
        "Eval Quantitative Expression",
        "tool:eval_calc",
        "completed",
        format!("{expr} = {formatted}"),
    );
    tc.key_metrics = vec![
        ToolMetricBadge::new("Result", formatted.clone(), "accent"),
        ToolMetricBadge::new("Vars", format!("{}", var_names.len()), "neutral"),
    ];
    tc.output_json = json!({
        "expression": expr,
        "result": val,
        "symbol": sym_label,
        "variables": var_names,
    });

    ToolExecResult {
        tool_call: tc,
        summary: format!("Evaluated `{expr}` = {formatted}."),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_compute_position_size(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let tech = compute_live_technicals(engine);
    let (sym_short, fallback_close, fallback_atr) = match fetch_bars_for_symbol(engine, args) {
        Ok((inst, _tf, bars, _is_synthetic)) => {
            let st = compute_market_structure(&bars);
            let c = bars.last().map_or(tech.close, |b| b.close);
            (inst.symbol_part().to_owned(), c, st.atr_14)
        }
        Err(_) => (
            tech.sym_short.clone(),
            tech.close,
            tech.atr_14.unwrap_or(tech.close * 0.01),
        ),
    };

    let entry = get_f64_arg(args, &["entryPrice", "entry_price", "entry"]).unwrap_or(fallback_close);
    let default_stop_dist = (fallback_atr * 1.5).max(entry * 0.006);
    let stop = get_f64_arg(args, &["stopPrice", "stop_price", "stop"])
        .unwrap_or_else(|| (entry - default_stop_dist).max(0.01));
    let is_long = stop <= entry;
    let effective_stop_dist = (entry - stop).abs().max(default_stop_dist);
    let target = get_f64_arg(args, &["targetPrice", "target_price", "target"]).unwrap_or_else(|| {
        if is_long {
            entry + effective_stop_dist * 2.5
        } else {
            (entry - effective_stop_dist * 2.5).max(0.01)
        }
    });
    let equity = get_f64_arg(args, &["equity"]).unwrap_or_else(|| tech.paper_equity());
    let risk_pct = get_f64_arg(args, &["riskPct", "risk_pct"]).unwrap_or(1.0);
    let current_heat_pct = get_f64_arg(args, &["currentHeatPct", "current_heat_pct"])
        .unwrap_or((tech.open_positions_count as f64) * 1.0);

    let rep = compute_position_size(entry, stop, target, equity, risk_pct, current_heat_pct);
    let rr_tone = if rep.r_multiple >= 2.0 {
        "positive"
    } else if rep.r_multiple < 1.5 {
        "warn"
    } else {
        "neutral"
    };
    let heat_tone = if rep.heat_within_limit {
        "positive"
    } else {
        "negative"
    };

    let mut tc = TurnToolCall::simple(
        format!("Position Size · {sym_short} ({})", rep.direction.to_uppercase()),
        "tool:compute_position_size",
        "completed",
        format!(
            "{:.4} units · Risk ${:.2} · {:.2}R · Heat {:.1}%",
            rep.units, rep.risk_budget_usd, rep.r_multiple, rep.projected_heat_pct,
        ),
    );
    tc.evidence_id = Some("e5".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new("Units", format!("{:.4}", rep.units), "accent"),
        ToolMetricBadge::new("Risk $", format!("${:.2}", rep.risk_budget_usd), "neutral"),
        ToolMetricBadge::new("R:R", format!("{:.2}R", rep.r_multiple), rr_tone),
        ToolMetricBadge::new("Stop %", format!("{:.2}%", rep.stop_distance_pct), "neutral"),
        ToolMetricBadge::new("Heat", format!("{:.1}%", rep.projected_heat_pct), heat_tone),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec![
            "Sizing Metric".to_owned(),
            "Value".to_owned(),
            "Desk Check".to_owned(),
        ],
        rows: vec![
            vec![
                "Direction".to_owned(),
                rep.direction.to_uppercase(),
                format!("Entry ${:.2}", rep.entry_price),
            ],
            vec![
                "Stop / Target".to_owned(),
                format!("${:.2} / ${:.2}", rep.stop_price, rep.target_price),
                format!("Stop dist {:.2}%", rep.stop_distance_pct),
            ],
            vec![
                "R-Multiple".to_owned(),
                format!("{:.2}R", rep.r_multiple),
                if rep.r_multiple >= 1.5 {
                    "PASS (>=1.5R)".to_owned()
                } else {
                    "WARN (<1.5R)".to_owned()
                },
            ],
            vec![
                "Risk Budget".to_owned(),
                format!("${:.2}", rep.risk_budget_usd),
                format!("{:.2}% of ${:.0}", rep.risk_pct, rep.equity),
            ],
            vec![
                "Units / Notional".to_owned(),
                format!("{:.4} (${:.2})", rep.units, rep.notional_usd),
                format!("Margin {:.1}%", rep.margin_pct),
            ],
            vec![
                "Portfolio Heat".to_owned(),
                format!("{:.1}% -> {:.1}%", rep.current_heat_pct, rep.projected_heat_pct),
                if rep.heat_within_limit {
                    "PASS (<=6.0% cap)".to_owned()
                } else {
                    "BREACH (>6.0% cap)".to_owned()
                },
            ],
        ],
        right_align_cols: vec![1],
        more_rows: None,
    });
    tc.output_json = serde_json::to_value(&rep).unwrap_or(Value::Null);

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "{sym_short} {} sizing: {:.4} units (${:.2} notional, {:.1}% margin) · Entry ${:.2} / Stop ${:.2} ({:.2}%) / Target ${:.2} ({:.2}R) · Risk ${:.2} · Heat {:.1}% ({}).",
            rep.direction.to_uppercase(),
            rep.units,
            rep.notional_usd,
            rep.margin_pct,
            rep.entry_price,
            rep.stop_price,
            rep.stop_distance_pct,
            rep.target_price,
            rep.r_multiple,
            rep.risk_budget_usd,
            rep.projected_heat_pct,
            if rep.heat_within_limit { "PASS" } else { "LIMIT EXCEEDED" },
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_compute_regime_detection(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let (inst, tf, bars, is_synthetic) = match fetch_bars_for_symbol(engine, args) {
        Ok(v) => v,
        Err(e) => {
            return compute_failed_result("Regime Detection", "tool:compute_regime_detection", e);
        }
    };
    let spread_bps = engine.liquidity.nbbo(&inst).ok().map(|n| n.spread_bps);
    let imbalance = engine
        .liquidity
        .consolidated_depth(&inst, 6)
        .ok()
        .map(|d| d.imbalance);
    let rep = compute_regime_detection(&bars, spread_bps, imbalance);
    let sym_short = inst.symbol_part();

    let regime_tone = match rep.regime.as_str() {
        "trending_bull" => "positive",
        "trending_bear" => "negative",
        "exhaustion" | "vol_expansion" => "warn",
        _ => "accent",
    };

    let mut tc = TurnToolCall::simple(
        format!("Regime Detection · {sym_short}"),
        "tool:compute_regime_detection",
        "completed",
        format!(
            "{} ({:.0}%) · ADX {} · Squeeze {}",
            rep.regime,
            rep.confidence,
            fmt_opt_f(rep.adx14, 1),
            if rep.squeeze_active { "ON" } else { "OFF" },
        ),
    );
    tc.evidence_id = Some("e6".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new("Regime", rep.regime.clone(), regime_tone),
        ToolMetricBadge::new("Conf", format!("{:.0}%", rep.confidence), "accent"),
        ToolMetricBadge::new("ADX14", fmt_opt_f(rep.adx14, 1), "neutral"),
        ToolMetricBadge::new("BB BW", fmt_opt_pct(rep.bb_bandwidth_pct), "neutral"),
        ToolMetricBadge::new(
            "Squeeze",
            if rep.squeeze_active { "ACTIVE" } else { "OFF" },
            if rep.squeeze_active { "warn" } else { "neutral" },
        ),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec!["Signal".to_owned(), "Value".to_owned()],
        rows: vec![
            vec!["Regime".to_owned(), rep.regime.clone()],
            vec!["Confidence".to_owned(), format!("{:.1}%", rep.confidence)],
            vec![
                "Squeeze Active".to_owned(),
                if rep.squeeze_active { "YES" } else { "NO" }.to_owned(),
            ],
            vec!["ADX(14)".to_owned(), fmt_opt_f(rep.adx14, 2)],
            vec!["BB Bandwidth".to_owned(), fmt_opt_pct(rep.bb_bandwidth_pct)],
            vec![
                "Vol Ratio (20b/Full)".to_owned(),
                rep.vol_ratio
                    .map_or_else(|| "n/a".to_owned(), |v| format!("{v:.2}x")),
            ],
            vec!["RSI(14)".to_owned(), fmt_opt_f(rep.rsi14, 1)],
            vec![
                "NBBO Spread".to_owned(),
                rep.nbbo_spread_bps
                    .map_or_else(|| "n/a".to_owned(), |s| format!("{s:.2} bps")),
            ],
            vec!["Strategy Family".to_owned(), rep.suggested_strategy_family.clone()],
        ],
        right_align_cols: vec![1],
        more_rows: None,
    });
    tc.output_json = json!({
        "symbol": inst.as_str(),
        "timeframe": tf.label(),
        "isSynthetic": is_synthetic,
        "dataSource": if is_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "{sym_short} ({}) Regime: {} ({:.0}% conf) · ADX14 {} · BB BW {} · Squeeze {} · Strategy: {}.{}",
            tf.label(),
            rep.regime,
            rep.confidence,
            fmt_opt_f(rep.adx14, 1),
            fmt_opt_pct(rep.bb_bandwidth_pct),
            if rep.squeeze_active { "ACTIVE" } else { "off" },
            rep.suggested_strategy_family,
            if is_synthetic { " [Synthetic PRNG bars]" } else { "" },
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_compute_scenario_analysis(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let (inst, tf, bars, is_synthetic) = match fetch_bars_for_symbol(engine, args) {
        Ok(v) => v,
        Err(e) => {
            return compute_failed_result("Scenario Analysis", "tool:compute_scenario_analysis", e);
        }
    };
    let (ppy, rf) = default_periods_and_rf(&inst, tf, args);
    let stop_mult = get_f64_arg(args, &["stopMult", "stop_mult"]).unwrap_or(1.5);
    let target_mult = get_f64_arg(args, &["targetMult", "target_mult"]).unwrap_or(2.5);
    let risk = compute_extended_returns_risk(&bars, ppy, rf);
    let rep = compute_scenario_analysis(&bars, &risk, stop_mult, target_mult);
    let sym_short = inst.symbol_part();

    let skew_tone = if rep.skew_ratio >= 1.2 {
        "positive"
    } else if rep.skew_ratio <= 0.85 {
        "negative"
    } else {
        "accent"
    };

    let mut tc = TurnToolCall::simple(
        format!("Scenario Analysis · {sym_short}"),
        "tool:compute_scenario_analysis",
        "completed",
        format!(
            "Bull ${:.2} / Base ${:.2} / Bear ${:.2} · Skew {:.2}x",
            rep.bull.target_price, rep.base.target_price, rep.bear.target_price, rep.skew_ratio,
        ),
    );
    tc.evidence_id = Some("e7".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new(
            "Bull",
            format!("${:.2} ({:+.1}%)", rep.bull.target_price, rep.bull.implied_move_pct),
            "positive",
        ),
        ToolMetricBadge::new(
            "Base",
            format!("${:.2} ({:+.1}%)", rep.base.target_price, rep.base.implied_move_pct),
            "neutral",
        ),
        ToolMetricBadge::new(
            "Bear",
            format!("${:.2} ({:+.1}%)", rep.bear.target_price, rep.bear.implied_move_pct),
            "negative",
        ),
        ToolMetricBadge::new("Skew", format!("{:.2}x", rep.skew_ratio), skew_tone),
        ToolMetricBadge::new("R:R", format!("{:.2}R", rep.r_multiple), "accent"),
    ];
    tc.preview = Some(ToolPreviewTable {
        columns: vec![
            "Case".to_owned(),
            "Target".to_owned(),
            "Move %".to_owned(),
            "Trigger".to_owned(),
            "Invalidation".to_owned(),
        ],
        rows: vec![
            vec![
                rep.bull.name.clone(),
                format!("${:.2}", rep.bull.target_price),
                format!("{:+.2}%", rep.bull.implied_move_pct),
                rep.bull.trigger.clone(),
                rep.bull.invalidation.clone(),
            ],
            vec![
                rep.base.name.clone(),
                format!("${:.2}", rep.base.target_price),
                format!("{:+.2}%", rep.base.implied_move_pct),
                rep.base.trigger.clone(),
                rep.base.invalidation.clone(),
            ],
            vec![
                rep.bear.name.clone(),
                format!("${:.2}", rep.bear.target_price),
                format!("{:+.2}%", rep.bear.implied_move_pct),
                rep.bear.trigger.clone(),
                rep.bear.invalidation.clone(),
            ],
        ],
        right_align_cols: vec![1, 2],
        more_rows: None,
    });
    tc.output_json = json!({
        "symbol": inst.as_str(),
        "timeframe": tf.label(),
        "isSynthetic": is_synthetic,
        "dataSource": if is_synthetic { "synthetic_prng" } else { "live_cached" },
        "report": rep,
    });

    ToolExecResult {
        tool_call: tc,
        summary: format!(
            "{sym_short} ({}) Scenarios @ ${:.2}: Bull ${:.2} ({:+.2}%) | Base ${:.2} ({:+.2}%) | Bear ${:.2} ({:+.2}%) · Skew {:.2}x · {:.2}R. Pre-mortem: {}{}",
            tf.label(),
            rep.current_price,
            rep.bull.target_price,
            rep.bull.implied_move_pct,
            rep.base.target_price,
            rep.base.implied_move_pct,
            rep.bear.target_price,
            rep.bear.implied_move_pct,
            rep.skew_ratio,
            rep.r_multiple,
            rep.pre_mortem_cause,
            if is_synthetic { " [Synthetic PRNG bars]" } else { "" },
        ),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_get_news(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let symbol = get_str_arg(args, &["symbol"]).map(str::to_owned);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 50) as usize;
    let wants_fetch = args.get("fetch").and_then(Value::as_bool).unwrap_or(false);
    let offline = std::env::var("GALER_OFFLINE_ACP").is_ok();

    if wants_fetch && !offline {
        let fetched = galer_engine::fetch_live_market_news(symbol.as_deref(), limit);
        if !fetched.is_empty() {
            engine.set_live_news(fetched);
        }
    }

    let items: Vec<galer_engine::LiveNewsItem> = match symbol.as_deref() {
        Some(sym) => {
            let matched = engine.live_news_for_symbol(sym);
            if matched.is_empty() {
                engine.live_news().iter().take(limit).cloned().collect()
            } else {
                matched.into_iter().take(limit).cloned().collect()
            }
        }
        None => engine.live_news().iter().take(limit).cloned().collect(),
    };

    let rows: Vec<Vec<String>> = items
        .iter()
        .take(8)
        .map(|n| {
            vec![
                n.published_ago.clone(),
                n.source.clone(),
                n.sentiment.clone(),
                n.title.clone(),
            ]
        })
        .collect();
    let label = symbol.as_deref().unwrap_or("All Markets");
    let mut tc = TurnToolCall::simple(
        format!("Live News · {label}"),
        "markets:news",
        "completed",
        format!("{} headline(s) for {label}", items.len()),
    );
    tc.evidence_id = Some("e4".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new("Headlines", format!("{}", items.len()), "accent"),
        ToolMetricBadge::new("Scope", label.to_owned(), "neutral"),
    ];
    if !rows.is_empty() {
        tc.preview = Some(ToolPreviewTable {
            columns: vec![
                "Age".to_owned(),
                "Source".to_owned(),
                "Tone".to_owned(),
                "Headline".to_owned(),
            ],
            rows,
            right_align_cols: Vec::new(),
            more_rows: items.len().checked_sub(8).filter(|&m| m > 0),
        });
    }
    tc.output_json = json!({
        "symbol": symbol,
        "count": items.len(),
        "items": items,
    });
    let summary = if items.is_empty() {
        format!("No cached live news headlines for {label} yet (call with fetch=true when online).")
    } else {
        let top: Vec<String> = items
            .iter()
            .take(3)
            .map(|n| format!("'{}' ({}, {}) [{}]", n.title, n.source, n.published_ago, n.url))
            .collect();
        format!("{} live news headlines for {label}: {}", items.len(), top.join(" | "))
    };
    ToolExecResult {
        tool_call: tc,
        summary,
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_get_fundamentals(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let inst = match get_str_arg(args, &["symbol"]) {
        Some(raw) => match resolve_instrument_id(engine, raw) {
            Ok(id) => id,
            Err(e) => return compute_failed_result("Get Fundamentals", "markets:fundamentals", e),
        },
        None => match engine.active_symbol() {
            Some(s) => s,
            None => match InstrumentId::new("BINANCE:BTCUSDT") {
                Ok(s) => s,
                Err(e) => {
                    return compute_failed_result(
                        "Get Fundamentals",
                        "markets:fundamentals",
                        e.to_string(),
                    );
                }
            },
        },
    };
    let wants_fetch = args.get("fetch").and_then(Value::as_bool).unwrap_or(false);
    let offline = std::env::var("GALER_OFFLINE_ACP").is_ok();
    if wants_fetch && !offline {
        let fund = galer_engine::fetch_live_fundamentals(&inst);
        engine.set_live_fundamentals(inst.as_str(), fund);
        let mac = galer_engine::fetch_live_macro_snapshot();
        engine.set_live_macro(mac);
    }

    let fund = engine.live_fundamentals_for(inst.as_str()).cloned();
    let macro_snap = engine.live_macro().cloned();
    let asset_class = galer_engine::classify_instrument_asset_class(&inst);

    let mut rows = Vec::new();
    let mut metrics = vec![ToolMetricBadge::new("Class", asset_class, "accent")];
    if let Some(ref f) = fund {
        if let Some(mc) = f.market_cap.filter(|v| *v > 0.0) {
            let txt = format_compact_usd(mc);
            metrics.push(ToolMetricBadge::new("MCap", txt.clone(), "neutral"));
            rows.push(vec!["Market Cap".to_owned(), txt]);
        }
        if let Some(pe) = f.pe_ratio.filter(|v| *v > 0.0) {
            let txt = format!("{pe:.2}");
            metrics.push(ToolMetricBadge::new("P/E", txt.clone(), "neutral"));
            rows.push(vec!["P/E (TTM)".to_owned(), txt]);
        }
        if let Some(eps) = f.eps_ttm {
            rows.push(vec!["EPS (TTM)".to_owned(), format!("${eps:.2}")]);
        }
        if let (Some(lo), Some(hi)) = (f.low_52w, f.high_52w) {
            rows.push(vec!["52W Range".to_owned(), format!("${lo:.2} – ${hi:.2}")]);
        }
        if let Some(fr) = f.funding_rate {
            rows.push(vec!["Funding Rate".to_owned(), format!("{:+.4}%", fr * 100.0)]);
        }
        if let Some(oi) = f.open_interest_usd.filter(|v| *v > 0.0) {
            rows.push(vec!["Open Interest".to_owned(), format_compact_usd(oi)]);
        }
        if let Some(dom) = f.btc_dominance_pct {
            rows.push(vec!["BTC Dominance".to_owned(), format!("{dom:.2}%")]);
        }
        rows.push(vec![
            "Source".to_owned(),
            format!("{} ({})", f.source, if f.live { "live" } else { "cached" }),
        ]);
    }
    if let Some(ref m) = macro_snap {
        rows.push(vec![
            "Macro Regime".to_owned(),
            crate::trading_agents::format_live_macro_line(m),
        ]);
    }

    let detail = fund
        .as_ref()
        .map(crate::trading_agents::format_live_fundamentals_line)
        .unwrap_or_else(|| format!("Fundamentals pending sync for {}", inst.as_str()));
    let mut tc = TurnToolCall::simple(
        format!("Fundamentals · {}", inst.symbol_part()),
        "markets:fundamentals",
        "completed",
        detail.clone(),
    );
    tc.evidence_id = Some("e4".to_owned());
    tc.key_metrics = metrics;
    if !rows.is_empty() {
        tc.preview = Some(ToolPreviewTable {
            columns: vec!["Metric".to_owned(), "Value".to_owned()],
            rows,
            right_align_cols: vec![1],
            more_rows: None,
        });
    }
    tc.output_json = json!({
        "symbol": inst.as_str(),
        "assetClass": asset_class,
        "fundamentals": fund,
        "macro": macro_snap,
    });
    ToolExecResult {
        tool_call: tc,
        summary: format!("Fundamentals for {}: {detail}", inst.as_str()),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_get_economic_calendar(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let impact_filter = get_str_arg(args, &["impact"])
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| s != "all");
    let country_filter = get_str_arg(args, &["country", "currency"])
        .map(|s| s.to_ascii_uppercase())
        .filter(|s| s != "ALL");
    let wants_fetch = args.get("fetch").and_then(Value::as_bool).unwrap_or(false);
    let offline = std::env::var("GALER_OFFLINE_ACP").is_ok();

    if wants_fetch && !offline {
        let fetched = galer_engine::fetch_live_economic_calendar();
        if !fetched.is_empty() {
            engine.set_live_calendar(fetched);
        }
    }

    let events: Vec<galer_engine::LiveEconomicEvent> = engine
        .live_calendar()
        .iter()
        .filter(|ev| {
            impact_filter
                .as_deref()
                .is_none_or(|imp| ev.impact.eq_ignore_ascii_case(imp))
                && country_filter
                    .as_deref()
                    .is_none_or(|cc| ev.country.eq_ignore_ascii_case(cc))
        })
        .cloned()
        .collect();
    let high_count = events
        .iter()
        .filter(|ev| ev.impact.eq_ignore_ascii_case("high"))
        .count();

    let rows: Vec<Vec<String>> = events
        .iter()
        .take(10)
        .map(|ev| {
            vec![
                ev.date_display.clone(),
                ev.country.clone(),
                ev.impact.clone(),
                ev.title.clone(),
                format!(
                    "F:{} P:{}{}",
                    ev.forecast,
                    ev.previous,
                    ev.actual
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map_or_else(String::new, |a| format!(" A:{a}"))
                ),
            ]
        })
        .collect();

    let mut tc = TurnToolCall::simple(
        "Economic Calendar",
        "markets:calendar",
        "completed",
        format!("{} events ({high_count} High-impact)", events.len()),
    );
    tc.evidence_id = Some("e4".to_owned());
    tc.key_metrics = vec![
        ToolMetricBadge::new("Events", format!("{}", events.len()), "accent"),
        ToolMetricBadge::new(
            "High Impact",
            format!("{high_count}"),
            if high_count > 0 { "warn" } else { "neutral" },
        ),
    ];
    if !rows.is_empty() {
        tc.preview = Some(ToolPreviewTable {
            columns: vec![
                "Time".to_owned(),
                "CCY".to_owned(),
                "Impact".to_owned(),
                "Event".to_owned(),
                "Prints".to_owned(),
            ],
            rows,
            right_align_cols: Vec::new(),
            more_rows: events.len().checked_sub(10).filter(|&m| m > 0),
        });
    }
    tc.output_json = json!({
        "count": events.len(),
        "highImpactCount": high_count,
        "events": events,
    });
    let summary = if events.is_empty() {
        "No cached economic calendar events match filter yet (call with fetch=true when online)."
            .to_owned()
    } else {
        let top: Vec<String> = events
            .iter()
            .take(4)
            .map(|e| format!("[{} {}] {} ({} fcst={} prev={})", e.impact, e.country, e.title, e.date_display, e.forecast, e.previous))
            .collect();
        format!(
            "{} macro calendar events ({high_count} High-impact): {}",
            events.len(),
            top.join(" | ")
        )
    };
    ToolExecResult {
        tool_call: tc,
        summary,
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_get_crypto_derivatives(engine: &mut GalerEngine, args: &Value) -> ToolExecResult {
    let inst = match get_str_arg(args, &["symbol"]) {
        Some(raw) => match resolve_instrument_id(engine, raw) {
            Ok(id) => id,
            Err(e) => {
                return compute_failed_result("Crypto Derivatives", "tool:get_crypto_derivatives", e);
            }
        },
        None => match engine.active_symbol() {
            Some(s) => s,
            None => match InstrumentId::new("BINANCE:BTCUSDT") {
                Ok(s) => s,
                Err(e) => {
                    return compute_failed_result(
                        "Crypto Derivatives",
                        "tool:get_crypto_derivatives",
                        e.to_string(),
                    );
                }
            },
        },
    };
    let wants_fetch = args.get("fetch").and_then(Value::as_bool).unwrap_or(false);
    let offline = std::env::var("GALER_OFFLINE_ACP").is_ok();
    if wants_fetch && !offline {
        let snap = galer_engine::fetch_crypto_derivatives(inst.as_str());
        engine.set_live_derivatives(inst.as_str(), snap);
    }

    let snap = engine.live_derivatives_for(inst.as_str()).cloned();
    let fg = engine
        .live_macro()
        .and_then(|m| m.fear_greed_value.map(|v| (v, m.fear_greed_label.clone())));

    let detail = snap
        .as_ref()
        .map(crate::trading_agents::format_live_derivatives_line)
        .unwrap_or_else(|| {
            format!(
                "No cached perpetual futures telemetry for {} yet (call with fetch=true when online).",
                inst.as_str()
            )
        });
    let mut tc = TurnToolCall::simple(
        format!("Crypto Derivatives · {}", inst.symbol_part()),
        "tool:get_crypto_derivatives",
        "completed",
        detail.clone(),
    );
    tc.evidence_id = Some("e3".to_owned());
    if let Some(ref d) = snap {
        tc.key_metrics = vec![
            ToolMetricBadge::new("Funding", format!("{:+.4}%", d.funding_rate * 100.0), "accent"),
            ToolMetricBadge::new("OI", format_compact_usd(d.open_interest_usd), "neutral"),
            ToolMetricBadge::new("L/S", format!("{:.2}", d.long_short_ratio), "neutral"),
        ];
        tc.preview = Some(ToolPreviewTable {
            columns: vec!["Metric".to_owned(), "Value".to_owned()],
            rows: vec![
                vec!["Funding Rate".to_owned(), format!("{:+.4}% ({:+.1}% ann)", d.funding_rate * 100.0, d.annualized_funding_pct)],
                vec!["Open Interest".to_owned(), format!("{} ({:.1} contracts)", format_compact_usd(d.open_interest_usd), d.open_interest)],
                vec!["Long / Short Ratio".to_owned(), format!("{:.2} ({:.1}%L / {:.1}%S)", d.long_short_ratio, d.long_account_pct * 100.0, d.short_account_pct * 100.0)],
                vec!["Mark / Index".to_owned(), format!("${:.2} / ${:.2}", d.mark_price, d.index_price)],
                vec!["Source".to_owned(), d.source.clone()],
            ],
            right_align_cols: vec![1],
            more_rows: None,
        });
    }
    tc.output_json = json!({
        "symbol": inst.as_str(),
        "derivatives": snap,
        "fearAndGreed": fg,
    });
    ToolExecResult {
        tool_call: tc,
        summary: format!("Crypto derivatives for {}: {detail}", inst.as_str()),
        pending_approval: None,
        symbol_changed: false,
        drawings_mutated: false,
    }
}

fn exec_web_fetch(args: &Value) -> ToolExecResult {
    let Some(url) = get_str_arg(args, &["url"]) else {
        return compute_failed_result("WebFetch", "tool:web_fetch", "Missing required 'url' argument.");
    };
    let max_chars = args
        .get("max_chars")
        .or_else(|| args.get("maxChars"))
        .and_then(Value::as_u64)
        .unwrap_or(6_000)
        .clamp(256, 32_000) as usize;

    match galer_engine::web_fetch_url(url, max_chars) {
        Ok(res) => {
            let title_str = res
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(res.final_url.as_str());
            let chars = res.text_excerpt.chars().count();
            let mut tc = TurnToolCall::simple(
                format!("WebFetch · {title_str}"),
                "tool:web_fetch",
                "completed",
                format!("HTTP {} · {chars} chars · {}", res.status, res.final_url),
            );
            tc.evidence_id = Some("e4".to_owned());
            tc.key_metrics = vec![
                ToolMetricBadge::new("HTTP", format!("{}", res.status), "positive"),
                ToolMetricBadge::new("Chars", format!("{chars}"), "neutral"),
            ];
            tc.output_json = serde_json::to_value(&res).unwrap_or_else(|_| json!({ "url": url }));
            let summary = format!(
                "Fetched '{}' ({}) [HTTP {}]:\n{}",
                title_str, res.final_url, res.status, res.text_excerpt
            );
            ToolExecResult {
                tool_call: tc,
                summary,
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
        Err(err) => compute_failed_result("WebFetch", "tool:web_fetch", err),
    }
}

fn exec_web_search(args: &Value) -> ToolExecResult {
    let Some(query) = get_str_arg(args, &["query", "q"]) else {
        return compute_failed_result("WebSearch", "tool:web_search", "Missing required 'query' argument.");
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(6)
        .clamp(1, 12) as usize;

    if std::env::var("GALER_OFFLINE_ACP").is_ok() {
        let mut tc = TurnToolCall::simple(
            format!("WebSearch · {query}"),
            "tool:web_search",
            "completed",
            "Offline ACP mode active (live web search skipped)",
        );
        tc.evidence_id = Some("e4".to_owned());
        tc.key_metrics = vec![
            ToolMetricBadge::new("Mode", "Offline", "warn"),
            ToolMetricBadge::new("Hits", "0", "neutral"),
        ];
        tc.output_json = json!({ "query": query, "hits": [], "offline": true });
        return ToolExecResult {
            tool_call: tc,
            summary: format!("Offline ACP mode active: skipped live web search for '{query}'."),
            pending_approval: None,
            symbol_changed: false,
            drawings_mutated: false,
        };
    }

    match galer_engine::web_search_live(query, limit) {
        Ok(hits) => {
            let rows: Vec<Vec<String>> = hits
                .iter()
                .take(8)
                .map(|h| vec![h.source.clone(), h.title.clone(), h.url.clone()])
                .collect();
            let mut tc = TurnToolCall::simple(
                format!("WebSearch · {query}"),
                "tool:web_search",
                "completed",
                format!("{} live hit(s) for '{query}'", hits.len()),
            );
            tc.evidence_id = Some("e4".to_owned());
            tc.key_metrics = vec![
                ToolMetricBadge::new("Hits", format!("{}", hits.len()), "accent"),
                ToolMetricBadge::new("Query", query.chars().take(24).collect::<String>(), "neutral"),
            ];
            if !rows.is_empty() {
                tc.preview = Some(ToolPreviewTable {
                    columns: vec!["Source".to_owned(), "Title".to_owned(), "URL".to_owned()],
                    rows,
                    right_align_cols: Vec::new(),
                    more_rows: hits.len().checked_sub(8).filter(|&m| m > 0),
                });
            }
            tc.output_json = json!({
                "query": query,
                "count": hits.len(),
                "hits": hits,
            });
            let summary = if hits.is_empty() {
                format!("WebSearch returned 0 hits for '{query}'.")
            } else {
                let top: Vec<String> = hits
                    .iter()
                    .take(4)
                    .map(|h| {
                        if h.snippet.trim().is_empty() {
                            format!("'{}' ({}) — {}", h.title, h.source, h.url)
                        } else {
                            format!("'{}' ({}) — {} [{}]", h.title, h.source, h.snippet, h.url)
                        }
                    })
                    .collect();
                format!("WebSearch ({} hits for '{query}'): {}", hits.len(), top.join(" | "))
            };
            ToolExecResult {
                tool_call: tc,
                summary,
                pending_approval: None,
                symbol_changed: false,
                drawings_mutated: false,
            }
        }
        Err(err) => compute_failed_result("WebSearch", "tool:web_search", err),
    }
}

/// Real algorithmic charting & market-analysis tool planner for local in-process execution or
/// BYOS fallback: computes REAL swing pivots, trendlines, Fibonacci impulse legs, SMC FVG/OB zones,
/// ATR risk-reward setups, indicators, and Pine v6 scripts directly from the live `BarSeries`.
pub fn plan_algorithmic_tools_for_prompt(
    engine: &mut GalerEngine,
    prompt: &str,
) -> Vec<AgentToolCall> {
    let lower = prompt.to_lowercase();
    let tech = compute_live_technicals(engine);
    let bars: Vec<Bar> = engine
        .active_series()
        .map(|s| s.iter().collect())
        .unwrap_or_default();
    let structure = compute_market_structure(&bars);
    let n = bars.len();
    let mut plan = Vec::new();

    let has_draw_word = has_word(&lower, "draw")
        || has_word(&lower, "drawing")
        || has_word(&lower, "drawings");
    let has_mark_word = has_word(&lower, "mark") || has_word(&lower, "marked");

    // 0. Explicit list drawings / remove indicator / explicit price line helpers
    if lower.contains("list") && has_draw_word {
        plan.push(AgentToolCall {
            tool: "list_drawings".to_owned(),
            args: json!({}),
        });
        return plan;
    }

    // 1. Clear drawings intent
    if (lower.contains("clear") || lower.contains("remove") || lower.contains("delete"))
        && (has_draw_word || lower.contains("line") || lower.contains("chart") || has_word(&lower, "all"))
        && !lower.contains("indicator")
    {
        plan.push(AgentToolCall {
            tool: "clear_drawings".to_owned(),
            args: json!({ "all": true }),
        });
        return plan;
    }

    // 1b. Natural or explicit symbol / timeframe switch requested in prompt
    let symbol_aliases: [(&str, &str); 10] = [
        ("btcusdt", "BINANCE:BTCUSDT"),
        ("ethusdt", "BINANCE:ETHUSDT"),
        ("solusdt", "BINANCE:SOLUSDT"),
        ("xrpusdt", "BINANCE:XRPUSDT"),
        ("bnbusdt", "BINANCE:BNBUSDT"),
        ("nvda", "NASDAQ:NVDA"),
        ("aapl", "NASDAQ:AAPL"),
        ("tsla", "NASDAQ:TSLA"),
        ("msft", "NASDAQ:MSFT"),
        ("eurusd", "FX:EURUSD"),
    ];
    let wants_switch = lower.contains("switch")
        || lower.contains("open ")
        || lower.contains("change to")
        || lower.contains("go to")
        || lower.contains("load ");
    let is_multi_symbol_quant = lower.contains("correlat")
        || has_word(&lower, "beta")
        || lower.contains("optimiz")
        || lower.contains("portfolio");
    let mut chart_args = serde_json::Map::new();
    if wants_switch || !is_multi_symbol_quant {
        let mut matched_syms = Vec::new();
        for (needle, full) in symbol_aliases {
            if has_word(&lower, needle) {
                matched_syms.push(full);
            }
        }
        if matched_syms.len() == 1
            && let Some(&full) = matched_syms.first()
            && (wants_switch || !tech.sym.eq_ignore_ascii_case(full))
        {
            chart_args.insert("symbol".to_owned(), json!(full));
        }
    }
    if let Some(req_tf) = detect_requested_timeframe(prompt)
        && (wants_switch || !tech.timeframe.eq_ignore_ascii_case(req_tf))
    {
        chart_args.insert("timeframe".to_owned(), json!(req_tf));
    }
    if !chart_args.is_empty() {
        plan.push(AgentToolCall {
            tool: "set_chart".to_owned(),
            args: Value::Object(chart_args),
        });
    }

    // 2. Requested indicators from full 27-indicator catalog (add or remove)
    let indicator_aliases: [(&str, &str); 20] = [
        ("supertrend", "supertrend"),
        ("ichimoku", "ichimoku"),
        ("psar", "psar"),
        ("parabolic", "psar"),
        ("bollinger", "bb-20"),
        ("keltner", "kc-20"),
        ("donchian", "dc-20"),
        ("atr", "atr-14"),
        ("stoch", "stoch-rsi"),
        ("rsi", "rsi-14"),
        ("macd", "macd"),
        ("adx", "adx-14"),
        ("cci", "cci-20"),
        ("vwap", "vwap"),
        ("obv", "obv"),
        ("cvd", "cvd"),
        ("mfi", "mfi-14"),
        ("fvg", "smc-fvg"),
        ("order block", "smc-ob"),
        ("smc", "smc-swings"),
    ];
    let wants_remove_ind = (lower.contains("remove") || lower.contains("hide") || lower.contains("detach"))
        && lower.contains("indicator");
    let wants_ind_action = lower.contains("add")
        || lower.contains("attach")
        || lower.contains("plot")
        || lower.contains("enable")
        || lower.contains("show")
        || lower.contains("put")
        || lower.contains("with ");
    if wants_remove_ind {
        for meta in library_catalog() {
            if lower.contains(&meta.slug) {
                plan.push(AgentToolCall {
                    tool: "remove_indicator".to_owned(),
                    args: json!({ "slug": meta.slug }),
                });
            }
        }
        for (needle, slug) in indicator_aliases {
            if lower.contains(needle)
                && !plan.iter().any(|c| {
                    c.tool == "remove_indicator"
                        && c.args.get("slug").and_then(Value::as_str) == Some(slug)
                })
            {
                plan.push(AgentToolCall {
                    tool: "remove_indicator".to_owned(),
                    args: json!({ "slug": slug }),
                });
            }
        }
    } else if wants_ind_action {
        for meta in library_catalog() {
            if lower.contains(&meta.slug) {
                plan.push(AgentToolCall {
                    tool: "add_indicator".to_owned(),
                    args: json!({ "slug": meta.slug }),
                });
            }
        }
        for (needle, slug) in indicator_aliases {
            if lower.contains(needle)
                && !plan
                    .iter()
                    .any(|c| c.tool == "add_indicator" && c.args.get("slug").and_then(Value::as_str) == Some(slug))
            {
                plan.push(AgentToolCall {
                    tool: "add_indicator".to_owned(),
                    args: json!({ "slug": slug }),
                });
            }
        }
    }

    // 2b. Explicit price-targeted horizontal line (e.g. "put a line at 46500" or "hline @ 92000")
    let explicit_price = extract_explicit_price(prompt, tech.close);
    let wants_line_word = lower.contains("line")
        || lower.contains("hline")
        || lower.contains("level")
        || lower.contains("support")
        || lower.contains("resistance");
    let mut placed_explicit_line = false;
    if let Some(px) = explicit_price
        && wants_line_word
        && !lower.contains("alert")
    {
        let lbl = if px > tech.close {
            format!("Resistance ({px:.2})")
        } else {
            format!("Support ({px:.2})")
        };
        let col = if px > tech.close {
            0x00F9_5F6B_u64
        } else {
            0x0022_AB94_u64
        };
        plan.push(AgentToolCall {
            tool: "draw_horizontal_line".to_owned(),
            args: json!({
                "price": px,
                "label": lbl,
                "colorHex": col,
            }),
        });
        placed_explicit_line = true;
    }

    let no_draw_opt_out = lower.contains("no draw")
        || lower.contains("don't draw")
        || lower.contains("dont draw")
        || lower.contains("without draw");
    let is_pure_quant_compute = (has_word(&lower, "var")
        || lower.contains("cvar")
        || lower.contains("sharpe")
        || lower.contains("sortino")
        || lower.contains("calmar")
        || has_word(&lower, "beta")
        || has_word(&lower, "alpha")
        || lower.contains("correlat")
        || lower.contains("portfolio")
        || lower.contains("optimiz")
        || lower.contains("risk parity")
        || lower.contains("pre-mortem")
        || lower.contains("scenario analysis")
        || lower.contains("dcf")
        || lower.contains("indicator history")
        || lower.contains("ols slope")
        || lower.contains("position sizing"))
        && !lower.contains("draw")
        && !lower.contains("trend")
        && !lower.contains("next move")
        && !is_buy_sell_consultation(prompt);

    let wants_auto_chart_analysis = !no_draw_opt_out
        && !is_pure_quant_compute
        && (is_buy_sell_consultation(prompt)
            || lower.contains("next move")
            || lower.contains("trend")
            || lower.contains("bias")
            || lower.contains("direction")
            || lower.contains("outlook")
            || lower.contains("forecast")
            || lower.contains("predict")
            || lower.contains("trade idea")
            || lower.contains("chart analysis")
            || (lower.contains("analy") && !lower.contains("scenario") && !lower.contains("backtest")));

    // Auto-clear stale clutter when active chart already has >= 6 drawings on fresh auto-analysis
    let existing_drawings_count = engine
        .active_symbol()
        .map_or(0, |sym| engine.drawings.for_instrument(&sym).len());
    if wants_auto_chart_analysis && existing_drawings_count >= 6 {
        plan.push(AgentToolCall {
            tool: "clear_drawings".to_owned(),
            args: json!({ "all": true }),
        });
    }

    let wants_draw_any = wants_auto_chart_analysis
        || has_draw_word
        || lower.contains("put line")
        || lower.contains("put a line")
        || has_mark_word
        || has_word(&lower, "plot")
        || has_word(&lower, "line")
        || has_word(&lower, "lines")
        || lower.contains("level")
        || lower.contains("support")
        || lower.contains("resistance")
        || lower.contains("trendline")
        || lower.contains("trend line")
        || lower.contains("fib")
        || lower.contains("zone")
        || lower.contains("setup")
        || lower.contains("fvg")
        || lower.contains("order block");

    let wants_sr = !placed_explicit_line
        && (wants_auto_chart_analysis
            || lower.contains("support")
            || lower.contains("resistance")
            || lower.contains("s/r")
            || lower.contains("key level")
            || lower.contains("level")
            || lower.contains("hline")
            || lower.contains("horizontal")
            || lower.contains("put line")
            || lower.contains("put a line")
            || (has_mark_word && lower.contains("chart")));

    let wants_trend = wants_auto_chart_analysis
        || lower.contains("trendline")
        || lower.contains("trend line")
        || lower.contains("channel")
        || (has_draw_word && lower.contains("trend"))
        || (has_mark_word && lower.contains("chart"));

    let wants_fib = lower.contains("fib") || lower.contains("retracement");
    let wants_zone = wants_auto_chart_analysis
        || lower.contains("zone")
        || lower.contains("fvg")
        || lower.contains("order block")
        || lower.contains("supply")
        || lower.contains("demand");
    let wants_setup = wants_auto_chart_analysis
        || lower.contains("setup")
        || lower.contains("long position")
        || lower.contains("short position")
        || lower.contains("risk reward")
        || lower.contains("entry")
        || lower.contains("trade plan");
    let wants_callout = lower.contains("callout") || lower.contains("annotate") || lower.contains("note on chart");

    // 3. Support & Resistance Horizontal Lines computed from real swing pivots!
    if wants_sr || (wants_draw_any && !placed_explicit_line && !wants_trend && !wants_fib && !wants_zone && !wants_setup && plan.is_empty()) {
        if let Some(res_pt) = structure
            .swing_highs
            .iter()
            .rev()
            .find(|p| p.price >= tech.close * 0.999)
            .copied()
            .or(structure.period_high)
        {
            plan.push(AgentToolCall {
                tool: "draw_horizontal_line".to_owned(),
                args: json!({
                    "price": res_pt.price,
                    "label": format!("Resistance ({:.2})", res_pt.price),
                    "colorHex": 0x00F9_5F6B_u64,
                }),
            });
        }
        if let Some(sup_pt) = structure
            .swing_lows
            .iter()
            .rev()
            .find(|p| p.price <= tech.close * 1.001)
            .copied()
            .or(structure.period_low)
        {
            plan.push(AgentToolCall {
                tool: "draw_horizontal_line".to_owned(),
                args: json!({
                    "price": sup_pt.price,
                    "label": format!("Support ({:.2})", sup_pt.price),
                    "colorHex": 0x0022_AB94_u64,
                }),
            });
        }
    }

    // 4. Pivot-to-Pivot Trendline (connects two real swing lows in bull regime or swing highs in bear!)
    if wants_trend {
        let bull = tech.supertrend_bullish.unwrap_or(true);
        let pair = if bull && structure.swing_lows.len() >= 2 {
            let b = structure.swing_lows.last().copied();
            let a = structure
                .swing_lows
                .get(structure.swing_lows.len().saturating_sub(2))
                .copied();
            a.zip(b)
        } else if !bull && structure.swing_highs.len() >= 2 {
            let b = structure.swing_highs.last().copied();
            let a = structure
                .swing_highs
                .get(structure.swing_highs.len().saturating_sub(2))
                .copied();
            a.zip(b)
        } else {
            structure.period_low.zip(structure.period_high)
        };
        if let Some((a, b)) = pair {
            let (first, second) = if a.bar_index <= b.bar_index {
                (a, b)
            } else {
                (b, a)
            };
            let kind = if lower.contains("channel") {
                "parallel-channel"
            } else {
                "trendline"
            };
            plan.push(AgentToolCall {
                tool: "draw_trendline".to_owned(),
                args: json!({
                    "fromBarOffset": first.bars_ago,
                    "fromPrice": first.price,
                    "toBarOffset": second.bars_ago,
                    "toPrice": second.price,
                    "kind": kind,
                    "label": if bull { "Rising Support Trendline" } else { "Descending Resistance" },
                    "colorHex": 0x0038_C0FD_u64,
                }),
            });
        }
    }

    // 5. Fibonacci Retracement across real recent swing impulse leg!
    if wants_fib
        && let (Some(lo), Some(hi)) = (structure.period_low, structure.period_high)
    {
        let (start, end) = if lo.bar_index <= hi.bar_index {
            (lo, hi)
        } else {
            (hi, lo)
        };
        plan.push(AgentToolCall {
            tool: "draw_fib_retracement".to_owned(),
            args: json!({
                "fromBarOffset": start.bars_ago,
                "fromPrice": start.price,
                "toBarOffset": end.bars_ago,
                "toPrice": end.price,
                "extension": lower.contains("ext"),
                "label": "Swing Impulse Fib",
                "colorHex": 0x00F5_9E0B_u64,
            }),
        });
    }

    // Align SMC zone & 2.5R setup box direction + exact SL/TP with the TradingAgents AI Decision
    let committee_align = if wants_zone || wants_setup {
        Some(crate::trading_agents::run_trading_agents_committee(
            engine,
            prompt,
            RuntimePermissionMode::PlanOnly,
        ))
    } else {
        None
    };
    let ai_bull_bias = committee_align.as_ref().map_or_else(
        || tech.supertrend_bullish.unwrap_or(true),
        |c| match c.rating {
            crate::trading_agents::InstitutionalRating::Buy
            | crate::trading_agents::InstitutionalRating::Overweight => true,
            crate::trading_agents::InstitutionalRating::Sell
            | crate::trading_agents::InstitutionalRating::Underweight => false,
            crate::trading_agents::InstitutionalRating::Hold => {
                tech.supertrend_bullish.unwrap_or(true)
            }
        },
    );

    // 6. Real SMC Fair Value Gap or Institutional Order Block Zone!
    if wants_zone {
        let bull = if lower.contains("short") || lower.contains("supply") {
            false
        } else if lower.contains("long") || lower.contains("demand") {
            true
        } else {
            ai_bull_bias
        };
        if lower.contains("fvg") {
            let fvg_pick = if bull {
                structure.bull_fvg.or(structure.bear_fvg)
            } else {
                structure.bear_fvg.or(structure.bull_fvg)
            };
            if let Some((idx, hi, lo)) = fvg_pick {
                let ago = n.saturating_sub(1).saturating_sub(idx);
                plan.push(AgentToolCall {
                    tool: "draw_zone".to_owned(),
                    args: json!({
                        "kind": "fvg",
                        "fromBarOffset": ago,
                        "toBarOffset": 0,
                        "high": hi,
                        "low": lo,
                        "label": "Active FVG",
                        "colorHex": if bull { 0x0022_AB94_u64 } else { 0x00F9_5F6B_u64 },
                    }),
                });
            }
        } else {
            let ob_pick = if bull {
                structure.bull_ob.or(structure.bear_ob)
            } else {
                structure.bear_ob.or(structure.bull_ob)
            };
            let zone_coords = ob_pick.or_else(|| {
                let pivot = if bull {
                    structure.swing_lows.last().copied().or(structure.period_low)
                } else {
                    structure.swing_highs.last().copied().or(structure.period_high)
                };
                pivot.map(|p| {
                    let half = (structure.atr_14 * 0.45).max(tech.close * 0.002);
                    (p.bar_index, p.price + half, (p.price - half).max(0.01))
                })
            });
            if let Some((idx, hi, lo)) = zone_coords {
                let ago = n.saturating_sub(1).saturating_sub(idx);
                plan.push(AgentToolCall {
                    tool: "draw_zone".to_owned(),
                    args: json!({
                        "kind": "order-block",
                        "fromBarOffset": ago,
                        "toBarOffset": 0,
                        "high": hi,
                        "low": lo,
                        "label": if bull { "Demand Order Block" } else { "Supply Order Block" },
                        "colorHex": if bull { 0x0022_AB94_u64 } else { 0x00F9_5F6B_u64 },
                    }),
                });
            }
        }
    }

    // 7. Real ATR-derived Long/Short Risk-Reward Setup Position Box (synced 1:1 with AI Decision)!
    if wants_setup {
        let is_short = if lower.contains("short") {
            true
        } else if lower.contains("long") {
            false
        } else {
            !ai_bull_bias
        };
        let entry = tech.close;
        let stop_dist = committee_align.as_ref().map_or_else(
            || (structure.atr_14 * 1.5).max(entry * 0.005).max(0.01),
            |c| c.atr_stop_dist.max(entry * 0.005).max(0.01),
        );
        let tp_dist = stop_dist * 2.5;
        let (target, stop) = if is_short {
            ((entry - tp_dist).max(0.01), entry + stop_dist)
        } else {
            (entry + tp_dist, (entry - stop_dist).max(0.01))
        };
        plan.push(AgentToolCall {
            tool: "draw_position".to_owned(),
            args: json!({
                "direction": if is_short { "short" } else { "long" },
                "entryBarOffset": 10,
                "endBarOffset": 0,
                "entryPrice": entry,
                "targetPrice": target,
                "stopPrice": stop,
                "label": if is_short { "AI SELL 2.5R Setup" } else { "AI BUY 2.5R Setup" },
            }),
        });
    }

    // 8. Chart Callout / Annotation
    if wants_callout {
        plan.push(AgentToolCall {
            tool: "draw_annotation".to_owned(),
            args: json!({
                "kind": "callout",
                "barOffset": 2,
                "price": tech.close,
                "label": format!("{} · {}", tech.supertrend_bias(), tech.ema_alignment()),
            }),
        });
    }

    // 9. Backtest / Pine Script v6 execution
    if lower.contains("backtest") || lower.contains("pine") {
        plan.push(AgentToolCall {
            tool: "run_pine_script".to_owned(),
            args: json!({}),
        });
    }

    // 10. Live Price Alert creation
    if lower.contains("alert") {
        let px = explicit_price.unwrap_or(tech.close * 1.005);
        let cond = if px >= tech.close {
            "crosses-up"
        } else {
            "crosses-down"
        };
        plan.push(AgentToolCall {
            tool: "create_alert".to_owned(),
            args: json!({
                "price": px,
                "condition": cond,
                "title": format!("{} Desk Alert @ {:.2}", tech.sym_short, px),
            }),
        });
    }

    // 10b. Quantitative compute tool routing (read-only institutional TradingAgents compute)
    let mentioned_symbols: Vec<String> = {
        let mut syms = Vec::new();
        let quant_aliases: [(&str, &str); 14] = [
            ("btcusdt", "BINANCE:BTCUSDT"),
            ("btc", "BINANCE:BTCUSDT"),
            ("ethusdt", "BINANCE:ETHUSDT"),
            ("eth", "BINANCE:ETHUSDT"),
            ("solusdt", "BINANCE:SOLUSDT"),
            ("sol", "BINANCE:SOLUSDT"),
            ("xrpusdt", "BINANCE:XRPUSDT"),
            ("bnbusdt", "BINANCE:BNBUSDT"),
            ("nvda", "NASDAQ:NVDA"),
            ("aapl", "NASDAQ:AAPL"),
            ("tsla", "NASDAQ:TSLA"),
            ("msft", "NASDAQ:MSFT"),
            ("qqq", "NASDAQ:QQQ"),
            ("spy", "NYSE:SPY"),
        ];
        for (needle, full) in quant_aliases {
            if has_word(&lower, needle) && !syms.iter().any(|s| s == full) {
                syms.push(full.to_owned());
            }
        }
        syms
    };

    let wants_returns_risk = has_word(&lower, "var")
        || lower.contains("cvar")
        || lower.contains("expected shortfall")
        || lower.contains("drawdown")
        || lower.contains("sharpe")
        || lower.contains("sortino")
        || lower.contains("calmar")
        || (has_word(&lower, "risk")
            && !lower.contains("risk parity")
            && !lower.contains("risk reward")
            && !lower.contains("risk-reward"));
    if wants_returns_risk {
        plan.push(AgentToolCall {
            tool: "compute_returns_risk".to_owned(),
            args: json!({}),
        });
    }

    let wants_regime = lower.contains("regime")
        || lower.contains("squeeze")
        || lower.contains("vol expansion")
        || lower.contains("compression");
    if wants_regime {
        plan.push(AgentToolCall {
            tool: "compute_regime_detection".to_owned(),
            args: json!({}),
        });
    }

    let wants_beta = has_word(&lower, "beta")
        || has_word(&lower, "alpha")
        || lower.contains("jensen")
        || lower.contains("tracking error")
        || lower.contains("information ratio");
    if wants_beta {
        let mut beta_args = serde_json::Map::new();
        if let Some(first) = mentioned_symbols.first() {
            beta_args.insert("symbol".to_owned(), json!(first));
        }
        if let Some(second) = mentioned_symbols.get(1) {
            beta_args.insert("benchmark".to_owned(), json!(second));
        }
        plan.push(AgentToolCall {
            tool: "compute_beta_alpha".to_owned(),
            args: Value::Object(beta_args),
        });
    }

    let wants_corr = lower.contains("correlat")
        || lower.contains("corr matrix")
        || lower.contains("pairwise");
    if wants_corr {
        let corr_args = if mentioned_symbols.len() >= 2 {
            json!({ "symbols": mentioned_symbols })
        } else {
            json!({})
        };
        plan.push(AgentToolCall {
            tool: "compute_correlation".to_owned(),
            args: corr_args,
        });
    }

    let wants_scenario = lower.contains("scenario")
        || has_word(&lower, "bull")
        || has_word(&lower, "bear")
        || lower.contains("pre-mortem")
        || lower.contains("premortem")
        || lower.contains("skew");
    if wants_scenario {
        plan.push(AgentToolCall {
            tool: "compute_scenario_analysis".to_owned(),
            args: json!({}),
        });
    }

    let wants_sizing = lower.contains("sizing")
        || lower.contains("position size")
        || lower.contains("portfolio heat")
        || (has_word(&lower, "size")
            && (has_word(&lower, "position")
                || has_word(&lower, "trade")
                || has_word(&lower, "risk")));
    if wants_sizing {
        plan.push(AgentToolCall {
            tool: "compute_position_size".to_owned(),
            args: json!({}),
        });
    }

    let wants_portfolio_risk = lower.contains("portfolio risk")
        || lower.contains("variance share")
        || lower.contains("effective n")
        || (lower.contains("portfolio") && has_word(&lower, "risk"));
    if wants_portfolio_risk {
        plan.push(AgentToolCall {
            tool: "compute_portfolio_risk".to_owned(),
            args: json!({}),
        });
    }

    let wants_optimize = lower.contains("optimiz")
        || lower.contains("portfolio")
        || lower.contains("risk parity")
        || lower.contains("min variance")
        || lower.contains("minimum variance")
        || lower.contains("max sharpe")
        || lower.contains("rebalanc");
    if wants_optimize {
        let method = if lower.contains("risk parity") || has_word(&lower, "erc") {
            "risk_parity"
        } else if lower.contains("max sharpe") || lower.contains("tangency") {
            "max_sharpe"
        } else {
            "min_variance"
        };
        let mut opt_args = serde_json::Map::new();
        opt_args.insert("method".to_owned(), json!(method));
        if mentioned_symbols.len() >= 2 {
            opt_args.insert("symbols".to_owned(), json!(mentioned_symbols));
        }
        plan.push(AgentToolCall {
            tool: "optimize_portfolio".to_owned(),
            args: Value::Object(opt_args),
        });
    }

    let wants_ind_history = lower.contains("crossing")
        || lower.contains("crossover")
        || lower.contains("crosses")
        || lower.contains("indicator history")
        || lower.contains("slopes")
        || lower.contains("z-score")
        || lower.contains("zscore")
        || lower.contains("roc12")
        || lower.contains("stochastic");
    if wants_ind_history {
        plan.push(AgentToolCall {
            tool: "compute_indicators_history".to_owned(),
            args: json!({}),
        });
    }

    // 11. Automatically append `capture_chart_snapshot` whenever the prompt draws on the chart
    // OR explicitly requests a snapshot / visual chart analysis!
    let drew_on_chart = plan.iter().any(|c| {
        matches!(
            c.tool.as_str(),
            "draw_horizontal_line"
                | "draw_trendline"
                | "draw_fib_retracement"
                | "draw_zone"
                | "draw_position"
                | "draw_annotation"
        )
    });
    let wants_snapshot_or_analysis = lower.contains("snapshot")
        || lower.contains("screenshot")
        || lower.contains("capture")
        || lower.contains("analy");
    if (drew_on_chart || wants_snapshot_or_analysis)
        && !plan.iter().any(|c| c.tool == "capture_chart_snapshot")
    {
        let reason = if drew_on_chart {
            format!("Verify chart drawings on {} ({})", tech.sym_short, tech.timeframe)
        } else {
            format!("Visual chart analysis snapshot for {} ({})", tech.sym_short, tech.timeframe)
        };
        plan.push(AgentToolCall {
            tool: "capture_chart_snapshot".to_owned(),
            args: json!({ "reason": reason }),
        });
    }

    plan
}

fn has_word(lower: &str, word: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .any(|tok| tok == word)
}

fn extract_explicit_price(prompt: &str, reference_price: f64) -> Option<f64> {
    if reference_price <= 0.0 {
        return None;
    }
    let lo = reference_price * 0.25;
    let hi = reference_price * 3.0;
    for raw_tok in prompt.split_whitespace() {
        let cleaned: String = raw_tok
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(val) = cleaned.parse::<f64>()
            && val.is_finite()
            && val >= lo
            && val <= hi
        {
            return Some(val);
        }
    }
    None
}

/// Synthesizes a sharp, institutional `TauricResearch/TradingAgents` Desk Verdict grounded 100%
/// in live chart data, `[e1]..[e5]` evidence citations, 95% VaR/CVaR/Sortino, Bull/Base/Bear
/// Devil's Advocate review, and executed live chart tools.
pub fn synthesize_expert_trader_desk_brief(
    engine: &mut GalerEngine,
    executed: &[ToolExecResult],
    perm: RuntimePermissionMode,
) -> String {
    let report = crate::trading_agents::run_trading_agents_committee(
        engine,
        "Full technical, risk, and scenario desk analysis",
        perm,
    );
    let mut out = report.executive_synthesis;
    let tool_summary = summarize_executed_tools(executed);
    if !tool_summary.is_empty() {
        out.push_str("\n\nChart & Desk Tools Executed:\n");
        out.push_str(&tool_summary);
    }
    out
}

/// Formats a compact, scannable summary of executed live chart/market tools (no raw IDs or paths).
pub fn summarize_executed_tools(results: &[ToolExecResult]) -> String {
    let items: Vec<String> = results
        .iter()
        .filter(|r| !r.summary.trim().is_empty())
        .map(|r| {
            let title = r.tool_call.title.trim();
            if !title.is_empty() {
                title.to_owned()
            } else {
                r.summary.trim().to_owned()
            }
        })
        .collect();
    items.join(" · ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn extracts_galer_tools_json_blocks_and_cleans_prose() {
        let llm_reply = r#"
Here is the live BTCUSDT breakdown based on swing structure.

```galer-tools
[
  {"tool": "draw_horizontal_line", "args": {"price": 46200.0, "label": "Resistance"}},
  {"tool": "draw_trendline", "args": {"fromBarOffset": 30, "fromPrice": 44100.0, "toBarOffset": 2, "toPrice": 45600.0, "kind": "trendline", "label": "Support TL"}},
  {"tool": "add_indicator", "args": {"slug": "supertrend"}}
]
```

Momentum favors continuation above $45,600.
"#;
        let (prose, calls) = extract_tool_calls_from_reply(llm_reply);
        assert_eq!(calls.len(), 3);
        assert_eq!(calls.first().unwrap().tool, "draw_horizontal_line");
        assert_eq!(calls.get(1).unwrap().tool, "draw_trendline");
        assert_eq!(calls.get(2).unwrap().tool, "add_indicator");
        assert!(prose.contains("Momentum favors continuation"));
        assert!(!prose.contains("galer-tools"));
    }

    #[test]
    fn executes_all_chart_drawing_and_analysis_tools_live_on_engine() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let initial_drw = engine.drawings.objects.len();

        let calls = vec![
            AgentToolCall {
                tool: "draw_horizontal_line".to_owned(),
                args: json!({ "price": 95_200.0, "label": "Key Resistance" }),
            },
            AgentToolCall {
                tool: "draw_trendline".to_owned(),
                args: json!({ "fromBarOffset": 40, "fromPrice": 91_000.0, "toBarOffset": 3, "toPrice": 94_500.0, "kind": "trendline", "label": "Bull TL" }),
            },
            AgentToolCall {
                tool: "draw_fib_retracement".to_owned(),
                args: json!({ "fromBarOffset": 50, "fromPrice": 90_000.0, "toBarOffset": 5, "toPrice": 95_500.0, "label": "Swing Fib" }),
            },
            AgentToolCall {
                tool: "draw_zone".to_owned(),
                args: json!({ "kind": "order-block", "fromBarOffset": 20, "toBarOffset": 0, "high": 93_800.0, "low": 93_200.0, "label": "Demand OB" }),
            },
            AgentToolCall {
                tool: "draw_position".to_owned(),
                args: json!({ "direction": "long", "entryPrice": 94_500.0, "targetPrice": 97_000.0, "stopPrice": 93_400.0, "label": "Long 2.2R" }),
            },
            AgentToolCall {
                tool: "add_indicator".to_owned(),
                args: json!({ "slug": "macd" }),
            },
        ];

        for call in &calls {
            let res = execute_tool_call(&mut engine, call, RuntimePermissionMode::ApprovalRequired);
            assert_eq!(res.tool_call.status, "completed", "tool {} failed: {}", call.tool, res.summary);
        }

        // 4 drawings + 1 position + 1 auto SL line = 6 new drawings on active chart!
        assert!(engine.drawings.objects.len() >= initial_drw + 6);
        assert!(
            engine
                .workspace
                .active_cell()
                .unwrap()
                .indicators
                .iter()
                .any(|s| s == "macd")
        );

        // Order placement in Supervised mode pauses cleanly with PendingApproval!
        let order_res = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "place_order".to_owned(),
                args: json!({ "side": "buy", "quantity": 0.25, "orderType": "limit", "limitPrice": 93_500.0 }),
            },
            RuntimePermissionMode::ApprovalRequired,
        );
        assert!(order_res.pending_approval.is_some());

        // Clear all drawings works cleanly
        let clr = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "clear_drawings".to_owned(),
                args: json!({ "all": true }),
            },
            RuntimePermissionMode::ApprovalRequired,
        );
        assert!(clr.drawings_mutated);
        assert!(
            engine
                .drawings
                .for_instrument(&engine.active_symbol().unwrap())
                .is_empty()
        );
    }

    #[test]
    fn algorithmic_planner_draws_real_sr_trendline_fib_and_setup_from_live_bars() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let plan = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Analyze BTCUSDT and mark support resistance, draw trendline, fib retracement, order block zone, and long setup",
        );
        let names: Vec<&str> = plan.iter().map(|c| c.tool.as_str()).collect();
        assert!(names.contains(&"draw_horizontal_line"), "got {names:?}");
        assert!(names.contains(&"draw_trendline"), "got {names:?}");
        assert!(names.contains(&"draw_fib_retracement"), "got {names:?}");
        assert!(names.contains(&"draw_zone"), "got {names:?}");
        assert!(names.contains(&"draw_position"), "got {names:?}");
        assert!(names.contains(&"capture_chart_snapshot"), "got {names:?}");

        let mut saw_snapshot = false;
        for call in &plan {
            let res = execute_tool_call(&mut engine, call, RuntimePermissionMode::ApprovalRequired);
            assert_eq!(res.tool_call.status, "completed");
            assert_eq!(res.tool_call.tool_name, call.tool);
            if call.tool == "capture_chart_snapshot" {
                assert_eq!(res.tool_call.category, ToolCategory::Snapshot);
                let snap = res.tool_call.snapshot.as_ref().unwrap();
                assert!(!snap.rendered);
                assert_eq!(snap.width, 1280);
                assert_eq!(snap.height, 720);
                assert!(snap.drawings_count >= 5);
                assert!(snap.price_max > snap.price_min);
                saw_snapshot = true;
            }
        }
        assert!(saw_snapshot);
        assert!(engine.drawings.objects.len() >= 5);
    }

    #[test]
    fn snapshot_skill_and_plan_tools_work_in_plan_only_and_auto_edits_gates_orders() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        assert_eq!(tool_definitions_json().as_array().unwrap().len(), 42);

        // capture_chart_snapshot must succeed even in PlanOnly mode!
        let snap_res = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "capture_chart_snapshot".to_owned(),
                args: json!({ "reason": "Plan-only inspection" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(snap_res.tool_call.status, "completed");
        assert_eq!(snap_res.tool_call.category, ToolCategory::Snapshot);
        assert!(snap_res.tool_call.snapshot.is_some());
        assert!(!snap_res.tool_call.key_metrics.is_empty());

        // use_skill & update_plan execute in Control category
        let sk_res = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "use_skill".to_owned(),
                args: json!({ "skill": "technical-analysis" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(sk_res.tool_call.status, "completed");
        assert_eq!(sk_res.tool_call.category, ToolCategory::Control);

        let plan_res = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "update_plan".to_owned(),
                args: json!({
                    "title": "Desk Plan",
                    "steps": [
                        { "title": "Inspect structure", "status": "completed" },
                        { "title": "Mark key levels", "status": "in_progress" }
                    ]
                }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(plan_res.tool_call.status, "completed");
        assert_eq!(plan_res.tool_call.category, ToolCategory::Control);
        assert!(plan_res.tool_call.preview.is_some());

        // AutoAcceptEdits allows chart drawing but still requires approval for place_order!
        let draw_res = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "draw_horizontal_line".to_owned(),
                args: json!({ "price": 95_000.0, "label": "Auto-Edits Res" }),
            },
            RuntimePermissionMode::AutoAcceptEdits,
        );
        assert_eq!(draw_res.tool_call.status, "completed");
        assert!(draw_res.drawings_mutated);

        let ord_res = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "place_order".to_owned(),
                args: json!({ "side": "buy", "quantity": 0.25 }),
            },
            RuntimePermissionMode::AutoAcceptEdits,
        );
        assert_eq!(ord_res.tool_call.status, "awaiting_approval");
        assert!(ord_res.pending_approval.is_some());
    }

    #[test]
    fn all_38_tools_registered_and_listed_in_byos_context() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let defs = tool_definitions_json();
        let arr = defs.as_array().unwrap();
        assert_eq!(arr.len(), 42);

        let names: Vec<&str> = arr
            .iter()
            .map(|t| t.get("name").and_then(Value::as_str).unwrap())
            .collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 42, "duplicate tool names in registry");

        for required in [
            "get_news",
            "get_fundamentals",
            "get_economic_calendar",
            "get_crypto_derivatives",
            "web_fetch",
            "web_search",
        ] {
            assert!(names.contains(&required), "missing tool `{required}`");
        }

        let ctx = build_byos_tool_context_for_prompt(
            &mut engine,
            "Full risk and scenario desk review",
            RuntimePermissionMode::PlanOnly,
        );
        for name in &names {
            assert!(
                ctx.contains(name),
                "BYOS tool context missing tool `{name}`"
            );
        }
    }

    #[test]
    fn executes_all_11_compute_tools_in_plan_only_and_full_access() {
        let mut engine = GalerEngine::new_seeded().unwrap();

        // 1. compute_returns_risk
        let rr = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_returns_risk".to_owned(),
                args: json!({ "symbol": "BINANCE:BTCUSDT" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(rr.tool_call.status, "completed");
        assert_eq!(rr.tool_call.category, ToolCategory::Compute);
        assert!(rr.pending_approval.is_none());
        assert!(!rr.drawings_mutated);
        assert!(!rr.tool_call.key_metrics.is_empty());
        let rr_tbl = rr.tool_call.preview.as_ref().unwrap();
        assert_eq!(rr_tbl.rows.len(), 12);
        assert!(rr.tool_call.output_json.get("report").is_some());

        // 2. compute_beta_alpha (default benchmark for alt -> BTCUSDT, BTC -> ETHUSDT)
        let ba = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_beta_alpha".to_owned(),
                args: json!({ "symbol": "BINANCE:SOLUSDT" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(ba.tool_call.status, "completed");
        assert_eq!(ba.tool_call.category, ToolCategory::Compute);
        assert_eq!(
            ba.tool_call.output_json.get("benchmark").and_then(Value::as_str),
            Some("BINANCE:BTCUSDT")
        );
        assert!(ba.tool_call.output_json.pointer("/report/beta").is_some());
        assert!(ba.tool_call.preview.is_some());

        // 3. compute_correlation
        let corr = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_correlation".to_owned(),
                args: json!({
                    "symbols": ["BINANCE:BTCUSDT", "BINANCE:ETHUSDT", "NASDAQ:QQQ"],
                    "ofReturns": true
                }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(corr.tool_call.status, "completed");
        assert_eq!(corr.tool_call.category, ToolCategory::Compute);
        let corr_tbl = corr.tool_call.preview.as_ref().unwrap();
        assert_eq!(corr_tbl.rows.len(), 3);
        assert_eq!(corr_tbl.columns.len(), 4);

        // 4. compute_indicators_history
        let ind = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_indicators_history".to_owned(),
                args: json!({ "lookbackBars": 40 }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(ind.tool_call.status, "completed");
        assert_eq!(ind.tool_call.category, ToolCategory::Compute);
        assert!(ind.tool_call.preview.is_some());
        assert!(ind.tool_call.output_json.pointer("/report/lines").and_then(Value::as_array).is_some_and(|a| a.len() >= 10));
        assert_eq!(
            ind.tool_call
                .output_json
                .pointer("/report/crossings")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(9)
        );

        // 5. compute_portfolio_risk (explicit holdings)
        let pr = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_portfolio_risk".to_owned(),
                args: json!({
                    "holdings": [
                        { "symbol": "BINANCE:BTCUSDT", "weight": 0.5 },
                        { "symbol": "BINANCE:ETHUSDT", "weight": 0.3 },
                        { "symbol": "NASDAQ:QQQ", "weight": 0.2 }
                    ]
                }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(pr.tool_call.status, "completed");
        assert_eq!(pr.tool_call.category, ToolCategory::Compute);
        assert_eq!(
            pr.tool_call.output_json.get("source").and_then(Value::as_str),
            Some("explicit_holdings")
        );
        assert_eq!(pr.tool_call.preview.as_ref().unwrap().rows.len(), 3);

        // 5b. compute_portfolio_risk picks up open paper positions when holdings omitted!
        let _ = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "place_order".to_owned(),
                args: json!({ "side": "buy", "quantity": 0.25 }),
            },
            RuntimePermissionMode::FullAccess,
        );
        let pr_open = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_portfolio_risk".to_owned(),
                args: json!({}),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(pr_open.tool_call.status, "completed");
        assert_eq!(
            pr_open.tool_call.output_json.get("source").and_then(Value::as_str),
            Some("open_paper_positions")
        );

        // 6. optimize_portfolio (min_variance & risk_parity)
        let opt_mv = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "optimize_portfolio".to_owned(),
                args: json!({
                    "symbols": ["BINANCE:BTCUSDT", "BINANCE:ETHUSDT", "BINANCE:SOLUSDT"],
                    "method": "min_variance",
                    "maxWeight": 0.6
                }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(opt_mv.tool_call.status, "completed");
        assert_eq!(opt_mv.tool_call.category, ToolCategory::Compute);
        assert_eq!(opt_mv.tool_call.preview.as_ref().unwrap().rows.len(), 3);

        let opt_rp = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "optimize_portfolio".to_owned(),
                args: json!({
                    "symbols": ["BINANCE:BTCUSDT", "BINANCE:ETHUSDT", "NASDAQ:QQQ"],
                    "method": "risk_parity"
                }),
            },
            RuntimePermissionMode::ApprovalRequired,
        );
        assert_eq!(opt_rp.tool_call.status, "completed");
        assert_eq!(opt_rp.tool_call.category, ToolCategory::Compute);

        // 7. compute_dcf_valuation (with CAPM WACC + 3x3 sensitivity grid)
        let dcf = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_dcf_valuation".to_owned(),
                args: json!({
                    "baseFcf": 1_000_000_000.0,
                    "stages": [
                        { "years": 3, "growthPct": 12.0 },
                        { "years": 2, "growthPct": 7.0 }
                    ],
                    "terminalGrowthPct": 2.5,
                    "waccInput": {
                        "riskFreePct": 4.2,
                        "beta": 1.15,
                        "equityRiskPremiumPct": 5.0,
                        "costOfDebtPct": 5.5,
                        "taxRatePct": 21.0,
                        "equityValue": 20_000_000_000.0,
                        "debtValue": 4_000_000_000.0
                    },
                    "netDebt": 2_000_000_000.0,
                    "shares": 100_000_000.0
                }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(dcf.tool_call.status, "completed", "dcf failed: {}", dcf.summary);
        assert_eq!(dcf.tool_call.category, ToolCategory::Compute);
        assert!(dcf.tool_call.output_json.get("wacc").is_some());
        assert!(dcf.tool_call.output_json.get("per_share").and_then(Value::as_f64).is_some_and(|p| p > 0.0));
        assert_eq!(dcf.tool_call.preview.as_ref().unwrap().rows.len(), 3);

        // 8. eval_calc (auto-injected chart closes + custom values)
        let calc = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "eval_calc".to_owned(),
                args: json!({
                    "expression": "(closes[-1] - mean(closes[-20:])) / stdev(closes[-20:]) + offset",
                    "values": { "offset": 1.5 }
                }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(calc.tool_call.status, "completed", "eval_calc failed: {}", calc.summary);
        assert_eq!(calc.tool_call.category, ToolCategory::Compute);
        assert!(calc.tool_call.output_json.get("result").and_then(Value::as_f64).is_some_and(f64::is_finite));

        // 9. compute_position_size
        let ps = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_position_size".to_owned(),
                args: json!({
                    "entryPrice": 95_000.0,
                    "stopPrice": 93_500.0,
                    "targetPrice": 99_500.0,
                    "equity": 100_000.0,
                    "riskPct": 1.0,
                    "currentHeatPct": 2.0
                }),
            },
            RuntimePermissionMode::AutoAcceptEdits,
        );
        assert_eq!(ps.tool_call.status, "completed");
        assert_eq!(ps.tool_call.category, ToolCategory::Compute);
        assert_eq!(ps.tool_call.output_json.get("r_multiple").and_then(Value::as_f64), Some(3.0));
        assert_eq!(ps.tool_call.output_json.get("heat_within_limit").and_then(Value::as_bool), Some(true));
        assert!(ps.tool_call.preview.is_some());

        // 10. compute_regime_detection
        let reg = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_regime_detection".to_owned(),
                args: json!({}),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(reg.tool_call.status, "completed");
        assert_eq!(reg.tool_call.category, ToolCategory::Compute);
        assert!(reg.tool_call.output_json.pointer("/report/regime").and_then(Value::as_str).is_some());
        assert!(reg.tool_call.output_json.pointer("/report/suggested_strategy_family").and_then(Value::as_str).is_some());
        assert!(reg.tool_call.preview.is_some());

        // 11. compute_scenario_analysis
        let scen = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "compute_scenario_analysis".to_owned(),
                args: json!({ "stopMult": 1.5, "targetMult": 2.5 }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(scen.tool_call.status, "completed");
        assert_eq!(scen.tool_call.category, ToolCategory::Compute);
        assert_eq!(scen.tool_call.preview.as_ref().unwrap().rows.len(), 3);
        assert!(scen.tool_call.output_json.pointer("/report/pre_mortem_cause").and_then(Value::as_str).is_some());
    }

    #[test]
    fn algorithmic_planner_triggers_quantitative_compute_tools() {
        let mut engine = GalerEngine::new_seeded().unwrap();

        let p_risk = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Evaluate VaR, drawdown, Sharpe, and Sortino risk metrics",
        );
        assert!(p_risk.iter().any(|c| c.tool == "compute_returns_risk"));

        let p_regime = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Detect market regime and check Bollinger squeeze",
        );
        assert!(p_regime.iter().any(|c| c.tool == "compute_regime_detection"));

        let p_beta_corr = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Compute beta and correlation between SOL, BTC, and ETH",
        );
        assert!(p_beta_corr.iter().any(|c| c.tool == "compute_beta_alpha"));
        assert!(p_beta_corr.iter().any(|c| c.tool == "compute_correlation"));

        let p_scen = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Build bull and bear scenario analysis with pre-mortem",
        );
        assert!(p_scen.iter().any(|c| c.tool == "compute_scenario_analysis"));

        let p_size = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Calculate position sizing and portfolio heat",
        );
        assert!(p_size.iter().any(|c| c.tool == "compute_position_size"));

        let p_opt = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Optimize portfolio risk parity weights across BTC, ETH, and QQQ",
        );
        assert!(p_opt.iter().any(|c| c.tool == "optimize_portfolio"));

        let p_cross = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "Inspect indicator crossings and OLS slopes",
        );
        assert!(p_cross.iter().any(|c| c.tool == "compute_indicators_history"));

        // Every planned compute tool executes cleanly even in PlanOnly mode!
        for plan in [p_risk, p_regime, p_beta_corr, p_scen, p_size, p_opt, p_cross] {
            for call in &plan {
                let res = execute_tool_call(&mut engine, call, RuntimePermissionMode::PlanOnly);
                assert_eq!(
                    res.tool_call.status, "completed",
                    "planned tool {} failed: {}",
                    call.tool, res.summary
                );
            }
        }
    }

    #[test]
    fn plug_and_play_natural_15m_next_move_and_buy_sell_quiz_routing() {
        let mut engine = GalerEngine::new_seeded().unwrap();

        // 1. Natural timeframe parser
        assert_eq!(detect_requested_timeframe("analyze what next move trends for 15mins"), Some("15m"));
        assert_eq!(detect_requested_timeframe("check 5 min scalp"), Some("5m"));
        assert_eq!(detect_requested_timeframe("4 hours outlook"), Some("4h"));
        assert_eq!(detect_requested_timeframe("daily trend"), Some("1D"));

        // 2. Consulting buy/sell vs imperative execution
        assert!(is_buy_sell_consultation("what we need to place buy and sell"));
        assert!(!is_imperative_order_request("what we need to place buy and sell"));
        assert!(is_buy_sell_consultation("where should i buy or sell btc?"));
        assert!(!is_imperative_order_request("where should i buy or sell btc?"));
        assert!(is_imperative_order_request("buy 0.5 btcusdt"));
        assert!(is_imperative_order_request("route buy 0.5 paper"));

        // 3. Unclear prompts trigger A/B/C/D quiz, clear prompts do not
        assert!(is_unclear_prompt_needing_quiz("help"));
        assert!(is_unclear_prompt_needing_quiz("btc"));
        assert!(is_unclear_prompt_needing_quiz("what should i do"));
        assert!(!is_unclear_prompt_needing_quiz("analyze what next move trends for 15mins"));
        assert!(!is_unclear_prompt_needing_quiz("what we need to place buy and sell"));

        // 4. Plug-and-play chart auto-tooling on natural 15m prompt + stale clutter clearing
        let _ = engine.dispatch("chart:setTimeframe", json!({ "timeframe": "1m" }));
        for i in 0..7 {
            let _ = execute_tool_call(
                &mut engine,
                &AgentToolCall {
                    tool: "draw_horizontal_line".to_owned(),
                    args: json!({ "price": 45_000.0 + f64::from(i) * 100.0, "label": "Old" }),
                },
                RuntimePermissionMode::ApprovalRequired,
            );
        }
        let plan = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "analyze what next move trends for 15mins",
        );
        assert!(plan.iter().any(|c| c.tool == "set_chart" && c.args.get("timeframe").and_then(Value::as_str) == Some("15m")));
        assert!(plan.iter().any(|c| c.tool == "clear_drawings"));
        assert!(plan.iter().any(|c| c.tool == "draw_horizontal_line"));
        assert!(plan.iter().any(|c| c.tool == "draw_trendline"));
        assert!(plan.iter().any(|c| c.tool == "draw_zone"));
        assert!(plan.iter().any(|c| c.tool == "draw_position"));
        assert!(plan.iter().any(|c| c.tool == "capture_chart_snapshot"));

        // Executing snapshot emits concise summary with NO raw filesystem path
        let mut results = Vec::new();
        for call in &plan {
            results.push(execute_tool_call(
                &mut engine,
                call,
                RuntimePermissionMode::ApprovalRequired,
            ));
        }
        let summary = summarize_executed_tools(&results);
        assert!(!summary.contains("AppData"), "summary leaked raw path: {summary}");
        assert!(!summary.contains(".png"), "summary leaked png path: {summary}");

        // 5. External LLM `galer-quiz` extraction (auto-marks Option A recommended if omitted & strips slash cmds)
        let raw_quiz = "Pick your plan:\n```galer-quiz\n{\"question\":\"Which style?\",\"options\":[{\"key\":\"A\",\"label\":\"Scalp\",\"description\":\"5m chart\",\"action_prompt\":\"analyze 5m trend\"},{\"key\":\"B\",\"label\":\"Bad\",\"description\":\"blocked\",\"action_prompt\":\"/swarm hack\"}]}\n```";
        let (prose, quiz_opt) = extract_quiz_from_reply(raw_quiz);
        assert_eq!(prose, "Pick your plan:");
        let parsed_q = quiz_opt.expect("expected parsed quiz");
        assert_eq!(parsed_q.options.len(), 1);
        assert!(parsed_q.options.first().unwrap().recommended);

        // 6. Decisive AI Decision quiz commits to ONE directional pick (BUY, SELL, or WAIT) as Option A
        let committee = crate::trading_agents::run_trading_agents_committee(
            &mut engine,
            "analyze what next move trends for 15mins",
            RuntimePermissionMode::ApprovalRequired,
        );
        let decision_q = build_ai_decision_quiz(&mut engine, &committee);
        assert!(decision_q.question.starts_with("AI Decision:"));
        assert_eq!(decision_q.options.len(), 4);
        assert!(decision_q.options.first().unwrap().recommended);
        assert!(
            !decision_q.options.iter().skip(1).any(|o| o.recommended),
            "only Option A should be tagged as AI Pick"
        );
        assert!(
            !(decision_q.options.iter().any(|o| o.label.contains("Place Buy"))
                && decision_q.options.iter().any(|o| o.label.contains("Place Sell"))),
            "must never punt competing Place Buy vs Place Sell choices to user"
        );
        // Chart setup box direction must stay 1:1 synced with the decisive AI call
        let aligned_plan = plan_algorithmic_tools_for_prompt(
            &mut engine,
            "analyze what next move trends for 15mins",
        );
        let pos_dir = aligned_plan
            .iter()
            .find(|c| c.tool == "draw_position")
            .and_then(|c| c.args.get("direction"))
            .and_then(Value::as_str)
            .expect("expected draw_position tool");
        if decision_q.question.contains("AI Decision: BUY") {
            assert_eq!(pos_dir, "long");
        } else if decision_q.question.contains("AI Decision: SELL") {
            assert_eq!(pos_dir, "short");
        }
    }

    #[test]
    fn parse_order_intent_extracts_side_qty_symbol_and_brackets_cleanly() {
        let p1 = parse_order_intent("execute buy 1.281 BTCUSDT sl 88500.25 tp 96250.75").unwrap();
        assert_eq!(p1.side, "buy");
        assert!((p1.quantity - 1.281).abs() < 1e-9);
        assert_eq!(p1.symbol.as_deref(), Some("BTCUSDT"));
        assert_eq!(p1.stop_loss, Some(88_500.25));
        assert_eq!(p1.take_profit, Some(96_250.75));

        let p2 = parse_order_intent("sell 0.75 ETHUSDT stop_loss=$3,420.50 take_profit=$2,950.00").unwrap();
        assert_eq!(p2.side, "sell");
        assert!((p2.quantity - 0.75).abs() < 1e-9);
        assert_eq!(p2.symbol.as_deref(), Some("ETHUSDT"));
        assert_eq!(p2.stop_loss, Some(3_420.50));
        assert_eq!(p2.take_profit, Some(2_950.00));

        let p3 = parse_order_intent("buy 0.5 NVDA stop loss 120.50 take profit 155.25").unwrap();
        assert_eq!(p3.side, "buy");
        assert!((p3.quantity - 0.5).abs() < 1e-9);
        assert_eq!(p3.symbol.as_deref(), Some("NVDA"));
        assert_eq!(p3.stop_loss, Some(120.50));
        assert_eq!(p3.take_profit, Some(155.25));

        let p4 = parse_order_intent("route buy 0.5 paper").unwrap();
        assert_eq!(p4.side, "buy");
        assert!((p4.quantity - 0.5).abs() < 1e-9);
        assert_eq!(p4.stop_loss, None);
        assert_eq!(p4.take_profit, None);
    }

    #[test]
    fn extract_urls_from_prompt_deduplicates_trims_and_caps_at_three() {
        let prompt = "Check (https://example.com/report.html), https://finance.yahoo.com/quote/NVDA. \
                      Duplicate https://example.com/report.html and http://sec.gov/edgar! \
                      Fourth https://ignored.example.org/4 and file:///etc/passwd";
        let urls = extract_urls_from_prompt(prompt);
        assert_eq!(
            urls,
            vec![
                "https://example.com/report.html".to_owned(),
                "https://finance.yahoo.com/quote/NVDA".to_owned(),
                "http://sec.gov/edgar".to_owned(),
            ]
        );
    }

    #[test]
    fn web_fetch_ssrf_guard_and_read_only_research_tools_work_in_plan_only() {
        let mut engine = GalerEngine::new_seeded().unwrap();
        let nvda = InstrumentId::new("NASDAQ:NVDA").unwrap();
        engine.set_live_news(vec![galer_engine::LiveNewsItem {
            id: "news-nvda".to_owned(),
            title: "NVDA unveils next-gen inference cluster".to_owned(),
            source: "Yahoo Finance".to_owned(),
            url: "https://finance.yahoo.com/news/nvda".to_owned(),
            published_at_ms: 1_766_050_500_000,
            published_ago: "10m ago".to_owned(),
            sentiment: "bullish".to_owned(),
            category: "equities".to_owned(),
            symbols: vec!["NVDA".to_owned(), "NASDAQ:NVDA".to_owned()],
            live: true,
        }]);
        engine.set_live_calendar(vec![galer_engine::LiveEconomicEvent {
            id: "cal-cpi".to_owned(),
            title: "US CPI YoY".to_owned(),
            country: "USD".to_owned(),
            impact: "High".to_owned(),
            date: "2026-12-20T13:30:00Z".to_owned(),
            date_display: "Sun 13:30".to_owned(),
            timestamp_ms: 1_766_237_400_000,
            forecast: "2.6%".to_owned(),
            previous: "2.7%".to_owned(),
            actual: None,
            live: true,
        }]);
        engine.set_live_fundamentals(
            "NASDAQ:NVDA",
            galer_engine::LiveFundamentals {
                instrument: nvda,
                name: "NVIDIA Corporation".to_owned(),
                asset_class: "Stocks".to_owned(),
                sector: Some("Technology".to_owned()),
                industry: Some("Semiconductors".to_owned()),
                currency: "USD".to_owned(),
                price: Some(144.5),
                change_pct: Some(1.9),
                market_cap: Some(3_500_000_000_000.0),
                pe_ratio: Some(49.5),
                forward_pe: Some(34.0),
                eps_ttm: Some(2.92),
                dividend_yield_pct: Some(0.03),
                beta: Some(1.65),
                high_52w: Some(153.13),
                low_52w: Some(75.60),
                day_high: Some(146.0),
                day_low: Some(142.0),
                volume: Some(45_000_000.0),
                avg_volume: Some(40_000_000.0),
                volume_24h_usd: None,
                funding_rate: None,
                open_interest_usd: None,
                btc_dominance_pct: None,
                fear_greed_index: None,
                fear_greed_label: None,
                circulating_supply: None,
                source: "Yahoo Finance".to_owned(),
                live: true,
                fetched_at_ms: 1_766_050_500_000,
            },
        );
        engine.set_live_derivatives(
            "BINANCE:BTCUSDT",
            galer_engine::CryptoDerivativesSnapshot {
                symbol: "BTCUSDT".to_owned(),
                funding_rate: 0.00012,
                annualized_funding_pct: 13.1,
                next_funding_time_ms: Some(1_766_070_000_000),
                mark_price: 95_010.0,
                index_price: 95_000.0,
                open_interest: 180_000.0,
                open_interest_usd: 17_100_000_000.0,
                long_short_ratio: 1.35,
                long_account_pct: 0.574,
                short_account_pct: 0.426,
                source: "Binance Futures".to_owned(),
                live: true,
                fetched_at_ms: 1_766_050_500_000,
            },
        );

        // 1. All 4 cached market-intelligence tools succeed read-only in PlanOnly mode
        let news = execute_agent_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "get_news".to_owned(),
                args: json!({ "symbol": "NASDAQ:NVDA" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(news.tool_call.status, "completed");
        assert!(news.summary.contains("NVDA unveils"));

        let cal = execute_agent_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "get_economic_calendar".to_owned(),
                args: json!({ "impact": "high" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(cal.tool_call.status, "completed");
        assert!(cal.summary.contains("US CPI YoY"));

        let fund = execute_agent_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "get_fundamentals".to_owned(),
                args: json!({ "symbol": "NASDAQ:NVDA" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(fund.tool_call.status, "completed");
        assert!(fund.summary.contains("P/E 49.5"));

        let deriv = execute_agent_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "get_crypto_derivatives".to_owned(),
                args: json!({ "symbol": "BINANCE:BTCUSDT" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(deriv.tool_call.status, "completed");
        assert!(deriv.summary.contains("Funding +0.0120%"));

        // 2. web_fetch enforces strict SSRF protection in PlanOnly mode
        for blocked in [
            "http://127.0.0.1:8080/secret",
            "http://169.254.169.254/latest/meta-data",
            "http://localhost:3000",
            "file:///etc/passwd",
        ] {
            let wf = execute_agent_tool_call(
                &mut engine,
                &AgentToolCall {
                    tool: "web_fetch".to_owned(),
                    args: json!({ "url": blocked }),
                },
                RuntimePermissionMode::PlanOnly,
            );
            assert_eq!(
                wf.tool_call.status, "failed",
                "SSRF URL must be rejected: {blocked}"
            );
            assert!(wf.tool_call.error.is_some());
        }

        // 3. web_search validates empty query & runs read-only in PlanOnly
        let empty_ws = execute_agent_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "web_search".to_owned(),
                args: json!({ "query": "" }),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(empty_ws.tool_call.status, "failed");

        // 4. Safe specialist allowlist includes web_fetch & web_search (preserving args) and rejects orders
        assert!(is_safe_swarm_chart_tool("web_fetch"));
        assert!(is_safe_swarm_chart_tool("web_search"));
        assert!(is_safe_swarm_chart_tool("get_news"));
        assert!(!is_safe_swarm_chart_tool("place_order"));
        let san_wf = sanitize_swarm_specialist_tool_call(&AgentToolCall {
            tool: "web_fetch".to_owned(),
            args: json!({ "url": "https://example.com" }),
        })
        .unwrap();
        assert_eq!(san_wf.tool, "web_fetch");
        assert!(san_wf.args.get("label").is_none());
        assert_eq!(
            san_wf.args.get("url").and_then(Value::as_str),
            Some("https://example.com")
        );
    }

    #[test]
    fn phase1_parse_order_intent_and_pro_execution_scorecard_tools() {
        let lim = parse_order_intent(
            "execute limit buy 0.40 BTCUSDT @ 91250.50 sl 89900 tp 94500 post_only",
        )
        .unwrap();
        assert_eq!(lim.order_type, "limit");
        assert_eq!(lim.side, "buy");
        assert!((lim.quantity - 0.40).abs() < 1e-9);
        assert_eq!(lim.limit_price, Some(91_250.5));
        assert_eq!(lim.stop_loss, Some(89_900.0));
        assert_eq!(lim.take_profit, Some(94_500.0));
        assert!(lim.post_only);
        assert_eq!(lim.time_in_force.as_deref(), Some("GTC"));

        let sl = parse_order_intent(
            "stop-limit sell 1.5 ETHUSDT trigger 3150 limit 3145 sl 3240 tp 2950 reduce_only ioc",
        )
        .unwrap();
        assert_eq!(sl.order_type, "stop-limit");
        assert_eq!(sl.side, "sell");
        assert_eq!(sl.stop_price, Some(3_150.0));
        assert_eq!(sl.limit_price, Some(3_145.0));
        assert!(sl.reduce_only);
        assert_eq!(sl.time_in_force.as_deref(), Some("IOC"));

        let tr = parse_order_intent("trailing-stop sell 0.25 BTCUSDT").unwrap();
        assert_eq!(tr.order_type, "trailing-stop");
        assert_eq!(tr.side, "sell");

        let mut engine = GalerEngine::new_seeded().unwrap();
        let sc = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "get_shadow_scorecard".to_owned(),
                args: json!({}),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(sc.tool_call.status, "completed");

        let cal = execute_tool_call(
            &mut engine,
            &AgentToolCall {
                tool: "get_calibration_summary".to_owned(),
                args: json!({}),
            },
            RuntimePermissionMode::PlanOnly,
        );
        assert_eq!(cal.tool_call.status, "completed");
    }
}
