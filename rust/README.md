# MuseDesk · Rust core

Rust rewrite of the MuseDesk main-process logic (see `../DESIGN-bot-project.md` §14).
The original Electron/TypeScript code stays in `../electron` and `../src` for parity reference until the Tauri shell catches up.

```
rust/
  Cargo.toml                         # workspace
  crates/musedesk-core/              # pure domain core (no Electron / Tauri dependency)
    src/domain.rs                    # Bot / Project / Graph / Node / Task / Artifact / Event
    src/graph.rs                     # validate, topo_order, reduce_graph (pure), cache_key
    src/pool.rs                      # WorkerProfile, pool routing, circuit breaker
    src/contract.rs                  # parse_output_contract (## ARTIFACT block)
    src/prompt.rs                    # assemble_prompt + layered truncation
    src/store.rs                     # bots.json + projects/<id>/ JSON store, atomic writes
    tests/graph_flow.rs              # reducer / pool / contract / prompt / store tests
```

## Build & test

```bash
cd rust
cargo test
```

## What is implemented (P0)

- `reduce_graph(graph, state, input) -> (state, commands)` — deterministic DAG reducer:
  topological dispatch, input resolution from upstream outputs, branch port skipping,
  human gate, retry (`max_attempts`), dispatch budget (`max_dispatches`), terminal detection.
- `cache_key` — FNV-1a 64 content hash over `kind + config + resolved inputs + role salt`
  (changing a role card invalidates cached nodes).
- `pick_workers` — affinity sticky -> readiness filter -> score -> fanout.
- `parse_output_contract` — turns a bot reply's `## ARTIFACT` block into `{ status, files, diff, body }`.
- `Store` — `bots.json` (`{ schemaVersion, bots }`) and `projects/<id>/{project.json, tasks.jsonl, events.jsonl, summary.md, artifacts/}`.

## Next (P1+)

- `musedesk-store`: WebDAV sync, SQLite FTS5 archive.
- `musedesk-runtime`: tokio scheduler, per-account WebView (isolated `data_directory`), site adapters, dispatch pipeline.
- `musedesk-app`: Tauri 2 commands / tray / global shortcuts / updater.
- `musedesk-cli`: headless graph runner for CI.
