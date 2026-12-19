<p align="center">
  <img src="assets/galer-logo.svg" width="72" height="72" alt="GALER logo" />
</p>

<h1 align="center">GALER</h1>

<p align="center">
  <strong>Global Agentic Liquidity &amp; Execution Router</strong><br />
  Local-first Rust charting workstation, multi-venue orderbook aggregator, and AI trading desk built on GPUI.
</p>

<p align="center">
  <img src="assets/galer-hero.png" alt="GALER workstation showing live WebSocket charting, synced 2.5R AI chart markup, AI BUY recommendation card, and multi-venue order book" width="960" />
</p>

<table>
  <tr>
    <td align="center" width="42%">
      <img src="assets/ai-recommendation.png" alt="AI Decision card recommending BUY BTCUSDT with AI Pick badge, entry, stop loss, take profit, and A-D actions" height="420" />
      <br />
      <sub><strong>AI recommendation &amp; confirmation</strong><br />One directional call (BUY, SELL, or WAIT) with entry, stop loss, 2.5R target, and A-D actions.</sub>
    </td>
    <td align="center" width="58%">
      <img src="assets/ai-providers.png" alt="Local BYOS model picker supporting Antigravity, Claude Code, Codex, and OpenCode with effort and permission controls" height="420" />
      <br />
      <sub><strong>Local BYOS agents</strong><br />Uses your installed Antigravity, Claude Code, Codex, and OpenCode CLIs over ACP with no separate login.</sub>
    </td>
  </tr>
</table>

## Install on Windows

### Installer (recommended)

Download `GALER-Setup-0.1.4-x64.exe` from the [latest release](https://github.com/amangly/galer-rs/releases/latest) and run it. It installs to `%LOCALAPPDATA%\Programs\GALER` without administrator privileges, adds an entry in Windows Installed Apps for clean removal, and creates Start Menu and Desktop shortcuts. Existing installs check GitHub Releases automatically (falling back to direct release redirects if `api.github.com` rate-limits), verify `SHA256SUMS.txt` before installing, and offer an in-app update button when a new version ships.

### PowerShell

```powershell
irm https://raw.githubusercontent.com/amangly/galer-rs/main/install.ps1 | iex
```

The script downloads the portable zip, checks its SHA-256 hash against `SHA256SUMS.txt`, extracts to `%LOCALAPPDATA%\Programs\GALER`, adds `galer-cli` to your user `PATH`, and creates Start Menu and Desktop shortcuts.

Uninstall at any time:

```powershell
& "$env:LOCALAPPDATA\Programs\GALER\uninstall.ps1"
```

### Portable zip

Download `GALER-0.1.4-windows-x64-portable.zip` from the [latest release](https://github.com/amangly/galer-rs/releases/latest), unzip it anywhere, and launch `galer-desktop.exe`.

## macOS (Build from Source)

Requires macOS 13+, Rust (2024 edition), and Xcode Command Line Tools (`xcode-select --install`).

Clone the repository and build a native `.app` bundle and drag-to-install `.dmg`:

```bash
git clone https://github.com/amangly/galer-rs.git
cd galer-rs
chmod +x packaging/macos/build-macos.sh && ./packaging/macos/build-macos.sh
```

The script generates `GALER.icns` from `assets/galer-logo.png`, compiles release binaries for `galer-desktop` and `galer-cli`, ad-hoc signs `dist/GALER.app`, and writes `dist/GALER-0.1.4-macos-<arch>.dmg` and `dist/SHA256SUMS-macos.txt`. Pass `--universal` (with both `aarch64-apple-darwin` and `x86_64-apple-darwin` rustup targets installed) to package a universal binary, or run directly without packaging:

```bash
cargo run --release -p galer-desktop
```

On macOS, GALER stores its `galer.redb` database, window bounds, lock file, and downloaded updates in `~/Library/Application Support/GALER`, registers `galer://` deep links in `Info.plist`, and uses `Cmd` shortcuts.

## What it includes

- Live GPUI charting with 12 price styles, 13 grid layouts (including asymmetric `2+1`, `1+2`, and `3+1`), 29 indicators with shaded GPU clouds (Ichimoku Kumo, Bollinger, Keltner, Donchian, VWAP bands, Pivot Points) and stacked oscillator subpanes, VPVR volume profile, session breaks, bid/ask lines, visible high/low markers, timezone selector, Go-To Date (`Alt+G`) with historical candle loading, bottom-bar `1D..ALL` range presets, price-axis drag scaling with hover `+` quick orders/alerts, Ruler Measure (`Shift+Click`), magnifier zoom, multi-pane crosshair sync, isolated modal scrolling, and click-to-cut Bar Replay.
- 26 styled drawing tools with dedicated 50-step Undo/Redo, Lock All, Hide All, Duplicate, OHLC Magnet snap (`Off`/`Weak`/`Strong`), left-pan historical backfill, and real-time multi-market feeds: live WebSockets across Binance Spot, Binance USDM Perpetuals, Bybit, OKX, Kraken v2, and Coinbase Exchange (5-venue L2 order book with quote-currency separation and live DOM trade deltas), plus Yahoo Finance live Protobuf WebSocket streaming and extended-hours (`PRE`/`REG`/`AH`/`CLOSED`) sync across Stocks, ETFs, Indices, Forex, Commodities, and Bonds.
- Live global symbol search (cached Binance/Coinbase/Bybit catalogs + Yahoo Finance autocomplete across all 7 asset classes including international equities like `BBRI.JK` and `7203.T`), real-time multi-market Watchlist and Screener with tick-flash highlights, live Fundamentals (Market Cap, P/E, EPS, 52W range, Beta, Funding, Open Interest, BTC Dominance), Macro Strip (`DXY`, `US10Y`, `VIX`, `BTC.D`, Fear & Greed), breaking News headlines, and current-week Economic Calendar.
- Local AI trading desk with incremental streaming, Markdown chat rendering, multi-turn session resume, multiline soft-wrapping composer with `/` and `@` autocomplete, persistent decision memory, SSRF-guarded `web_fetch` and live `web_search` research tools (automatic off-thread URL reading and news/catalyst lookups in Quant Chat and `/swarm`), and non-blocking `/swarm` 4-specialist analysis pinned strictly to your selected model that plots predictive chart markups (forward trendlines, S/R levels, Fibonacci retracements, Order Blocks, FVGs, and Long/Short projections) without bypassing order approval. Uses your installed Antigravity, Claude Code, Codex, and OpenCode CLIs over ACP, plus a 38-tool MCP `2024-11-05` server (`galer-cli mcp`) and one-click client config installer.
- Paper smart order router (`ExecutionMode::Paper` by default) supporting Market, Limit, Stop, Stop-Limit, and Trailing Stop orders, GTC/IOC/FOK, Reduce-Only, Post-Only, draggable chart SL/TP overlays, multi-watchlist and journal management, Pine Script v6 backtesting (`switch`, `input.*`, Buy-and-Hold benchmark), and persistent local `galer.redb` storage (`%APPDATA%\GALER` on Windows, `~/Library/Application Support/GALER` on macOS).
- 20 pure-Rust crates with `#![forbid(unsafe_code)]`, Zed-aligned GPUI `0.3.0` spring physics and tactile transitions (spring-animated sidebars, drawers, toggle switches, input focus rings, layered modal/popover shadows, and `reduce_motion`-safe status pulses), single-instance locking, window bounds restore, `galer://` deep links, SHA-256 verified auto-updates with redirect fallback on GitHub API rate limits, no background console windows, and no Electron or browser runtime.

## Build from source (Windows)

Requires Rust (2024 edition) and the Windows MSVC build tools.

```powershell
git clone https://github.com/amangly/galer-rs.git
cd galer-rs
cargo run --release -p galer-desktop
```

Run workspace checks and tests:

```powershell
cargo run -p xtask -- check
cargo test --workspace
```

Build the Windows installer and portable zip locally (requires [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
.\packaging\windows\build-release.ps1 -Version 0.1.4
```

## License

MIT. See [LICENSE](LICENSE).
