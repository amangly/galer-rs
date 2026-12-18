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

Download `GALER-Setup-0.1.0-x64.exe` from the [latest release](https://github.com/amangly/galer-rs/releases/latest) and run it. It installs to `%LOCALAPPDATA%\Programs\GALER` without administrator privileges, adds an entry in Windows Installed Apps for clean removal, and creates Start Menu and Desktop shortcuts.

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

Download `GALER-0.1.0-windows-x64-portable.zip` from the [latest release](https://github.com/amangly/galer-rs/releases/latest), unzip it anywhere, and launch `galer-desktop.exe`.

## What it includes

- Live GPUI charting with 12 price styles, multi-pane layouts, 26 drawing tools, and bar replay, driven by Binance WebSockets (`@bookTicker`, `@aggTrade`, `@kline`, `@depth20@100ms`) at 60 FPS alongside multi-venue L2 depth from Binance, OKX, Bybit, and Kraken.
- Local AI trading desk that analyzes live bars and orderbook liquidity, plots resistance, support, trendlines, order blocks, and synced 2.5R setups onto the chart, and outputs one decisive `BUY`, `SELL`, or `WAIT` recommendation with confirmation before execution.
- Paper smart order router (`ExecutionMode::Paper` by default) with pre-trade notional, slippage, and latency checks, local `redb` persistence, and a Pine Script v6 backtester.
- 20 pure-Rust crates with `#![forbid(unsafe_code)]`, native Windows GUI startup with no background console windows, and no Electron or browser runtime.

## Build from source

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
.\packaging\windows\build-release.ps1 -Version 0.1.0
```

## License

MIT. See [LICENSE](LICENSE).
