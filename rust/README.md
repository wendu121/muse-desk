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
    tests/graph_flow.rs              # 19 tests
  crates/musedesk-runtime/           # P1: account model + isolation + hibernation policy (no Tauri dep)
    src/account.rs                   # Account / AccountDraft / AccountPatch, UA & proxy resolution
    src/accounts_store.rs            # accounts.json atomic store, create/update/delete
    src/view_spec.rs                 # per-account ViewSpec (isolated data dir, label, UA, proxy) + stage geometry
    src/hibernate.rs                 # LRU hibernation policy (max active, pinned / active protected)
    tests/runtime_flow.rs            # 10 tests
  apps/desktop/                      # P1: Tauri 2 shell
    tauri.conf.json                  # frameless main window (1280x820, decorations:false), frontendDist: ui
    capabilities/default.json        # core:default + window start-dragging
    src/main.rs                      # commands: accounts CRUD, activate/hibernate, stage bounds, window controls
    ui/                              # vanilla JS shell (no build step): sidebar + stage + add-account form
    icons/                           # icon.ico (generated from assets/icon.png) + icon.png
```

## Build & test

Toolchain: Tauri 2.13 requires **rustc >= 1.92** (verified on `rustc 1.100.1`).

```bash
cd rust

# tests (offline, core + runtime; the Tauri app has no tests yet)
cargo test --offline -p musedesk-core -p musedesk-runtime

# first-time deps fetch (the local ~/.cargo/config points at the tuna git index,
# which hangs; use the sparse mirror explicitly)
cargo fetch --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'

# build the desktop shell (pass the same --config when crates are not yet in the cache)
cargo build -p musedesk-desktop --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'

# run it
./target/debug/musedesk-desktop.exe
```

Generated `apps/desktop/gen/` (Tauri ACL schemas) is git-ignored.

## What is implemented

### P0 — `musedesk-core`

- `reduce_graph(graph, state, input) -> (state, commands)` — deterministic DAG reducer:
  topological dispatch, input resolution from upstream outputs, branch port skipping,
  human gate, retry (`max_attempts`), dispatch budget (`max_dispatches`), terminal detection.
- `cache_key` — FNV-1a 64 content hash over `kind + config + resolved inputs + role salt`
  (changing a role card invalidates cached nodes).
- `pick_workers` — affinity sticky -> readiness filter -> score -> fanout.
- `parse_output_contract` — turns a bot reply's `## ARTIFACT` block into `{ status, files, diff, body }`.
- `Store` — `bots.json` (`{ schemaVersion, bots }`) and `projects/<id>/{project.json, tasks.jsonl, events.jsonl, summary.md, artifacts/}`.

### P1 — `musedesk-runtime` + `apps/desktop` (Tauri 2)

- **Multi-account webviews**: one `WebviewWindow` per account, label `acct-<accountId>`:
  - isolated profile: `.data_directory(<appData>/accounts/<accountId>)` (Electron `persist:` partition equivalent)
  - optional `.user_agent(...)` (auto / chrome / firefox / custom)
  - optional `.proxy_url(...)` (`http://` or `socks5://`)
  - frameless, `skip_taskbar`, owned by the main window (`parent(&main)`), hidden until activated
- **Stage geometry**: main window is frameless (`decorations:false`); the frontend reports the
  stage rect via `ResizeObserver` → `stage_set_bounds`; Rust converts the logical stage rect to a
  screen logical rect using main window `outer_position()` + `scale_factor()` and repositions/resizes
  the active account window. `WindowEvent::Moved/Resized` emits `stage-relayout` so the account
  window follows the main window.
- **Commands**: `get_state`, `create_account`, `update_account`, `delete_account`,
  `activate_account`, `hibernate_account`, `hibernate_inactive`, `stage_set_bounds`,
  `window_minimize`, `window_toggle_maximize`, `window_close`.
- **Persistence**: `<appData>/accounts.json` (`{ schemaVersion, accounts, settings }`), atomic writes.
- **Hibernation**: `max_active_accounts` (default 3) — activating a new account hibernates the LRU
  live accounts (pinned + active are never chosen); hibernating closes the webview window but keeps
  its `data_directory`, so re-activating restores the login session.
- **Frontend**: `ui/` vanilla JS (`window.__TAURI__.core.invoke` via `withGlobalTauri: true`) —
  account list, add-account form, activate / hibernate / delete, frameless title bar.

### Next (P2+)

- `musedesk-runtime`: port theater / broadcast / handoff / extensions / webdav / quickCapture.
- `musedesk-app`: tray, global shortcuts, updater, PIN lock, settings window.
- `musedesk-runtime` graph executor wired to `musedesk-core::graph::reduce_graph` (P3).
- Canvas UI + `bot.pool` / `human.gate` / triggers (P4).
- `musedesk-cli`: headless graph runner for CI.
