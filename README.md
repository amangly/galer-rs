<p align="center">
  <img src="assets/galer-logo.svg" width="72" height="72" alt="GALER logo" />
</p>

<h1 align="center">GALER</h1>

<p align="center">
  Local-first Rust charting workstation, multi-venue orderbook aggregator, and agentic execution router built on GPUI.
</p>

<p align="center">
  <img src="assets/galer-preview.png" alt="GALER desktop workstation showing live BTCUSDT 15m candles and multi-venue order book" width="900" />
</p>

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
- Local AI trading desk that connects to your installed coding agent CLIs (Antigravity, Claude Code, Codex, OpenCode) over ACP with no separate login or hosted backend. It runs a 4-specialist analysis pipeline, plots support, resistance, trendlines, order blocks, and 2.5R setups onto the chart, and waits for confirmation before paper execution.
- Paper smart order router (`ExecutionMode::Paper` by default) with pre-trade notional, slippage, and latency checks, local `redb` persistence, and a Pine Script v6 backtester.
- 20 pure-Rust crates with `#![forbid(unsafe_code)]` and no Electron or browser runtime.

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
