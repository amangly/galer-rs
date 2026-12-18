# `galer-rs` Architecture

## Layer DAG (Enforced by `cargo xtask layers`)

```text
Layer 4 (Apps):        apps/galer-desktop (GPUI), apps/galer-server (Axum REST+WS), apps/galer-cli (CLI+MCP)
                              │
Layer 3 (Render / UI): galer-render-cpu (Oracle+PNG), galer-render-wgpu (GPU), galer-ui-gpui (GPUI Frontend)
                              │
Layer 2 (Engine):      galer-engine  (Unified CommandSpec Registry, Undo/Redo, Shortcuts, State Machine)
                              │
Layer 1 (Domain):      galer-theme, galer-series, galer-liquidity, galer-router, galer-workspace,
                       galer-drawings, galer-indicators, galer-backtest, galer-alerts, galer-data, galer-storage
                              │
Layer 0 (Value Types): galer-types
```

### Allowed Intra-Layer & Cross-Layer Edges
- Layer 1 crates depend on Layer 0 (`galer-types`), plus explicit intra-layer domain relations:
  - `galer-router` → `galer-liquidity`
  - `galer-indicators`, `galer-alerts` → `galer-series`
  - `galer-backtest` → `galer-series`, `galer-indicators`
  - `galer-data` → `galer-series`, `galer-liquidity`
  - `galer-storage` → `galer-workspace`, `galer-drawings`, `galer-alerts`, `galer-router`
- Layer 2 (`galer-engine`) orchestrates Layer 0 and Layer 1 crates.
- Layer 3 (`galer-render-cpu`, `galer-render-wgpu`, `galer-ui-gpui`) renders state and dispatches only registered `CommandSpec` IDs to `galer-engine`.
- Layer 4 (`apps/*`) wires OS windowing (`gpui`), HTTP/WS (`axum`), and CLI/MCP (`galer-cli`).
