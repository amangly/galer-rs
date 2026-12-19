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

Download `GALER-Setup-0.1.1-x64.exe` from the [latest release](https://github.com/amangly/galer-rs/releases/latest) and run it. It installs to `%LOCALAPPDATA%\Programs\GALER` without administrator privileges, adds an entry in Windows Installed Apps for clean removal, and creates Start Menu and Desktop shortcuts. Existing installs check GitHub Releases automatically, verify `SHA256SUMS.txt` before installing, and offer an in-app update button when a new version ships.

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

Download `GALER-0.1.1-windows-x64-portable.zip` from the [latest release](https://github.com/amangly/galer-rs/releases/latest), unzip it anywhere, and launch `galer-desktop.exe`.

## What it includes

- Live GPUI charting with 12 price styles, 13 grid layouts (including asymmetric `2+1`, `1+2`, and `3+1`), stacked oscillator subpanes, 26 styled drawing tools, left-pan historical backfill, custom timeframe resampling, and bar replay. Real-time WebSocket feeds stream Binance, Bybit, OKX, and Kraken v2 orderbooks and trades with quote-currency separation and live DOM trade deltas.
- Local AI trading desk with incremental streaming, Markdown chat rendering, multi-turn session resume, multiline soft-wrapping composer with `/` and `@` autocomplete, and persistent decision memory. Uses your installed Antigravity, Claude Code, Codex, and OpenCode CLIs over ACP, plus an MCP `2024-11-05` server (`galer-cli mcp`) and one-click client config installer.
- Paper smart order router (`ExecutionMode::Paper` by default) supporting Market, Limit, Stop, Stop-Limit, and Trailing Stop orders, GTC/IOC/FOK, Reduce-Only, Post-Only, draggable chart SL/TP overlays, multi-watchlist and journal management, Pine Script v6 backtesting (`switch`, `input.*`, Buy-and-Hold benchmark), and persistent `%APPDATA%\GALER\galer.redb` storage.
- 20 pure-Rust crates with `#![forbid(unsafe_code)]`, native Windows GUI startup with single-instance locking, window bounds restore, `galer://` deep links, in-app SHA-256 verified auto-updates, no background console windows, and no Electron or browser runtime.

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
.\packaging\windows\build-release.ps1 -Version 0.1.1
```

## License

MIT. See [LICENSE](LICENSE).
