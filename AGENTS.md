# GALER (`galer-rs`) Agent & Contributor Guardrails

> Modeled after [storytold/photocraft](https://github.com/storytold/photocraft) engineering discipline, powered by **GPUI** (`gpui 0.3.0`) for native GPU-accelerated desktop UI.

## 1. Pure Rust Only (Zero Electron / JS Bloat)
- All core libraries, rendering engines, GPUI desktop chrome, REST/WS server, CLI, and MCP server are written in **pure Rust** (`edition = "2024"`, `resolver = "3"`).
- Do not add Electron, Node.js, Chromium, or embedded browser webviews to this repository.

## 2. Zero-Panic / Crash-Safety Policy
- All non-test code **must never panic** and **must not use `unsafe`**:
  - `#![forbid(unsafe_code)]` via workspace lints.
  - `unwrap()`, `expect()`, `panic!()`, `todo!()`, `unimplemented!()`, `unreachable!()`, and unchecked indexing (`slice[i]`) are **denied** in non-test code.
- Validate all external/user/market inputs explicitly and use checked arithmetic or bounded slices (`slice.get(...)`, `checked_add`, `saturating_*`).
- Every fallible operation returns `Result<T, GalerError>`.

## 3. Engine-First `CommandSpec` Architecture
- **Never** mutate document, chart, workspace, liquidity, or router state directly inside a GPUI widget handler.
- Every user-facing or agent-facing capability must be implemented first as a typed `CommandSpec` in `crates/galer-engine/src/commands.rs`, tested headlessly, and documented in `docs/parity-catalog.toml`.
- The GPUI desktop frontend (`galer-ui-gpui`), REST/WS server (`galer-server`), CLI (`galer-cli`), and local **Agentic MCP server** all execute through the exact same `Engine::dispatch` command registry.

## 4. Strict Crate Layer Boundaries
- Crate dependencies must strictly respect the layer DAG verified by `cargo xtask layers`:
  - **Layer 0 (Value Types)**: `galer-types`
  - **Layer 1 (Pure Domain, Theme, Data & Storage)**: `galer-theme`, `galer-series`, `galer-liquidity`, `galer-router`, `galer-workspace`, `galer-drawings`, `galer-indicators`, `galer-backtest`, `galer-alerts`, `galer-data`, `galer-storage`
  - **Layer 2 (Orchestration & Command Registry)**: `galer-engine`
  - **Layer 3 (Rendering & Thin GPUI Frontend)**: `galer-render-cpu`, `galer-render-wgpu`, `galer-ui-gpui`
  - **Layer 4 (Executables)**: `apps/galer-cli`, `apps/galer-server`, `apps/galer-desktop`
- Domain crates must never depend on UI, rendering, or OS-specific desktop libraries.

## 5. Agentic Execution Safety
- Live order execution is **disabled by default** (`ExecutionMode::Paper`).
- Every router plan must pass explicit pre-trade risk limits (`max_notional`, `max_slippage_bps`, `max_venue_latency_ms`, `allowed_venues`) before execution.

## 6. Required Verification Before Completing Any Change
Run all workspace gates:
```bash
cargo xtask check
cargo clippy --workspace --all-targets
cargo test --workspace
```

## 7. Clean-Room Policy
- Write all code, UI components, and documentation cleanly from behavioral specifications.
- Never copy proprietary third-party source code, binaries, trademarks, or copyrighted assets into this repository.
