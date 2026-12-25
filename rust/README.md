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
    src/catalog.rs                   # P5: node palette catalog (labels, ports, default config, executability)
    tests/graph_flow.rs              # 29 tests
  crates/musedesk-runtime/           # P1: account model + isolation + hibernation policy (no Tauri dep)
    src/account.rs                   # Account / AccountDraft / AccountPatch, UA & proxy resolution
    src/accounts_store.rs            # accounts.json atomic store, create/update/delete
    src/view_spec.rs                 # per-account ViewSpec (isolated data dir, label, UA, proxy) + stage geometry
    src/hibernate.rs                 # LRU hibernation policy (max active, pinned / active protected)
    src/theater.rs                   # P2: theater scripts + conversation parse/clip (includes theater_scripts.rs)
    src/theater_scripts.rs           # P2: generated from electron/theater.ts (gen_theater_scripts.py)
    src/handoff.rs                   # P2: handoff validation + plan
    src/broadcast.rs                 # P2: broadcast dedupe + plan
    src/extensions.rs                # P2: shared Skills / MCP hub (audit prompt, parser, sync prompts)
    src/webdav.rs                    # P2: WebDAV URL normalize + scrypt/AES-256-GCM envelope
    src/site.rs                      # P2: is_muse_host
    src/bots.rs                      # P3: Bot CRUD over bots.json (BotDraft / BotPatch)
    src/projects.rs                  # P3: Project CRUD, single_bot_graph, role_salt (P5: graph edits reset run state)
    src/executor.rs                  # P3: Executor (drives reduce_graph, cache.json, state.json, NodeRunner trait)
    tests/runtime_flow.rs            # 10 tests
    tests/p2_parity.rs               # 23 tests (theater/handoff/broadcast/extensions/webdav)
    tests/p3_flow.rs                 # 13 tests (Bot/Project CRUD + executor flow/cache/retry/gate/budget)
    tests/p5_graph_edit.rs           # 4 tests (update_project { graph }: state reset / identical / invalid / pool graph)
    tests/p6_pool.rs                 # 26 tests (bot_pool fan-out, merge_*, branch_if, transform, budget window, event-write retry, cancel)
    tests/p7_kinds.rs                # 13 tests (input_file, loop_map, trigger_schedule, subgraph isolation + multi-sink aggregation, judge bot, transform escapes/one-pass, dotted field)
  scripts/gen_theater_scripts.py     # regenerates theater_scripts.rs from electron/theater.ts
  scripts/ui_smoke.mjs               # headless Chrome/Edge UI smoke test (fake __TAURI__ backend, 135 assertions)
  apps/desktop/                      # P1: Tauri 2 shell
    tauri.conf.json                  # frameless main window (1280x820, decorations:false), frontendDist: ui
    capabilities/default.json        # core:default + window start-dragging
    src/main.rs                      # commands: accounts CRUD, activate/hibernate, accounts_set_visible, stage bounds, window controls
    src/theater_cmds.rs              # P2 commands: theater_* / broadcast_prompt / handoff_conversation
    src/bot_cmds.rs                  # P3 commands: bots/projects CRUD + graph_catalog + project_start/resume/pause/cancel/human_decision + artifacts + WebviewRunner
    ui/                              # vanilla JS shell (no build step): 账号 tab + 工作台 tab (bots/projects/editable canvas)
    icons/                           # icon.ico (generated from assets/icon.png) + icon.png
```

## Build & test

Toolchain: Tauri 2.13 requires **rustc >= 1.92** (verified on `rustc 1.100.1`).

```bash
cd rust

# tests (offline; pass the sparse mirror --config because the local cargo config points at the
# tuna git index, which hangs and has a separate cache)
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'

# first-time deps fetch (the local ~/.cargo/config points at the tuna git index,
# which hangs; use the sparse mirror explicitly)
cargo fetch --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'

# build the desktop shell (pass the same --config when crates are not yet in the cache)
cargo build -p musedesk-desktop --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'

# run it
./target/debug/musedesk-desktop.exe

# UI smoke test (headless Chrome/Edge + fake __TAURI__ backend; no Rust build needed)
node scripts/ui_smoke.mjs
```

CI: `.github/workflows/rust-ci.yml` runs on `windows-latest` **and** `ubuntu-latest` —
`cargo test --locked -p musedesk-core -p musedesk-runtime` + `node rust/scripts/ui_smoke.mjs`
(browser discovery: `CHROME_PATH` / `CHROME_BIN`, then Chrome/Edge/Chromium defaults; Linux gets
`--no-sandbox` because ubuntu-24.04 blocks the Chromium userns sandbox) — plus a
`cargo build --locked -p musedesk-desktop` job on `windows-latest` (debug exe uploaded as an
artifact). `.github/workflows/release.yml` keeps the Electron installers and adds
`build-tauri-windows` (`cargo build --release -p musedesk-desktop`, raw exe staged as
`MuseDesk-Tauri-<tag>-win-x64.exe`; `bundle.active` is still false, so no installer/signing yet).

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

- **Multi-account webviews**: one child `Webview` per account, label `acct-<accountId>`, attached
  to the main window with `Window::add_child` (Tauri `unstable` feature) and laid over `#stage` —
  the account page is part of the MuseDesk window, not its own OS window:
  - isolated profile: `.data_directory(<appData>/accounts/<accountId>)` (Electron `persist:` partition equivalent)
  - optional `.user_agent(...)` (auto / chrome / firefox / custom)
  - optional `.proxy_url(...)` (`http://` or `socks5://`)
  - created at zero size and `hide()`n, with `.focused(false)` (a child webview is created
    focused, which would pull the caret out of the chat input for a `show:false` bind); the caller
    sets the stage rect (`apply_view_rect` → `Webview::set_bounds`, logical px relative to the main
    window's client origin — no screen-space arithmetic) and only then `show()`s it
- **WebView2 permission prompts**: every webview answers `on_permission_request` in-process
  (`permission_response`): microphone / camera / notifications / clipboard-read / autoplay /
  automatic-downloads → `Allow`, everything else → `Deny`, never `Default` — so the browser never
  paints its native 「<origin> 想要…」 bubble over the app. The app-level default in `main()`
  covers the `main` webview (created from `tauri.conf.json`); the account builder and every popup
  carry their own handler.
- **Stage geometry**: main window is frameless (`decorations:false`). `unstable` makes the window's
  own webview a `WindowChild`, which skips the `WindowContent` branch where
  `undecorated_resizing::attach_resize_handler` runs, so `setup` re-issues
  `main.set_decorations(false)` to put the `TAURI_DRAG_RESIZE_BORDERS` child back (edge-drag
  resizing). The frontend reports the stage rect via `ResizeObserver` → `stage_set_bounds`; Rust
  re-glues every existing `acct-*` view (hidden ones too) with `apply_view_rect`, and only the
  active account view is visible: `activate_account`, `accounts_set_visible(true)` (which also
  calls `set_focus()` on the active view) and the theater path
  (`theater_cmds.rs::activate_window`, used by `bot_chat` / `broadcast_prompt` /
  `handoff_conversation`) all call `hide_other_account_windows`. `WindowEvent::Moved/Resized` emits
  `stage-relayout`, and `stage_set_bounds` re-applies the latest stage after **intervals** of
  120 / 360 / 720 ms (cumulative +120 / +480 / +1200 ms, `settle_stage`) so a maximize/restore
  transition cannot leave a hidden view on a transitional rect; a `LAYOUT_GEN: AtomicU64`
  generation counter bumped on every `stage_set_bounds` cancels the stale retry loops (no pile-up
  while dragging at 60 Hz).
- **Single instance**: `CreateMutexW("Local\\MuseDesk.SingleInstance")`; a second launch restores
  and foregrounds the running `MuseDesk` window and exits 0 (two instances sharing `EBWebView`
  would panic with `0x8007139F`).
- **Commands**: `get_state`, `create_account`, `update_account`, `delete_account`,
  `activate_account`, `hibernate_account`, `hibernate_inactive`, `stage_set_bounds`,
  `window_minimize`, `window_toggle_maximize`, `window_close`, `window_hide_to_tray`.
- **Close → 关闭 / 后台运行 (rev67w14)**: the ✕ button opens `#close-dialog` instead of quitting;
  「后台运行」 calls `window_hide_to_tray` (`Window::hide`; process + account webviews keep running) and a
  system-tray icon (`TrayIconBuilder::with_id("musedesk-tray")`, the exe's own icon resource) brings the window
  back (left click / menu 显示主窗口; menu 退出 MuseDesk = `app.exit(0)`).
  `WindowEvent::CloseRequested` (Alt+F4, taskbar close) is `prevent_close()`d and re-emitted to the `main`
  webview as `close-requested`, so it opens the same dialog. `window_close` is the real quit
  (`AppHandle::exit`, which skips `CloseRequested`). While the dialog is up the account child webviews are
  hidden (`accounts_set_visible(false)`) — they are native windows drawn above the HTML — and restored for
  the current tab when it closes.
- **Popup routing → about:blank hand-off (rev67w15)**: the Muse connector / OAuth popup is opened as
  `window.open('about:blank', '_blank')` and navigated a moment later (`w.location = authUrl`). The
  handler (`classify_new_window` → `new_window_response`) now lets the exact `about:blank` through
  (`about:srcdoc`, `about:blank#x`, `javascript:`, `file:` stay refused), sizes it like an auth popup
  (540x720), honours the page's own `width=…,height=…` when `NewWindowFeatures::size()` is present, and
  renames every popup from the document title as soon as the page has one
  (`on_document_title_changed`): the blank auth stub stops showing `about:blank`, an http popup
  shows the page title instead of its URL. Without it `window.open` returned null and the site showed
  「无法打开连接页面。请允许弹窗并重试。」
- **Downloads → Save-As + in-page toast (rev67w16)**: the chat's file card (「更多选项 → 下载为 Markdown
  文件 / 下载为 PDF」) is an `<a download>` on a blob URL. No webview registered `on_download`, so wry kept
  its default started handler (`|_, _| true`), which returns `true` with the unchanged suggestion — wry then
  calls `SetResultFilePath(Downloads\<name>)` + `SetHandled(true)`, which is exactly what suppresses
  WebView2's own dialog: the file dropped silently into `Downloads`. Both the account child webview and
  every popup now register `on_download` → `handle_download`: `Requested` opens the native Save-As dialog
  (`comdlg32!GetSaveFileNameW`, owner = the main window for an account page / the popup itself for a popup,
  pre-filled with WebView2's own `Downloads\<name>` suggestion, `*.ext` filter + `lpstr_def_ext` + overwrite
  prompt, and a NUL kept inside the 32,768-unit `lpstrFile` limit) and hands the chosen path to wry
  (`SetResultFilePath` + `SetHandled(true)`); dismissing it returns `false`
  (`SetCancel(true)`) and raises `DOWNLOAD_CANCELLED` so the resulting `Finished { success: false }` stays
  quiet; `Finished` otherwise evaluates a self-removing toast (`#musedesk-download-toast`, `Webview::eval`)
  **inside the page that started the download** — the account page is a child webview over `#stage`, so a
  toast in the shell document would be painted over. Text: `已保存 <path>` / `下载完成` / `下载失败`.
  Without `%USERPROFILE%` (Linux / macOS) the suggestion falls back to `%TEMP%\<name>` (still absolute) and
  there is no dialog (`pick_save_path` returns the suggestion); the shell ships for Windows only.
  「下载为 PDF」 still fails inside the shell: the site's `exportPdf` needs its own noise transport
  (`fs.export`), which neither Electron nor MuseDesk provides — the page's own toast 「未能导出文件」 is
  the site's answer, not ours.
- **Persistence**: `<appData>/accounts.json` (`{ schemaVersion, accounts, settings }`), atomic writes.
- **Hibernation**: `max_active_accounts` (default 3) — activating a new account hibernates the LRU
  live accounts (pinned + active are never chosen); hibernating closes the webview window but keeps
  its `data_directory`, so re-activating restores the login session.
- **Frontend**: `ui/` vanilla JS (`window.__TAURI__.core.invoke` via `withGlobalTauri: true`) —
  account list, add-account form, activate / hibernate / delete, frameless title bar.

### P2 — theater / handoff / broadcast / extensions / webdav (`musedesk-runtime` + shell commands)

- `theater.rs` — DOM scripts ported **byte-identically** from `electron/theater.ts`
  (`theater_scripts.rs` is generated by `rust/scripts/gen_theater_scripts.py`; re-run it after
  editing the TS side) + `extract_last_reply_script` / `dom_set_composer_script` /
  `extract_conversation_script` builders (same clamps: `MAX_LEN >= 200`, `MAX_MSGS 1..=20`)
  + pure `parse_conversation` / `clip_conversation` / `conversation_from_raw` / `fallback_context`
  (newest-first budget walk, `len + 14` per line, `User:` / `Assistant:` formatting)
  + `NEW_SIDE_CHAT_SCRIPT` (Tauri adaptation: `el.click()` instead of Electron `sendInputEvent`)
- `handoff.rs` — `HandoffRequest` (camelCase), `plan_handoff` validation (missing source/target,
  empty text, trimmed text, cooldown ms, `WATCH_BOOST_MS = 90_000`), timing constants
  (`HANDOFF_COMPOSER_TIMEOUT_MS = 15_000`, `SIDE_CHAT_SETTLE_MS = 450`, `SIDE_CHAT_COMPOSER_TIMEOUT_MS = 4000`)
- `broadcast.rs` — `dedupe_targets` (order-preserving, drops unknown ids), `plan_broadcast`
  (`BroadcastOptions { open_new_side_chat, split_first_two }`, `SplitPlan`, `protected_ids`),
  `BroadcastTargetResult` / `BroadcastResult` + error strings
- `extensions.rs` — `SharedExtension` / `SharedExtensionDraft`, `Lang`, `get_audit_extensions_prompt`,
  `parse_audit_reply` (fenced ```json block or bare `[...]`, transport/auth defaults:
  url → streamable-http + oauth, no url → stdio + none), `build_sync_prompt`, `build_batch_sync_prompt`
- `webdav.rs` — `normalize_webdav_file_url`, `PORTABLE_SETTING_KEYS` + `extract_portable_settings`,
  `encrypt_sync_payload` / `decrypt_sync_payload` (scrypt N=16384 r=8 p=1 → AES-256-GCM,
  `musedesk-e2ee-v1` envelope; cross-checked against a Node `crypto` vector)
- `site.rs` — `is_muse_host` (muse.ai / museai.cc / musedam.cc and subdomains)
- Shell commands (`apps/desktop/src/theater_cmds.rs`, via `WebviewWindow::eval_with_callback`):
  `theater_extract_reply`, `theater_wait_composer`, `theater_inject_message`,
  `theater_new_side_chat`, `theater_extract_conversation`, `broadcast_prompt`, `handoff_conversation`
  (eval result unwrapping: `eval_with_callback` returns the JS string JSON-encoded once more, so the
  callback value is parsed twice; timeouts surface as `theater eval timed out`)
- Not ported yet: `profileSync`, `quickCapture`, `updater`, WebDAV HTTP transport
  (`testWebDav` / `pushWebDav` / `pullWebDav` + `mergeSyncBundle`), extension hub UI,
  broadcast/handoff UI buttons, `protectedSet` hibernation guard during a broadcast.

### P3 — graph executor + Bot / Project CRUD (design §9 M0/M1)

- `bots.rs` — `BotDraft` / `BotPatch`, `list_bots` / `create_bot` / `update_bot` / `delete_bot`
  over `<root>/bots.json` (`accountId` + `name` required; role defaults to `worker`).
- `projects.rs` — `ProjectDraft` / `ProjectPatch`, `create_project` / `load_project` /
  `update_project` / `list_projects`; `single_bot_graph(botId, title)` =
  `in(InputText) -> bot(BotChat) -> out(OutputFile)`; `role_salt` = FNV-1a 64 over
  `[(botId, roleCard, outputFormat, privateMemory)]` (editing a role card / output format /
  private memory changes every `cache_key`). `DEFAULT_MAX_DISPATCHES = 24` (raised from 12 in
  P6: a `bot_pool` charges one dispatch per worker, so a 10-bot pool needs 13).
- `executor.rs` — `Executor` drives `reduce_graph` and executes its commands:
  - `EmitEvent` → `projects/<id>/events.jsonl` (`ev-<projectId>-<seq>`), `Notify` → `notifications`,
    `AwaitHuman` → no-op, `RunNode` → cache lookup → `NodeCached`, else `NodeRunner::run` →
    `NodeCompleted` / `NodeFailed` (the reducer decides retry vs. fail and queues follow-ups,
    which are chained depth-first).
  - Pure nodes run in-process: `InputText` (config `text`, falling back to `project.brief`),
    `OutputFile` (writes `artifacts/<nodeId>-<attempt>.md` + `node.artifact` event).
  - `BotChat` builds the layered prompt with `assemble_prompt(role_card, output_format,
    private_memory, brief, rolling_summary, artifacts=[context], task_title=node.title,
    task_brief=inputs.task)`, hands it to the `NodeRunner`, parses the `## ARTIFACT` contract,
    writes the raw reply to `artifacts/bot-<attempt>.md` and emits
    `{ out: body, raw, status, files, diff }`.
  - Persistence: `cache.json` (cacheKey → output) and `state.json` (GraphState). `Executor::new`
    reloads `state.json` when the node set + `role_salt` still match, so a project can be paused
    at a human gate and resumed by the next command / process.
  - `sync_project` mirrors state → `project.status / dispatches / completed_at`.
- Shell commands (`apps/desktop/src/bot_cmds.rs`, root `<appData>/workspace`):
  `list_bots / create_bot / update_bot / delete_bot`, `list_projects / create_project /
  update_project / get_project`, `project_events`, `project_graph_state`,
  `project_start / project_resume / project_pause / project_human_decision`
  (each runs `Executor` in `spawn_blocking` with `WebviewRunner`, then emits `project-changed`).
- `WebviewRunner` — one `BotChat` dispatch = activate the bot's account webview → wait composer →
  new side chat → capture the current last reply as baseline → inject the prompt (auto-send) →
  poll `extract_last_reply_script` every 1.5 s until the text differs from the baseline and is
  unchanged for 2 polls (`REPLY_TIMEOUT_MS = 240_000`, clips at 32 000 chars).

### P4 — workbench UI (bots / projects / canvas) wired to the P3 commands

- Sidebar tabs: **账号** (existing account list) / **工作台** (Bot list + Project list + forms).
  Switching to 工作台 calls `accounts_set_visible(false)` — account webviews are separate OS
  windows laid over the stage rect, so they are `hide()`-n (not closed) while the workbench
  is shown; switching back shows the active account window again.
- Bot form → `create_bot` (`accountId`, `name`, `role`, `roleCard`, `outputFormat`, `privateMemory`).
- Project form → `create_project` (`name`, `brief`, `goal`, `memberBotIds:[botId]`, `graph:null`,
  `maxDispatches`); the created project is auto-selected.
- Workbench view: header (name, status · dispatches/max · goal, 开始/暂停/继续, 运行中…),
  **node canvas** (auto layered left-to-right by longest path, SVG bezier edges with
  `from.port → to.port` tooltips, cards draggable with layout saved to
  `localStorage["musedesk.layout.<projectId>"]`), state badges per node, attempt / bot name
  in the card meta, output preview (220 chars) or error text, approve / reject buttons on
  `waiting_human` gates, **events** list (newest first, `HH:MM:SS kind text`) and **artifacts**
  list (click → `project_artifact_text` preview overlay).
- `project-changed` event (emitted by `project_start/resume/pause/human_decision`) updates the
  open project in place.
- New commands: `accounts_set_visible`, `project_artifacts` (lists `artifacts/*.md`),
  `project_artifact_text` (reads one bare file name, rejects separators / `..`).
- `scripts/ui_smoke.mjs` — headless Chrome/Edge smoke test: loads the real `ui/` files with a
  fake `window.__TAURI__` backend, clicks through tab switch → create bot → create project →
  start → artifact preview → card drag → human gate approve → back to accounts, and asserts
  the DOM (51 assertions).

### P5 — editable canvas (add / delete nodes, connect ports, pick Bot, edit config)

- `musedesk-core/src/catalog.rs` — `node_catalog()` / `kind_info(kind)` / `is_executable(kind)`:
  for every `NodeKind` (14) the palette gets `{ kind, label, inputs, outputs, executable,
  defaultConfig }`. Ports are derived from `domain::node_ports`, so the UI never hard-codes a
  port table. `executable` was true only for `input_text` / `bot_chat` / `human_gate` /
  `output_file` in P5 (the other 10 were marked "执行器未支持"); P6 raises it to 10 kinds, and
  **P7 makes every kind executable (14/14, `is_executable` = `NodeKind::ALL.contains(&kind)`)**.
- Shell command `graph_catalog` (registered in `main.rs`) returns `node_catalog()`.
- `update_project { graph }` semantics (`projects.rs`): a **changed** graph drops `state.json`,
  sets `status = idle`, `dispatches = 0`, `completed_at = null` and appends a
  `project.graph_updated` event (`"<n> nodes / <m> edges"`); `cache.json` is kept, because cache
  keys are content-addressed (untouched nodes still hit on the next run). An identical graph or an
  invalid graph (cycle / bad port / type mismatch / duplicate id) leaves the run state untouched.
- UI (`apps/desktop/ui/app.js`):
  - **palette** (`＋ 节点` → `#wb-palette`): one button per catalog kind; adds a node with a
    unique id (`in`, `bot`, `pool`, `concat`, … then `bot2`, …), the catalog `defaultConfig`
    (`bot_chat.botId` / `bot_pool.botIds` default to the first enabled Bot), a title = label, and
    parks the card below the current layout (saved in `localStorage`).
  - **ports**: each card renders its input ports (left, from catalog) and output ports (right);
    click an **out** port → linking mode (hint bar + `.active` on the source, `.target` on all
    input ports) → click an **in** port → edge added. Local checks: unknown port, port type
    mismatch (text/json/file/any), duplicate edge. Cycles / anything else is rejected by the
    backend and the `invalid graph: …` message is shown in `#wb-edit-error` (the canvas reloads
    the persisted graph on failure).
  - **edges** are anchored to the live port DOM rects (so they follow the actual port, not a
    fixed card height); clicking an edge deletes it (confirm).
  - **node card** gets a `✕` delete button (removes the node + its incident edges).
  - **inspector** (`#wb-inspector`, right side): appears when a card is selected — title, Bot
    select for `bot_chat`, multi-select checkboxes for `bot_pool`, raw `config` JSON textarea
    (invalid JSON rejected client-side), 保存 / 删除节点. P7.1 adds typed fields per kind:
    `input_file.path`, `merge_judge.judgeBotId` (select, empty = keyword scoring),
    `loop_map.template` + `maxItems`, `subgraph.projectId` (select of the other projects),
    `trigger_schedule.cron` — each writes into the config JSON (blank deletes the key).
  - every mutation is written back with `update_project { id, patch: { graph, memberBotIds } }`;
    `memberBotIds` is re-derived from `bot_chat.botId` + `bot_pool.botIds` + `merge_judge.judgeBotId`.
  - `重排` clears `localStorage["musedesk.layout.<projectId>"]`; `Esc` cancels linking.
- `scripts/ui_smoke.mjs` — fake backend grows `graph_catalog` + `update_project` (mirrors
  `validate`: ids / ports / direction / types / cycle, and drops `state` on a changed graph);
  135 assertions (52 new for P5, 21 for P7.1 inspector fields, 9 for P8 cancel, 2 for P8.1 cancel
  while a blocking step is in flight — the fake backend also handles `project_cancel`).

### P6 — multi-bot execution (`bot_pool` fan-out, `merge.*`, `branch_if`, `transform`)

- `executor.rs` `run_pool` — `BotPool` fans its `task` out to every bot in `config.botIds`
  (falling back to `project.member_bot_ids` when the list is empty; duplicates dropped, declared
  order kept). Each worker is dispatched as a **`BotChat`** request built by the new
  `chat_request_for` (own role card / output format / private memory + project brief + rolling
  summary + `task`/`context` inputs), so the existing `WebviewRunner` path works unchanged.
  Workers run **sequentially** — one dispatch activates a real account webview and takes focus,
  so overlapping them would fight over the stage and the reply DOM.
  - per-worker reply → `finalize_reply(…, Some(bot_id), …)` writes
    `artifacts/<pool>-<bot>-<attempt>.md` (`Store::write_artifact_tagged`) and emits
    `node.pool_worker` (`bot_id` set, text `done (status=…, N chars)` / `failed: …`).
  - node output: `{ out: [ { botId, name, status: "done"|"failed", contract, text | error } ], candidates: […], ok, failed }`
    — `out` is the array the merge nodes read; `contract` is the parsed `## ARTIFACT` status
    string (`done` / `blocked` / …), `status` is whether the worker call itself succeeded.
  - partial failure keeps the survivors (`status=failed` entries are skipped by the merges); only
    an all-failed pool returns `Err("bot_pool <id>: all N worker(s) failed: …")` → `NodeFailed`
    (reducer retries the whole pool up to `max_attempts`).
  - **deterministic failures do not retry** (`NodeFail::config` → `GraphInput::NodeFailed
    { retryable: false }`): a malformed `config.botIds` (`must be …`), an empty roster with no
    project members (`no bots configured`), or a roster with **no runnable worker** (every id
    unknown or disabled → `bot_pool <id>: no runnable worker (N configured bot(s), all unknown
    or disabled)`) fails the node on its first attempt — no `node.retrying`, no second dispatch.
    Same rule for the other deterministic kinds: `bot_chat` with a missing / unknown / disabled
    `botId`, a `transform` template that is not valid JSON after substitution, and a merge node
    with `no usable candidates` (the retry reuses frozen inputs, so the result cannot change).
    Runtime failures (runner error, empty reply, all workers failed, artifact/event I/O) stay
    retryable (`retryable: true`, the `#[serde(default)]` value for older payloads).
    ⚠️ disabling every worker of a running pool therefore **ends the project** on the first
    attempt (`Failed`) instead of retrying — re-enable the bot and edit the graph (a graph change
    resets `state.json`) to run it again.
  - each retry of an all-failed pool re-fans-out and charges `Fanout` (`workers - 1`) again, so a
    pool that keeps failing costs `max_attempts` × `workers` dispatches (2 bots × 2 attempts with
    a 4-node graph = `in` 1 + attempt1 2 + attempt2 2 = 5); pinned by
    `pool_worker_with_an_empty_reply_is_a_failed_candidate`.
  - a worker whose reply is only an `## ARTIFACT` block (empty body) falls back to the trimmed
    raw reply as its candidate `text`, so `merge_concat` does not fail with `no usable candidates`.
    If the raw reply is empty too (empty / whitespace-only reply) the worker is counted as
    **failed** (`error: "empty reply"`, `status: "failed"`), so `ok` never counts a candidate the
    merges cannot use.
  - **a partially failed pool (`failed > 0`) is not cached** (`cacheable(kind, value)`): the
    output is degraded, so a rerun re-dispatches the pool instead of replaying the partial result
    from `cache.json` (before this, one transient timeout dropped a bot from that node forever).
  - `config.botIds` must be an array of bot id strings — `null` / missing = empty (fall back to
    `project.member_bot_ids`), anything else (string, object, non-string element) is a config
    error `bot_pool <id>: config.botIds must be …` and fails the node without dispatching.
  - fan-out charges the budget: new `GraphInput::Fanout { node_id, extra, now }` adds
    `workers - 1` to `state.dispatches` (a 2-bot pool = 2 dispatches). Only **known + enabled**
    bots are counted (unknown/disabled ids fail as workers without being charged), and the charge
    happens *before* the worker loop so a mid-loop event-write error cannot skip the accounting.
- budget window (`graph.rs`): `GraphState.budget_window` (size of one window, default =
  `project.max_dispatches`) + `GraphInput::Resume` grants **one more window** when
  `dispatches >= max_dispatches` (`max_dispatches = dispatches + window`, event
  `project.budget_extended` text `max_dispatches <from> -> <to>`). Before this, a pool that
  overran the cap left the project `Paused` forever: `resume` re-tripped the same gate on the
  next enqueue and the UI has no `maxDispatches` editor. `Executor::load_state` never shrinks
  `max_dispatches` back to the project default (`max(project, state)`) **while the project budget
  is unchanged**, so the raised cap survives a restart. **Editing `project.max_dispatches`**
  (`state.budget_window != project.max_dispatches`) starts a new window on the next load:
  `budget_window = project.max_dispatches`, and
  - **raising** the budget (`new > old window`): `max_dispatches = max(state cap, new budget)` —
    a cap a `Resume` already extended keeps its headroom (window 3 → cap 8 after a resume at 5;
    raising to 4 leaves the cap at 8, it is **not** re-based onto `dispatches`);
  - **lowering** the budget (`new < old window`): `max_dispatches = max(dispatches, new budget)`
    — the smaller budget takes effect, but the cap never drops below what was already dispatched.
  - upgrade note: `role_salt` now hashes the 4-tuple `(id, role_card, output_format,
    private_memory)`, so a `state.json` / `cache.json` written before P6 no longer matches: the
    saved state is discarded and rebuilt (in-flight project returns to Idle, `dispatches` = 0)
    and old cache entries become unreachable — an expected one-time invalidation.
- `node.dispatched` is queued **before** `RunNode` in `enqueue_ready`, so the event log reads
  `node.dispatched → node.pool_worker → node.completed` (previously the dispatched event landed
  after the node had already finished).
- `run_pure` grows five deterministic evaluators (no runner, no LLM):
  - `merge_concat` — joins the usable candidate bodies with `\n\n` → `{ out, count }`
  - `merge_vote` — tallies bodies on `normalize_vote(text)` (case / width / whitespace /
    punctuation folded; `winner` and `tally[].text` keep the first-seen trimmed spelling, each
    tally entry carries `key`), winner = highest count (first-seen wins ties) →
    `{ out: { winner, count, total, tally } }`
  - `merge_judge` — splits `criteria` on whitespace / `,`/`，`/`;`/`；`/`、`/`|`/`/` into keywords
    (keywords shorter than 2 chars are dropped — as substrings they matched almost everything),
    scores each body by keyword hits (case-insensitive), winner = highest (first wins ties) →
    `{ out, score, keywords, scores }`. `criteria` on the port: a non-empty string is used as
    is; an object contributes its `out` field, falling through to `text` when `out` is missing,
    `null` or blank (each is filtered on non-blank text); if neither yields text, or the port is
    not connected / carries something else, `config.criteria` is used instead).
  - all three merge nodes report `no usable candidates (<n> received, all failed or empty)` when
    nothing survives (the count is the number of candidates that arrived).
  - `branch_if` — `config.field` reads a key out of a JSON input (empty field = the whole text);
    `config.equals` empty = truthy check, otherwise equality. Emits **only** the taken port
    (`{ "true": … }` / `{ "false": … }`) so the untaken branch is `Skipped` downstream.
  - `transform` — `config.template` with `{{in}}` substitution, parsed as JSON; empty template =
    parse the input as JSON (fallback `{ "text": … }`) → `{ out }`.
- `graph.rs` — `check_terminal` now treats a **`Skipped` sink** as settled (`Done | Skipped`):
  before this, any graph with a `branch_if` could never reach `project.completed` (the untaken
  sink stayed `Skipped` forever while nothing was running).
- `catalog.rs` — `is_executable` now covers `bot_pool` / `merge_concat` / `merge_vote` /
  `merge_judge` / `branch_if` / `transform` (10 of 14 kinds); `bot_pool` label is now
  "Bot 池（扇出）" (it is sequential, not parallel).
- `store.rs` — `write_artifact_tagged(project, task, tag, attempt, text)` →
  `{task}-{tag}-{attempt}.md`. Both `task_id` and `tag` go through `safe_component`: unicode
  alphanumerics plus `-`/`_` are kept, everything else (including `/`, `\`, `.`, `:`, spaces)
  becomes `_`, empty → `_{16hex}` (hash of the empty string, so it cannot collide with a literal
  `_` id), so a node id from the graph JSON cannot escape `artifacts/`.
  When anything was replaced the component gets a **full 64-bit FNV-1a** hash of the original
  appended (`{:016x}`, 16 hex — P7; was 8 hex) so two raw ids that sanitise alike (`a/b` vs `a_b`)
  do not overwrite each other; clean ids keep their plain name (`out` → `out`).
- Tests: `tests/p6_pool.rs` (17 → 22 in P7: merge no-candidates / bot_chat config errors /
  OutputFile I/O retryable / R6 mid-loop event-write failure / R5b overrun) + `graph_flow` +5
  (`skipped_branch_sink_still_completes_the_project`,
  `fanout_input_charges_extra_dispatches_to_the_budget`, `resume_after_budget_exhaustion_grants_another_window`,
  `non_retryable_failure_fails_immediately_without_a_retry_dispatch`,
  `node_failed_retryable_defaults_to_true_for_old_payloads`),
  catalog test now pins all 14 executable kinds (0 inert); `p3_flow` pins
  `node.dispatched` before `node.completed` and `role_salt` tracking `private_memory`.

### P7 — every palette kind executes (gap close, no release package)

- **`input_file`** (pure) — `config.path` is required (`input_file <id>: config.path is required`
  → config error, no retry). `resolve_project_path` rejects absolute paths
  (`path <rel> must be relative to the project directory`) and any `..` / `Prefix` component
  (`path <rel> must stay inside the project directory`) — purely lexical, no `canonicalize`, so a
  symlink inside the project dir is not resolved — then reads `<projectDir>/<path>` via
  `fs::read_to_string` (I/O failure → retryable `input_file <id>: cannot read <rel>: <e>`).
  Output `{ out: <text>, path: <rel>, bytes: <len> }` (UTF-8 text only; `bytes` = `text.len()`).
- **`loop_map`** (pure) — `list` input must be a JSON array (any element type: strings stay raw,
  non-strings are `to_string()`-ed; a JSON-encoded array string is also accepted; `null` = empty),
  anything else → `loop_map <id>: list input must be a JSON array` (non-string non-null values add
  `, got <value>`). `config.maxItems` (default 10, floored at 1) truncates. Template = non-empty `template`
  port string, else `config.template`, else `"{{item}}"`; substitutes `{{item_json}}` (JSON-encoded
  value), `{{item}}` (raw string), `{{index}}` (0-based). Output
  `{ out: [String], count, truncated }`. No sub-graph iteration: the mapped strings are data.
- **`trigger_schedule`** (pure) — there is no cron daemon; the node fires whenever the executor
  drives it. Output `{ out: <now as text>, firedAt: <now>, cron: <config.cron> }`.
- **`subgraph`** — `config.projectId` is required; pointing at itself, nesting deeper than
  `MAX_SUBGRAPH_DEPTH = 3`, or an unknown project is a config error (no retry). Runs the child
  project through `Executor::nested(store, child, bots, depth + 1)` — fresh `GraphState`, empty
  cache, own notifications — with `child.start(now, runner)`. If the child fanned out, the parent
  is charged `GraphInput::Fanout { extra: child.dispatches }` (a child's dispatches count against
  the parent budget). A failed child is a retryable error `subgraph <id>: project <pid> failed (…)`;
  a child that is not `Completed` (paused / waiting for a human decision) is a config error
  `… did not complete (paused / waiting for a human decision)`. A cancelled child is a config
  error `subgraph <id>: project <pid> was cancelled (<n> dispatch(es))`. Sink output: one sink → its `out`
  port value; several sinks → `{ <sinkId>: <value> }`. Output `{ out, projectId, dispatches }`.
  Limits: the child does not receive the parent node's `in` ports, and the child's budget is its
  own (an overrun inside the child pauses the child, not the parent).
- **`merge_judge` with a judge bot** — new `config.judgeBotId` (or `judge_bot_id`): when set,
  `run_node` routes to `run_judge` instead of keyword scoring. Unknown / disabled judge bot →
  config error; `no usable candidates` → config error. The judge is asked via
  `chat_request_for(node_id, title, config, judge_inputs, attempt, judge_bot)` with the task
  `你是评审。根据下面的评审标准，从候选中选出最好的一份。\n评审标准：{criteria}\n候选：\n{i}. [{botId}] {text}\n只回复入选候选的编号（1 到 N 之间的一个整数），不要解释。`;
  a runner error / contract error is retryable. `parse_choice` takes the **first ASCII digit run**
  in the reply and requires `1..=N`, otherwise the node fails retryable
  (`merge_judge <id>: judge bot <bid> did not name a candidate number (1..=N): <reply>`).
  Output `{ out, choice, judge, score, keywords, scores: [{ botId, score, choice }] }`.
- **`transform` escaping** — `{{in_json}}` embeds the input parsed as JSON (falling back to a JSON
  string literal), `{{in_str}}` embeds the JSON-string-escaped text **without** the quotes, and
  `{{in}}` stays the raw legacy substitution (order: `in_json` → `in_str` → `in`).
- **`branch_if` dotted fields** — `lookup_field` checks an exact top-level key first, then walks
  `.`-separated segments through objects (`data.verdict` reads `inputs.data.verdict`).
- **R5b overrun** — `load_state`'s raising branch now uses `st.max_dispatches.max(project.max_dispatches).max(st.dispatches)`:
  raising the budget over an already-overrun run can no longer leave the cap below the number of
  dispatches already spent (cap 3, dispatches 5 → raise to 4 gives cap 5, then `resume` extends to 9).
- **R6 event-write test seam** — `Executor` grows `depth`, `event_writes`, `event_fail_at` and
  `#[doc(hidden)] pub fn fail_event_write_at(&mut self, n: u32)`; the n-th `record_event_bot` call
  returns `Err("injected event write failure")`. Pinned by
  `pool_mid_loop_event_failure_retries_the_pool_and_recharges_fanout`: the first worker's
  `node.pool_worker` write fails → the whole pool retries (workers called `[b1, b1, b2]`,
  `dispatches == 7` = in 1 + attempt1 (pool 1 + extra 1) + attempt2 (pool 1 + extra 1) + … + out 1,
  `node.retrying.text == "injected event write failure"`).
- `safe_component` hash suffix is now 16 hex (`{:016x}`, full 64-bit FNV-1a; was 8 hex / 2^-32).
- Tests: new `tests/p7_kinds.rs` (9) + `p6_pool` 17 → 22 + `graph_flow` catalog/16-hex assertions
  (25). Total Rust tests: **106** (was 92). `scripts/ui_smoke.mjs` catalog fixture marks all 14
  kinds `executable: true` and asserts 0 reducer-only palette entries (103 assertions).

### P7.1 — `input_file.out` is `text` + typed inspector fields for the new kinds

- **port type fix** (`domain.rs`): `input_file` emitted the only `File` port in the palette, and
  `validate` only lets `Any` inputs accept a mismatched type — so a file node could only reach
  `output_file.content` / `human_gate.in` / `subgraph.in`, never `bot_chat.task`, `transform.in`,
  `branch_if.in` or `merge_judge.criteria`. `out` is now `Text` (what the executor actually
  emits: `{ out: <text>, path, bytes }`) and the `File` variant is gone (`PortType` = Text / Json /
  Any; no catalog port is `"file"` any more). `text → json` still mismatches: `input_file →
  merge.candidates` / `loop_map.list` needs a `transform` in between.
- **inspector** (`ui/index.html` + `ui/app.js`): rows `#ins-path-row`, `#ins-judge-row`,
  `#ins-loop-row` (`#ins-template` + `#ins-max-items`), `#ins-sub-row` (`#ins-sub-project`) and
  `#ins-cron-row` are toggled per node kind and fill from `node.config`; a new `setCfgField(key,
  value)` writes into the config JSON textarea (empty value deletes the key so the executor
  default applies). `subgraph`'s select hides the current project (no self-reference) and shows
  `（未知项目：<id>）` for a stale id. `memberBotIdsOf` now also collects `merge_judge.judgeBotId`.
- Tests: `graph_flow` +1 (`input_file_out_is_text_and_feeds_bot_chat_and_transform` → 26, and
  `validation_rejects_cycles_and_bad_ports` now uses `input_file → merge_concat.candidates` as its
  mismatch case); `ui_smoke` 103 → 124 (path row / judge select / template+maxItems / subgraph
  select excluding self / cron, each asserted through to the saved graph config).
  **Total Rust tests: 107** (was 106).

### P8 — execution semantics: cancel, `subgraph` isolation, normalised vote, one-pass templates

- **Cancel (cooperative stop)**
  - `graph.rs`: `NodeState::Cancelled` (`snake_case` → `cancelled`) and `GraphState.cancelled`
    (`#[serde(default)]`). New `GraphInput::Cancel { now }` marks every node that has not settled
    (`Idle | Queued | Running | WaitingHuman`) as `Cancelled` (`finished_at = now`), clears
    `paused`, emits `project.cancelled` (text `<n> node(s) stopped`) + a `Notify` `info`:
    `project cancelled`.
  - `Cancel` is **terminal**: once `cancelled`, `Start` / `Pause` / `Resume` / `Cancel` are no-ops
    (no events, no dispatches) and `enqueue_ready` / `check_terminal` return immediately. A
    `NodeCompleted` / `NodeFailed` / `HumanDecision` arriving after the cancel is ignored (the node
    is no longer `Running` / `WaitingHuman`), and `Cancel` on a `completed` / `failed` project is a
    no-op. `domain.rs` gains `ProjectStatus::Cancelled` (`"cancelled"`); `sync_project` maps
    `failed` → `cancelled` → `completed` → `paused` → `running` → `idle`. To run the graph again,
    edit it (a graph change drops `state.json`) or create another project.
  - Cross-command delivery: `project_start` runs the whole `chain` synchronously on a
    `spawn_blocking` thread (one `bot_pool` worker is a real webview turn — minutes), while
    `project_cancel` is a *different* command with its own `Executor`. The request therefore
    travels through the project directory: `Store::request_cancel / cancel_requested /
    clear_cancel / cancel_flag_path` → `projects/<id>/cancel.flag`.
  - `executor.rs`: `poll_cancel()` returns `true` when already `cancelled`; a **nested** executor
    (`!persist`) never reads or clears the child's flag; otherwise when it sees the flag
    it clears it, applies `GraphInput::Cancel` to *this* executor's in-memory state and records the
    emitted events / notifications. Checkpoints: the `Command::RunNode` arm of `chain` (right
    before dispatching the next node — the `EmitEvent`s already queued, such as
    `node.completed`, are written first so the log stays truthful), right after `run_node` returns
    (so the remaining queued `node.dispatched` / sibling `RunNode` cmds are dropped), and
    `run_pool` before every worker and once after the loop. `run_node` drops a half-finished
    outcome when `self.state.cancelled` (the node is already `Cancelled`).
    `Executor::cancel(now, runner)` clears the flag and applies `Cancel`; `advance` clears a
    leftover flag after **any** persisted run (a flag dropped during the last node would otherwise
    cancel the *next* run).
  - Accounting: `Fanout` still charges `planned - 1` up front (F5: a mid-loop failure must not skip
    the bookkeeping) and a cancelled node does **not** refund dispatches — a 3-worker pool
    cancelled after worker 1 reports `dispatches = in 1 + pool 1 + extra 2 = 4`.
  - Desktop shell: `bot_cmds.rs` keeps `running_projects()` (`Mutex<HashSet<String>>`); steps are
    exclusive per project — `run_project_step` claims the id with `RunningGuard::try_enter`
    (check-and-insert under one lock) and fails with `STEP_BUSY` (`项目正在运行：等当前步骤结束后再试`)
    instead of building a second `Executor` over the same `state.json` (P8.3; see the Third pass
    below). `project_cancel` first drops `cancel.flag`; when `is_running(project_id)` — or when
    `run_project_step` comes back with `STEP_BUSY`, i.e. a step entered between the check and the
    claim — it **only** reports the state on disk (no second `Executor` writing `state.json`
    underneath the live one); otherwise it runs `run_project_step(… exec.cancel(…)`. Registered in
    `main.rs`.
  - UI: `#wb-cancel`（取消）with `disabled = !(wb.busy || st === "running" || st === "paused")`
    (P8 shipped it as `st !== "running" && st !== "paused"`; the real shell showed that a blocking
    step leaves `project.status` at its pre-step value — `idle` for a fresh `project_start` — while
    `wb.busy` is true, so the button was disabled for the whole run; see P8.1). Its handler bypasses
    `runStep` (which returns early while busy) and adopts the returned report only when idle.
    `style.css` adds `.state-cancelled` (badge + border).
- **`subgraph` no longer writes into the child project** (`Executor.persist`): `new()` sets
  `persist = true`, `nested()` sets `false`. `advance` only calls `save_project` / `save_state` /
  `save_cache` when `persist`; `record_event_bot` returns `Ok(())` without appending to the child's
  `events.jsonl` (and without advancing the R6 test-seam counter); `finalize_reply` and
  `OutputFile` skip `artifacts/` writes when `!persist` (the returned values are unchanged). The
  invocation is logged on the **parent** log instead: `node.subgraph` with
  `project <pid>: <n> dispatch(es), completed=… failed=… cancelled=…`. The child's own
  `project.json` / `state.json` / `cache.json` / `events.jsonl` / `artifacts/` stay byte-identical.
  The child cache is still not shared (every subgraph run recomputes).
- **`merge_vote` normalised tally**: the tally key is `normalize_vote(text)` — full-width ASCII
  (U+FF01..U+FF5E) folded to half-width, U+3000 → space, lowercased, whitespace runs collapsed to
  one space, ASCII punctuation and common CJK punctuation (`，。！？；：、（）【】《》“”‘’…—·～`)
  dropped. `winner` and `tally[].text` keep the **first-seen** spelling (trimmed) and each tally
  entry carries the new `key` field. So `用 Rust 写` / `  用  RUST 写！ ` / `用 Rust 写。` are one
  bucket (count 3). No stemming / similarity — distinct wording stays distinct.
- **One-pass templates** (`fill_template`): `transform` (`{{in_json}}` / `{{in_str}}` / `{{in}}`)
  and `loop_map` (`{{item_json}}` / `{{item}}` / `{{index}}`) scan the template left to right and
  substitute the first token that matches at each position; substituted values are never rescanned,
  so an input containing `{{in}}` / `{{item}}` stays literal (chained `str::replace` expanded it a
  second time).
- Tests: `graph_flow` 26 → 29 (`cancel_stops_every_unsettled_node_and_is_terminal`,
  `cancel_also_stops_a_paused_or_waiting_project`, `cancel_does_not_rewrite_a_finished_project`);
  `p6_pool` 22 → 26 (`merge_vote_normalises_case_width_whitespace_and_punctuation`,
  `cancel_flag_stops_a_pool_between_workers`, `cancel_flag_before_start_dispatches_nothing`,
  `cancel_flag_during_the_last_node_is_dropped_when_the_project_completes`);
  `p7_kinds` 9 → 12 (`subgraph_does_not_overwrite_the_child_projects_saved_state`,
  `transform_and_loop_map_substitute_in_one_pass`,
  `subgraph_ignores_and_preserves_the_childs_cancel_flag`). `ui_smoke` 124 → 133 (9 P8 assertions: the
  cancel button in idle / running / cancelled, the `project_cancel` argument, 3 cancelled cards +
  1 done card, the cancelled badge's computed style, `cancelled` in the status line).
  **Total Rust tests: 117** (was 107).

### P8.1 / P8.2 / P8.3 / P8.4 / P8.5 / P8.6 / P8.7 / P8.8 — real-shell end-to-end (Tauri 2 window + WebView2)

Ran the real `musedesk-desktop.exe` (debug build) with the real `WebviewRunner` against a local
mock Muse chat page (`verify-shell/mock_muse.py`, `127.0.0.1:8765`), two accounts (`mock-A` / `?tag=A`,
`mock-B` / `?tag=B`) and two bots bound to them:

- **single `bot_chat`**: `completed`, 3 dispatches, `in/bot/out` done, `bot-1.md` + `out-1.md`
  artifacts, the mock received the full `assemble_prompt` (`# 你的角色` … `# 输出契约`).
- **`bot_pool` + `merge_vote`**: `completed`, 5 dispatches, two `node.pool_worker` events (bot A then
  bot B, 5.5s apart — one webview turn each), `pool-bot-<id>-1.md` × 2 + `out-1.md`, `merge_vote`
  tally `total=2` with two distinct normalised keys (1:1 → first-seen winner).
- **cancel mid-run**: a pool with `delay=6000` in the input, `#wb-cancel` clicked at 1.3s → `cancel.flag`
  on disk, run stopped before worker B: `cancelled`, 3 dispatches, `in done / pool cancelled /
  merge cancelled / out cancelled`, `project.cancelled` event, flag consumed, mock saw only bot A.
- **`subgraph`**: parent `in → subgraph → out` + child `in → transform`: parent `completed`, 5
  dispatches, `node.subgraph` event on the parent log, `out-1.md` = `{"msg":"hello world"}`, the child
  dir byte-identical before/after (only `project.json` + empty `artifacts/`, status still `idle`).

The live run exposed one UI bug and it is fixed here: `#wb-cancel` was disabled for the whole
blocking step (see the P8 bullet above). `cancelBtn.disabled = !(wb.busy || st === "running" ||
st === "paused")`; `ui_smoke` gained 2 assertions (133 → **135**: cancel clickable and start disabled
while `wb.busy` on an idle project). Reverting just that line fails
`P8: cancel enabled while a step is in flight on an idle project` (134 passed, 1 failed).

Second pass on the same shell build (P8.2 — no source change, `ui_smoke` still 135) — the rest of
the executor surface, driven through the real workbench buttons:

- **`human_gate` + pause / resume / approve** (`in → gate → bot_chat → out`): `project_start`
  returns `status=running` with `gate` `waiting_human` (1 批准 + 1 驳回 button, pause/cancel
  clickable, resume disabled); `#wb-pause` → `paused` (+`project.paused`), `#wb-resume` → `running`
  (+`project.resumed`); clicking 批准 on the card runs the bot turn (~4.7s) → `completed`,
  3 dispatches, `in/gate/bot/out` done, `node.human_approved` event, `bot-1.md` + `out-1.md`.
  `human_gate` itself costs no dispatch (3 = in + bot + out).
- **reject** (`project_human_decision {approve:false, note:"驳回测试"}`): `gate` `failed` with that
  error, `out` `skipped`, `status=failed`, `node.human_rejected` + `node.skipped` + `project.failed`.
- **`input_file`** → `out-1.md` = the file's exact text (`note.txt` in the project dir);
  **`loop_map`** (3 items, `maxItems:2`, `{{index}}:{{item}}`) → `["0:a","1:b"]`;
  **`trigger_schedule`** → the `now` timestamp; **`branch_if`** (taken) → `"yes"`, (not taken) →
  `out` `skipped` with `status=completed` + `node.skipped`; **`merge_judge`** with
  `criteria:"[B]"` → winner is bot B's reply (1 hit vs 0), 5 dispatches, ~9.7s (two webview turns);
  **`merge_concat`** → `out-1.md` = A's reply + `\n\n` + B's reply.
- All 14 node kinds now have a `done` instance in a real-shell project. Not exercised in the shell
  at that point: a `subgraph` child with more than one sink — added in the seventh pass below. The
  驳回 *button* was added in the sixth pass (CDP Page domain); `merge_judge.judgeBotId` in the
  fourth pass.

Third pass (P8.3 — a step is now exclusive per project; `ui_smoke` still 135, `cargo test -p
musedesk-desktop` 1 passed). The real shell reproduced the missing `is_running` guard on
`project_pause` / `project_resume`: a `pause` 1.2s into a `bot_pool` step returned `paused` and
wrote `state.json` / `project.paused`, then the in-flight step overwrote it with `completed`; a
`pause` then `resume` pair built a second `Executor` over the same paused snapshot, so both ran
the pool (mock saw `A,A,B,B`, `events.jsonl` got two `project.completed`, dispatches accounted
once). Fix: `RunningGuard::try_enter` is an atomic check-and-claim inside `run_project_step`;
`project_start / resume / pause / human_decision` now fail with `项目正在运行：等当前步骤结束后再试`
(STEP_BUSY) while another step is in flight for that project, and `project_cancel` falls back to
its "cancel.flag only" path on that error. After the fix the same scripts show pause/resume
refused, 2 mock sends, one `project.completed`; cancel mid-run and gate pause/resume/approve
regressions unchanged.

Fourth pass (P8.4 — `merge_judge.judgeBotId`, no source change, `ui_smoke` still 135). The mock
page now answers `?tag=J` (or `?reply=<text>`) with a scripted `2` instead of the echo, and a
third account `mock-J` / bot `mock-bot-J` (role `judge`) runs it in the shell:
`in → pool{A,B} → merge_judge{judgeBotId:J, criteria:""} → out` → `completed`, 5 dispatches
(in + 2 pool + judge + out), 3 serial mock sends A → B → J, the judge prompt carries the numbered
candidates, `judge-1.md` = `2`, `runs.judge.output` = `{choice:2, judge:<botJ>, score:0, scores:[…]}`,
`out-1.md` = B's reply (candidate 2). As of P8.4 (fourth pass) these were unit-only (p7_kinds
`judge_bot_picks_a_candidate_by_number`): reply `"2"` / `"选 1"` / unknown judge bot / unparseable
reply (retryable); a disabled judge bot, a single candidate and more than nine candidates were not
covered anywhere. All of those edges were later run in the real shell in the eighth pass (P8.8).

Fifth pass (P8.5 — concurrency stress + per-account turn lock; `cargo test -p musedesk-desktop`
2 passed, `ui_smoke` 135). Two projects started in the same JS tick: with **different** accounts
(bot A / bot B) both complete in parallel (mock sends 5–334 ms apart, each project gets its own
echo — the two webviews are independent); with the **same** account (both bot A) the pre-fix
build lost one prompt entirely (mock saw only `同号P3 樱桃派`, never `同号P4 柠檬派`) and both
projects finished with the *same* reply bubble (`#11`) in 6.5 s. Fix: `account_turn_lock(account_id)`
(`Arc<Mutex<()>>` per account) held in `WebviewRunner::run` around the whole webview turn — the
second dispatch on the same account waits instead of typing over the first prompt (12.76 s, two
sends 6.2 s apart, `#3` / `#5`), other accounts are unaffected. Not covered by that lock:
`broadcast_prompt` / `handoff_conversation` and the raw `theater_*` commands drive the same
account window directly.

Sixth pass (P8.6 — the 驳回 button / `window.prompt` dialog, no source change, `ui_smoke` 135).
The 驳回 button calls `window.prompt("驳回理由（可选）", "")` before `runStep("project_human_decision", {approve:false, note})`,
so the modal blocks the renderer (and any later `Runtime.evaluate` on the same socket). The CDP helper
now has `on(method, fn)` / `send(method, params)` (fire-and-forget, for the blocked evaluate) /
`call(method, params)`; the driver does `Page.enable` → `Page.javascriptDialogOpening` →
`Page.handleJavaScriptDialog` → clicks `.node-card .node-gate button:not(.ok)`. Fill-in: dialog
`{type:"prompt", message:"驳回理由（可选）", defaultPrompt:""}`, accepted with
`promptText:"驳回：理由从对话框填入"` → `status=failed`, `gate` failed with that text,
`node.human_rejected` text = that text, `bot`/`out` skipped, 1 dispatch, 8 events, no artifacts, 0 mock
sends. Dismiss: `accept:false` → prompt returns null → `note=null` → `gate.error="rejected by human"`,
`node.human_rejected` text `null`, same shape. Re-run for reproducibility: `proj-1a2882200fa-8` /
`proj-1a28822050c-9`, same results, stdout in the out-of-repo `verify-shell/run14.out`.

Seventh pass (P8.7 — `subgraph` with several sinks; one new test in `p7_kinds` (12 → 13;
crates total 117 → 118 = core 29 + runtime 89, desktop crate has 2 more), no implementation change,
`ui_smoke` not re-run / still 135). The old gap note
said the `{sinkId: out}` aggregation was covered by a `p7_kinds` test — it was not: `sinks.len`
only appears in `executor.rs:1084`. New test
`subgraph_with_several_sinks_forwards_an_object_keyed_by_sink_id` + real-shell driver: child
`in("multi") → x(transform {"k":"x","v":"{{in}}"})` and `in → y(transform {"k":"y","v":"{{in}}"})`
(both sinks), parent `in("go") → sg(subgraph) → out` → `completed`, 6 dispatches
(in 1 + sg 1 + child 3 charged via `Fanout` + out 1), 10 events with
`node.subgraph sg "project …: 3 dispatch(es), completed=true failed=false cancelled=false"`,
`sg.output = {dispatches:3, out:{x:{k:"x",v:"multi"}, y:{k:"y",v:"multi"}}, projectId}`, `out-1.md`
is that two-key object, child dir byte-identical before/after (still `idle`), 0 mock sends.
Side note: a first run with a non-JSON transform template (`X:{{in}}`) also exercised the
child-failed path — `x`/`y` config error → `sg` `node.retrying` → attempt 2 → parent `failed`,
9 dispatches, `out` skipped.

Eighth pass (P8.8 — `merge_judge` edge cases, no source change, no rebuild, `ui_smoke` not
re-run / still 135). The mock page gained a `{seq}` placeholder inside `?reply=` (replaced by
a/b/c… from the page's bubble counter) because of a real limit found on the first run: the
webview baseline is the *text* of the last assistant bubble, so a retried judge that answers the
same unparseable text twice is treated as "no reply yet" and burns the full 240s
`REPLY_TIMEOUT_MS` (`node.failed 等待「mock-K」回复超时（240s）`). With `{seq}` the six scenarios
all ran through the real UI: A `pool{A,B} → judge{K(not-a-number-<x>)} → out` → `failed`, 5
dispatches, judge attempt 2, `judge-1.md` = `not-a-number-e` → `judge-2.md` = `not-a-number-g`,
`node.retrying` then `node.failed … did not name a candidate number (1..=2): "not-a-number-g"`,
16 events; B1 single candidate + `{N(2-<x>)}` → `failed`, 4 dispatches, `(1..=1): "2-a"` →
`"2-c"`, 14 events; B2 single candidate + `{L(1-<x>)}` → `completed`, `choice:1`, 4 dispatches,
14 events, `out-1.md` = A's reply; C `update_bot J {enabled:false}` → `failed` on **attempt 1**
with `merge_judge judge: judge bot … is disabled` (config error, no `node.retrying`), 4
dispatches, `finally` restores `enabled:true`; D1 11 candidates from a `transform` array +
`{J(2-<x>)}` → `completed`, `choice:2`, `out:"b"`, 11 `scores` (empty `botId` for plain-string
candidates), 3 dispatches; D2 same 11 candidates + `{M(11-<x>)}` → `choice:11`, `out:"k"`.
13 new mock sends in the pre-assertion six-scenario run, matching the webview turns of the six
scenarios. Driver: `verify-shell/run16_judge_abnormal.mjs` → `run16.out`.

The driver was then rewritten with per-scenario expectations and an exit code: `#wb-start` must
exist and be enabled, the 60s wait must end in `wb.busy=false` + a status other than idle/running
(else throw), and `verify()` asserts status / dispatches / event count / judge
state-attempt-error-choice-out-scores / out state / `node.retrying` presence / artifact names and
contents / empty `final.errs` / J restored to enabled. Any failure prints `FAILURES` and exits 1,
a clean run prints `ASSERTIONS all passed` and exits 0, and every log line is appended to
`run16.out` as it happens. Three runs on the mock: (1) on the P8.8 shell, A green, B1 failed only
on literal letters (pages keep their bubbles across runs — `2-e`/`2-g` instead of `2-a`/`2-c`),
then B2 hit the 60s terminal check because L's fixed `reply=1` equalled the bubble already on its
page (baseline filter again; `proj-1a28852e3e6-18` left `idle`, 8 events, no judge artifact) →
the shell (PID 27904) was killed and restarted (PID 37356, CDP 63857); L / M switched to
`reply=1-{seq}` / `reply=11-{seq}` and expectations became prefix + `^<n>-[a-z]$` + judge-1 ≠
judge-2; (2) the second run exited 1 on a single `[B2-single-ok] events 14 != 13` — B2's
`events.jsonl` has 14 lines (the first table and REVIEW rev19 said 13) → fixed expectation and
docs; (3) the third run (`proj-1a28856385d-6` … `proj-1a288571f35-b`) was green on all six
scenarios, `EXIT=0`, `ASSERTIONS all passed`; mock `events.jsonl` 65 → 100 (9 + 13 + 13). After
adding `re: "^2-[a-z]$"` to D1's `judge-1.md` expectation and an `EXIT <0|1>` trailer line, a
fourth run (`proj-1a2886119bb-c` … `proj-1a28861fd3f-11`) was green again (`SHELL_EXIT=0`,
`run16.out` 23 lines ending `EXIT 0`); mock 100 → 113. A seventh scenario **E** was then added
(`in → pool{A,B} → judge{judgeBotId:"bot-does-not-exist"} → out`, ghost not in `memberBotIds`):
config error on **attempt 1**, no `node.retrying`, `node.failed … unknown judge bot
bot-does-not-exist`, 4 dispatches, 13 events, `out` skipped, only the two `pool-bot-*` artifacts
(no `judge-*.md` / `out-*.md`). The seven-scenario run (`proj-1a28866fef5-12` … `proj-1a28867f6dd-18`)
was green: `ASSERTIONS all passed` / `EXIT 0` (`run16.out` 26 lines); mock 113 → 128 (+15).

Ninth pass (P8.8d — `subgraph` edges: a `Skipped` sink lands as `null`, and two-level nesting; no
source change, no rebuild, `cargo test -p musedesk-runtime --test p7_kinds` 13 passed). Driver:
`verify-shell/run17_subgraph_skipped.mjs` → `run17.out` (13 lines, `ASSERTIONS all passed` /
`EXIT 0`). S1: child `in("multi") → branch_if{equals:"multi"} → t / f` (both sinks) inside
`parent in → sg → out` → parent `completed`, 6 dispatches (in 1 + sg 1 + Fanout 3 + out 1), 10
events, `sg.output = {dispatches:3, out:{f:null, t:{k:"t",v:"multi"}}, projectId:<child>}`,
`out-1.md` = `{"f":null,"t":{"k":"t","v":"multi"}}`. S2 nesting: grandchild `in → gx(transform)`
(2 dispatches) → child `in → csg(subgraph{grand}) → cy(transform {"kk":"c","v": {{in_json}}})`
(5 = in 1 + csg 1 + Fanout 2 + cy 1) → parent (8 = in 1 + sg 1 + Fanout 5 + out 1),
`out-1.md` = `{"kk":"c","v":{"k":"g","v":"gg-deep"}}`. S3 re-runs the S1 child standalone:
`completed`, 3 dispatches, `f.state="skipped"` (attempt 0, output null), `node.skipped f` present
and no `node.dispatched f` (so the `null` is the skipped-branch value, not a failure). Child /
grandchild dirs are byte-identical before and after the parent runs (`project.json` stays `idle`);
`node.subgraph` event text `project <id>: N dispatch(es), completed=true failed=false cancelled=false`.

Tenth pass (P8.8e — three accounts at once; no source change, no rebuild, `p7_kinds` 13 passed).
Driver: `verify-shell/run18_three_accounts.mjs` → `run18.out` (14 lines, `ASSERTIONS all passed` /
`EXIT 0`). A third echo account `mock-C` (`?tag=C`) + `mock-bot-C` (worker) were created in the
shell; P0 warms C's webview (`completed`, 4.78s, mock +1). Phase 1 fires three `project_start`
invokes in the same JS tick on `in → bot_chat → out` with `delay=3000`: P1 botA `苹果派`,
P2 botB `香蕉派`, P3 botC `樱桃派` → all three `completed`, 3 dispatches / 10 events each, wall
elapsed 6438 ms, and the three mock sends land within **1 ms** of each other (`ts`
`…108539/539/540`; first run 5 ms) — each prompt carries only its own marker and each `out-1.md`
only its own `[A] echo:` / `[B] echo:` / `[C] echo:`. P4 re-runs botA alone afterwards
(`completed`, 4.845s) to show the account is still healthy. Note: one turn has ~4.6s of polling-quantisation overhead
(`REPLY_POLL_MS=1500` × 3 polls, `REPLY_STABLE_POLLS=2`; `delay=200` solo runs take 4.78–4.85s),
and a `delay=3000` reply lands on the 3 s mark (about one extra 1.5 s poll) — so one turn is
≈6.0–6.5 s and three serial turns would need ≈18–19.5 s. 6.44 s proves the three accounts do not
wait on each other; the same-account lock was measured in the fifth pass. Clocks: `ts` is the
mock page's `Date.now()` just before `fetch` (renderer clock, not server arrival); `elapsed` is
the Node driver's wall clock including invoke round-trips and ≤150 ms poll granularity.

Eleventh pass (P8.9 — account webview embedding fix; made after the user logged two real
muse.ai accounts into the shell and reported the built-in window was misplaced). Measured with
`verify-shell/winrect.py` (ctypes `EnumWindows` / `GetWindowRect` / `IsWindowVisible`): the active
`muse-B` window lined up with the stage, but the previously active `muse-A` window stayed
`IsWindowVisible=true` at the old main-window offset (main had moved ~97px/16px) because
`stage_set_bounds` only re-glued the active window and `activate_account` never hid the old one.
Fixes in `rust/apps/desktop/src/main.rs` and `theater_cmds.rs` (desktop shell only; runtime only
got a `view_spec.rs` param rename/comment): `activate_account` and the theater path
(`theater_cmds.rs::activate_window`) hide every other `acct-*` window before showing/focusing
(`hide_other_account_windows`, now `pub(crate)`); `accounts_set_visible(true)` shows the active
window only and calls `set_focus()`; `stage_set_bounds` re-glues **all** existing `acct-*` windows
(`apply_stage_to_windows`); `screen_rect` uses the main window's `inner_position()` (client
origin) so a maximized owner (DWM borders 8/8 vs 8/1) no longer puts the window 7px high, and
`apply_rect` compensates each window's own `inner_position - outer_position` offset with
`PhysicalPosition`/`PhysicalSize`; `settle_stage` re-applies the latest stage after intervals of
120/360/720 ms (cumulative +120/+480/+1200 ms) because a hidden window could keep a transitional
rect across a maximize/restore frame, and `LAYOUT_GEN: AtomicU64` cancels stale retry loops.
Driver `verify-shell/run19_embed_layout.mjs` → `run19.out` (11 lines, `ASSERTIONS all passed` /
`EXIT 0`; first green kept as `run19.run3.out`, last re-run as `run19.rerun.out`): S1 activate
muse-A, S2 activate muse-B (A hidden), S3 move main +57/-23, S4 resize 1380×880 (stage 1076×803),
S5 maximize (stage 1632×964, window (276,56) — no 7px lift), S6 restore, S7 restore main, S8 both
real accounts still on `https://muse.ai/` chat (`聊天 — wendy` / `聊天 — haha`) with a composer.
Run 1 (first build, stdout not archived) failed 4 assertions (bad S4 arithmetic, the 7px maximize
offset, title flip on hidden page); run 2 (client origin + offset) failed only S6 (hidden
transitional frame); run 3 (settle) green twice; run 4 (rev24 fixes: theater hide, `LAYOUT_GEN`,
`view_spec` comment) green twice (`run19.out`, `run19.rerun.out`), geometry identical to run 3.
`cargo test -p musedesk-runtime --offline` 89 passed; debug exe rebuilt.

Twelfth pass (P8.10 — real-site `bot_chat` smoke on both hand-logged muse.ai accounts; docs only,
no source change, no rebuild). Driver `verify-shell/run20_real_bot_chat.mjs <port> <prompt> <account>`:
activate the account, create `real-bot-A` / `real-bot-B` bound to it, create a project
`input_text → bot_chat → output_file` (`maxDispatches: 12`), fire `project_start` (poll
`window.__r20` every 500 ms, cap 560 s > 2 × `REPLY_TIMEOUT_MS`), and assert `completed` /
3 dispatches / 10 events / in·bot·out done at attempt 1 / `bot-1.md` + `out-1.md` present and
non-empty (elapsed, reply text and the contract `output.status` are logged, not asserted); each
run writes `run20.<account>.out`. Results: muse-A (`acct-1a28888b5ad-0`, wendy,
`proj-1a289020880-2`) 16.77 s and muse-B (`acct-1a28888b60a-1`, haha, `proj-1a2890264df-3`)
9.13 s, both `ASSERTIONS all passed` / `EXIT 0` (7 lines then: `run20.muse-A.out`,
`run20.muse-B.out`; the archives now hold the Fourteenth-pass reruns, 8 lines with a `contract:` line). Reply text was `PONG-P89` / `PONG-B89` plus `ARTIFACT\nstatus: DONE\nfiles:
-` — the model omitted the `## ` heading and `- ` bullet, so the contract parser recorded
`runs.bot.output.status = "unknown"` (the node still finished `done` and passed the raw reply
through to `out-1.md`). Proven on the live site: composer wait (page has a `textarea`), composer
write + send (click send, Enter fallback), reply extraction from `[class*="hatch-agent-bubble-bg"]`
bubbles (6 at rest) with the two-stable-poll rule, artifact write. Not proven: whether
`open_new_side_chat` actually opens a *new* side chat on muse.ai (at rest the page has
`hatch-chat-switcher-trigger` and no `hatch-chat-compose`; the script clicks the trigger up to 3
times but the driver records neither its return value nor a new panel — the page already has one
`textarea`, so composer wait / send / reply extraction succeed regardless); side-chat scroll /
reply selectors and real-site `bot_pool` / `merge_judge` / `subgraph` / concurrency / cancel are
still unrun. An earlier pair of runs with the pre-patch driver (12.19 s / 18.32 s) was superseded
by these reruns and its archives removed.

Thirteenth pass (P8.11 — real-site contract parsing fix). The `output.status = unknown` seen in
the Twelfth pass was not a model miss: muse.ai renders `## ARTIFACT` / `- status: DONE` to
`<h2>ARTIFACT</h2>` + `<ul><li>status: DONE</li></ul>`, and the extractor reads `innerText`, so
the reply arrives as `PONG-P89\n\nARTIFACT\nstatus: DONE\nfiles: -` (the mock echoes raw text,
which is why local tests never saw it). `musedesk-core/src/contract.rs::find_marker` keeps the
first `## ARTIFACT` line as before, and when there is none falls back to the **last** bare
`ARTIFACT` line whose block actually carries a `status:` / `files:` line (`marker_lines` +
`has_contract_fields`; a sentence mention, a body heading without fields, or a trailing
`ARTIFACT` word do not count; CRLF works via `trim()`). +6 tests in
`musedesk-core/tests/graph_flow.rs` (one regression — `parses_rendered_contract_without_markdown_markers`
— plus five boundary guards); 35 core passed, 89 runtime passed. Two debug builds were made:
build 5 (first-match fallback; main CDP 51183) gave `contract {"bot":["done",1,"","done"]}` on
muse-A `proj-1a2894c6ab8-1` 9.13 s and muse-B `proj-1a2894caeee-2` 9.14 s; build 6 (tightened
last-with-fields fallback; main CDP 49389) gave `done` on muse-A `proj-1a28953d565-2` 10.67 s and
muse-B `proj-1a289535d67-1` 7.62 s — `bot-1.md` keeps the raw 40 B reply, `out-1.md` now holds
only the body (`PONG-P89` / `PONG-B89`). Not fixed: `parse_diff` looks for ```diff fences that
the rendered reply no longer has, so `output.diff` is `None` on the live site.

Reproduced on the live site — **stale-bubble false reply (fixed in the Fourteenth pass, below)**: on muse-A, the first run
of build 5 (`proj-1a2894b9521-0`, 7.63 s) and of build 6 (`proj-1a2895336c2-0`, 8.12 s) both
returned the old bubble `好，记下了：zmin20133 …` with `status=unknown`. A probe right after the
second one (`verify-shell/probeA_after_flake.json`) shows 5 bubbles and the last is
`PONG-P89 ARTIFACT status: DONE files: -` (`hasPong:true`): the prompt WAS sent and answered, but
the reply was taken before the real answer arrived. Inferred (not proven): clicking
`hatch-chat-switcher-trigger` up to 3 times in `open_new_side_chat` hides the bubbles, `baseline`
reads `""`, and once the panel closes the old bubble counts as a new reply (two stable polls).
Evidence for both runs: `verify-shell/run20.muse-A.flake.json` (elapsed from driver stdout,
hasPong/bcount from the live probe). The fix direction taken in the Fourteenth pass is to pin
every bubble that already exists before sending and reject any reply candidate matching one.

Fourteenth pass (P8.12 — real-site false-reply guard). `bot_cmds.rs::run_prompt_in_webview` now
snapshots every `[class*="hatch-agent-bubble-bg"]` bubble (skipping `BUTTON` and composer
containers; both `innerText` and `textContent`) **before** `inject_message`, via
`assistant_bubbles_script(REPLY_MAX_CHARS)` / `assistant_bubble_keys` (4 s timeout, empty on
failure). Each text is trimmed, clipped like the extractor (`slice(0, MAX_LEN) + '…'`) and
stripped of Unicode `White_Space` characters — the same set as Rust's `char::is_whitespace`
(JS `\s` differs on U+0085 / U+FEFF, avoided here). A poll counts as "not answered yet" when
the reply is empty, equals the old `baseline`, or matches a pre-send bubble via `reply_is_stale`
+ `reply_key`, resetting `stable`. This does not depend on a non-empty baseline, so the
side-chat panel hiding the bubbles can no longer make an old bubble count as a new reply.
+3 desktop unit tests (`cargo test -p musedesk-desktop --offline` → 5 passed): blinded-baseline
old bubble rejected / new reply accepted / empty rejected; whitespace-folded matching and
baseline equality (a new reply containing an old bubble as its suffix is not rejected); clip
mirroring plus the script's `MAX_LEN = 32000`, `slice(0, MAX_LEN) + '…'` and `\u0085`.
Verification on debug build 9 (main CDP 62938; builds 7 and 8 ran the same green rounds, build 9
rebuilt after the rev27 review aligned clipping and the whitespace class): mock regression
`verify-shell/run21_mock_smoke.mjs` (mock-A / mock-bot-A, asserts completed / 3 dispatches /
10 events / in·bot·out done attempt 1 / two artifacts / `[A] echo:`) → `proj-1a289f9cd75-0`
4.98 s, green (`run21.out`, 5 lines); live muse.ai `bot_chat` on build 9 → muse-A
`proj-1a289fa3155-1` 9.11 s, `proj-1a289fa5c35-2` 7.60 s, `proj-1a289fa80be-3` 7.59 s and
muse-B `proj-1a289fabe4d-4` 10.70 s, `proj-1a289faeef5-5` 7.61 s, all `contract
["done",1,"","done"]`, `bot-1.md` = `PONG-*` + `ARTIFACT / status: DONE / files: -`, `out-1.md`
= `PONG-*`. Archives `run20.muse-A.out` / `run20.muse-B.out` (8 lines each, last runs A3 / B2);
A1/A2/B1 and the build 7/8 rounds were not archived. The first run after restart (A1) had no
stale reply; the only probe before it (`verify-shell/probeB_preA1.json`, 2.5 s after activate)
shows the `https://muse.ai/` landing page with `bubbles:0`, so whether bubbles were present at
snapshot time is unverified — A1's 9.11 s success only shows its `before_bubbles` held no entry
with the same text as the reply (otherwise it would have been rejected until timeout). Build
times: build 7 1m06s; build 8 `cargo build` 30.07 s + `cargo test` 1m07s; build 9 `cargo test`
46.53 s + `cargo build` 25.31 s. Not fixed: `parse_diff` still loses the ```diff fence on the
rendered reply; and the guard compares text, so a genuinely new reply identical to an old bubble
would be rejected until `REPLY_TIMEOUT_MS` (240 s).

Fifteenth pass (P8.13 — rebuild the lost ```diff fence from the rendered DOM). On muse.ai a
fenced block renders as `.hatch-md-code` (`data-hatch-code-block="true"`) with a header
`<span>diff</span>` and `<pre class="chl"><code>` holding `chl-line` block spans; the extractor
reads `innerText`, which drops the fence and doubles the newlines, so `parse_diff` (which needs
```diff fences) returned `None` for `output.diff`. `electron/theater.ts` now wraps the three
extractor returns in `withFences(el, text)`. It returns the text untouched while the bubble is
streaming (`aria-busy="true"` on the bubble or an ancestor, or a
`[data-hatch-markdown-streaming="true"]` inside it — the live `.prose` carries
`data-hatch-markdown-streaming="false"` when settled), so a half-written body is not closed into a
fence. For each `<pre>` it takes `code.textContent` (fallback `pre.textContent`), trims trailing
newlines, reads the language from the first direct `SPAN` child of `.hatch-md-code-header`
(skipping `BUTTON`; falls back to a `language-*` class, or infers `diff` when the body has
`--- ` / `+++ ` rows). It locates `pre.innerText` (trailing newlines only, leading indentation
kept; trimmed retry if needed) with a `cursor` that advances past each inserted fence and a
match check that requires a line boundary on both sides, backs the replacement start onto the
preceding language-label line when it matches, and replaces `[at, origAt + needle.length)` with
a reopened fence. `theater_scripts.rs` was regenerated by
`python rust/scripts/gen_theater_scripts.py`; `p2_parity` asserts the `withFences` markers
(cursor, streaming attributes, direct-span selector, fence splice). New
`rust/scripts/extract_fences_smoke.mjs` pulls the template out of `theater_scripts.rs` and runs
headless Chrome/Edge `Runtime.evaluate` on synthetic `chl-line` fixtures: 11/11 passed (the
original six plus same text in prose not hijacked, two identical single-line `<pre>` fenced
once each, header with an extra span keeping `diff`, indented first line keeping spaces, and a
streaming reply left unfenced). Unit suites green (`p2_parity` 23 passed, `graph_flow` 35 passed).
Debug build 10 first (1m01s, main CDP 59807): mock `run21` green (`proj-1a28a0f5051-4`, 4.97 s);
live diff prompt (prose + contract + ```diff block) on muse-A `proj-1a28a0d5ff2-0` (7.61 s) and
muse-B `proj-1a28a0f051a-3` (9.17 s, third attempt) both green with a non-null `runs.bot.output.diff`.
Two live gaps were seen on build 10 and recorded as inferred: the first muse-B send after the
account switch read the previous bubble `PONG-B89` before the page had rendered it
(`before_bubbles` empty), and a streaming code block paused for 2 poll ticks after its `diff`
header so the truncated text `…files: a.txt\ndiff` was accepted (`diff=None`). After the rev28
review (cursor / streaming gate / direct-span header / indentation, 5 fixtures added) debug
build 11 (1m00s, main CDP 52417) was verified again: mock `run21` green
(`proj-1a28a1b608a-0`, 4.99 s) and live muse-A `proj-1a28a1b8c80-1` (22.85 s) plus muse-B
`proj-1a28a1bff2a-2` (10.64 s) both green with `runs.bot.output.diff` =
`--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`; archives `run20.muse-A.out` /
`run20.muse-B.out` (8 lines each) now hold these build-11 runs. The streaming gate only stops a
truncated body from being closed into a fence; accepting a truncated reply as "stable" is still
open.

Sixteenth pass (P8.14 — frame-by-frame live stream capture, a streaming gate in the reply poll,
a Tier-2 filter for the side-chat header chip, and template escaping that lets the Electron-side
script parse). `verify-shell/probe_stream_timeline.mjs` sampled both logged-in accounts every
~150 ms after a diff prompt (muse-A `proj-1a28c187737-4` 8.93 s, muse-B `proj-1a28c18eb72-5`
8.86 s, both green; archives `probe_stream_timeline.muse-A.1.jsonl` / `.muse-B.1.jsonl`). It
showed `data-hatch-markdown-streaming="true"` and `aria-busy="true"` during the answer (muse-A
t+4.7..5.0 s, muse-B t+4.4..4.5 s), muse-B growing ~316 ms past `streaming=false` (extractor
already closing a partial ```diff fence at t+4.7 s, exLen 101 -> 106 -> 111), and while the
bubbles were hidden the extractor returned panel chrome (`wendy` / `haha` for 1.6-1.7 s sample
spans). `probe_tier2_choice.mjs` located the winner as the side-chat header chip
(`DIV.relative.shrink-0.flex.w-28...min-h-[88px].pointer-events-auto.mt-1`, rect 296,12,112,98,
text `wendy\n空闲中`) inside a `pointer-events-none` top overlay. `bot_cmds.rs` adds
`REPLY_STREAMING_TEMPLATE` (visible `[data-hatch-markdown-streaming="true"]` or
`[aria-busy="true"]`; `checkVisibility({ opacityProperty: true, visibilityProperty: true })`
plus an ancestor-opacity walk) and `reply_is_streaming -> Result<bool, String>`; the poll checks
the deadline first, then resets `stable` / clears `candidate` while streaming (a failed probe
falls through to the old rules and is reported in the timeout message). `electron/theater.ts`
Tier 2 skips `HEADER_CHIP_RE` (`name\n空闲中` or a bare presence word) and short single-line
text **only under a `pointer-events-none` ancestor** (real bubbles on muse-B have none, and a
bare status word / `PONG` outside the overlay is still taken). The same template had 11
single-backslash `\n`/`\s` escapes and 6 raw ``` ``` ``` backticks that made the produced
Electron-side script a SyntaxError (already at HEAD); they are now `\\n...` / `` \` `` and
`gen_theater_scripts.py::ts_unescape` maps `` \` `` back to a backtick, so `theater_scripts.rs`
bytes are unchanged. `theater_scripts.rs` regenerated, `p2_parity` 23 passed,
`extract_fences_smoke.mjs` 16/16 (parse check, header chip ignored, bare status word and short
reply outside the overlay kept, plain column reply kept), `musedesk-desktop` 6 passed
(`reply_poll_waits_for_the_streaming_flag_to_clear`), and `new Function(produced)` now parses
with the Electron-side string equal to the Rust template. Debug build 12 (34.3 s, main CDP
59631, PID 38144) ran mock `run21` green (`proj-1a28c296fed-0`, 5.28 s) and the live diff
prompt on muse-A `proj-1a28c29a0a5-1` (14.76 s) / muse-B `proj-1a28c29f1d6-2` (9.18 s) with
`runs.bot.output.diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`; with the side chat
opened (0 visible bubbles) the new template returned `null` on both accounts. After the rev29
review (PASS, 6 findings: template escaping, overlay scoping, probe visibility / error /
deadline, tautological test, three doc corrections, archived live proof) debug build 13 (32.2 s,
main CDP 51636, PID 31296) re-ran everything: mock `proj-1a28c3640da-0` 5.02 s, muse-A
`proj-1a28c366037-1` 20.25 s, muse-B `proj-1a28c36b633-2` 10.71 s, all green with the same
non-null `output.diff` (`run20.muse-A.out` / `run20.muse-B.out`, 8 lines each), and
`probe_chip_live2.mjs` archived `bubbles:0` + extractor `null` on both accounts
(`probe_chip_live.<port>.out`). Still open: the ~316 ms tail after streaming=false is only
covered by the two equal polls (muse-A had no such tail), and `withFences` cannot know the body
is done, so a >=1.5 s pause there can still be accepted as a truncated reply; the late-render
gap (B1) is unchanged.

Seventeenth pass (P8.15 — the reply guard now decides by element identity instead of bubble
text). The Fourteenth-pass guard compared the reply text against the pre-send bubble keys, so a
bot that answered with the same words twice was rejected as stale until `REPLY_TIMEOUT_MS`
(240 s). Reproduced live on debug build 14: muse-A `proj-1a28c495bc9-1` (diff prompt, old
bubble still on the page at send) hit `node.retrying bot 等待「muse-A」回复超时（240s）` on
attempt 1 and only finished on attempt 2 (`probe_bubble_guard.muse-A.jsonl`: 4 old bubbles at
t0 with the same 105-char text, stamped at t+1.9 s, new bubble t+2.7 s, streaming t+3.8 s,
reply settled t+4.7 s, first guard id at t+15.8 s, then stale until the timeout). A first
attempt that required the reply key to start with the fresh bubble's text still deadlocked
because `withFences` re-inserts the ```diff fence that the bubble's `innerText` drops. Final
shape: `extract_last_reply_script` tags the element it picked with `data-muse-pick="<seq>"`
(`markPick`, `window.__musePick` counter; the returned text is unchanged) at all three return
sites; `bot_cmds.rs` stamps every `[class*="hatch-agent-bubble-bg"]` with
`data-muse-seen="<token>"` before the send (`mark_assistant_bubbles`), then `BUBBLE_GUARD_TEMPLATE`
looks the picked element up by sequence number and reports `fresh` = no stamp on itself, an
ancestor or a descendant (Tier 2 can pick a wrapper), plus a stable `data-muse-bid` per element
so a React re-create resets the two-equal-poll count. `reply_is_stale` returns `!fresh` when the
guard is present (text is not consulted at all) and falls back to the old text rules when the
snapshot or the guard probe failed; the poll reads the reply first, then the guard.
After rev30: `last_reply` returns `{ s, seq }` from one eval, the guard takes `SEQ` as an argument
(`bubble_guard_script(token, seq)`), matches stamps by this round's token
(`SEL = '[data-muse-seen="' + TOKEN + '"]'`) and only counts visible stamped descendants
(`Array.from(el.querySelectorAll(SEL)).some((n) => vis(n))`); `extract_fences_smoke.mjs` now
runs the guard template too (20 fixtures, four of them guard-specific).
`theater_scripts.rs` regenerated (28913 B, 701 LF lines), Electron-side `new Function` parses
and equals the Rust template (11237 chars); `p2_parity` 23, `extract_fences_smoke.mjs` 20/20,
`musedesk-desktop` 9 passed (three new `bubble_guard_*` tests, the three `stale_reply_guard_*`
tests updated to the 4-arg signature), runtime 0+23+13+4+26+13+10+0, `graph_flow` 35. Debug
build 15 (26.23 s, main CDP 52679, PID 15132) ran mock `run21` green (`proj-1a28c50ee23-0`,
4.98 s), the live diff prompt on muse-A `proj-1a28c512089-1` (11.87 s, attempt 1, non-null
`output.diff`) and on muse-B `proj-1a28c523742-4` (7.35 s, attempt 1, non-null diff), plus
`run20` on both accounts (`proj-1a28c519108-2` 9.20 s / `proj-1a28c51d33f-3` 20.44 s, both
green). Caveat: in both build-15 live runs the old bubbles were unmounted by the side-chat
switch before the send, so `data-muse-seen` never appeared and those runs only exercised
"unstamped = fresh"; build 14's 240 s timeout is evidenced by its project event log
(`node.retrying bot 等待「muse-A」回复超时（240s）`), not by a jsonl (that file was truncated by
a later probe run). Debug build 16 (1m 23s, main CDP 50479, PID 24832) therefore adds a mock
direct proof, `run22_verbatim_repeat.mjs`: a fresh mock-R account whose page always answers
`CONST-R-REPLY` runs the same prompt twice, first 4.97 s / repeat 4.99 s, both attempt 1 and
both `out = CONST-R-REPLY`; on the live site build 16 ran muse-A `proj-1a28c65e027-3` (8.86 s,
attempt 1, non-null diff), muse-B `proj-1a28c67a4c2-4` (`run20`, 9.20 s, `PONG-B89`) and the
muse-B diff probe (8.77 s, attempt 1, non-null diff), plus mock `run21` (`proj-1a28c654ada-0`,
5.02 s). Still open: a list remount drops the stamps with the old nodes (inferred, not
reproduced; when the pre-send snapshot fails `keys` is empty so only `current == baseline`
remains; the guard matches stamps by this round's token, so a node that carries an older
stamp but was skipped by this round's snapshot — only a BUTTON or a container holding an
input — would read as fresh); the ~316 ms tail after `streaming=false` is only covered by the equal-poll rule (3.0 s of
silence with two polls; the Eighteenth pass raises that to 4.5 s for turns that saw the
streaming flag).

Eighteenth pass (P8.16 — snapshot retry, per-bubble content hash escape hatch, one extra
settle poll after streaming). Closes the three gaps rev30 left in the Seventeenth pass.
`BubbleBaseline` now carries `count` and `err`; `mark_assistant_bubbles` retries once with the
same token after `REPLY_SNAPSHOT_RETRY_MS` (400 ms) and a snapshot that still fails leaves
`气泡快照失败（已重试 1 次）：<err>` in the timeout message (a good snapshot reports
`发送前气泡 <n> 个`); `count` is diagnostics only and never accepts a reply. The "answer written
into a stamped bubble" escape hatch is a per-bubble content hash instead of a text comparison:
the snapshot also writes `data-muse-h = fnv1a32(key(innerText) + '\u0001' + key(textContent))`
on every bubble, and `BUBBLE_GUARD_TEMPLATE` recomputes it on the stamp owner (`el.closest(SEL)`
or the first visible stamped descendant) — unchanged means the old bubble (stale), changed means
an in-place rewrite (fresh), and a stamp with no hash stays stale. Both sides hash the same DOM
properties, so the ```diff fence `withFences` rebuilds cannot skew the result (a key comparison
against the extractor output read the fenced old bubble as new on build 14). `bubble_guard_script`
takes `max_chars` so the hash clip matches the snapshot. The poll tracks `need_stable`: 2 equal
reads as before, but 3 (`REPLY_STABLE_POLLS + 1`) once the streaming flag was seen this turn, so
the tail after `streaming=false` is covered up to 4.5 s of silence instead of 3.0 s (the settle
window is `need_stable` poll intervals — the Sixteenth-pass "2 poll ticks / >=1.5 s" wording was
one interval short) at the cost of one extra poll (+1.5 s) on streamed replies; mock pages (no
streaming flag) and turns whose streaming window fell between two 1.5 s polls (muse-A on build
17, ~0.68 s window) keep two polls.
Tests: `musedesk-desktop` 11 passed (two new: `bubble_guard_parse_rejects_malformed_probe_output`,
`bubble_snapshot_is_retried_once_and_reported_on_timeout`), `extract_fences_smoke.mjs` 22/22
(two new fixtures: `guard_fresh_when_the_stamped_bubble_is_rewritten_in_place`,
`guard_stale_for_a_stamp_without_a_hash`), runtime 0+23+13+4+26+13+10+0, `graph_flow` 35.
Debug build 17 (1m 51s, PID 32752, main CDP 51282): mock `run21` `proj-1a28c9b4d22-0` 5.00 s,
`run22` verbatim repeat 5.01 s / 4.96 s (both attempt 1, `CONST-R-REPLY`); live muse-A
`proj-1a28c9c3282-5` 8.85 s (probe) and `proj-1a28c9c7066-6` 9.22 s (`run20`, `PONG-P89`);
live muse-B `proj-1a28c9c9ebc-7` 11.79 s (`run20`, `PONG-B89`) and `proj-1a28c9ce8d9-8` 13.39 s
(probe) — all attempt 1 with a non-null diff where the diff prompt ran; the extra poll shows on the
muse-B probe (guard id at t+8.90 s, turn done at 13.39 s = +4.49 s ≈ 3 × 1.5 s), while on muse-A
the ~0.68 s streaming window fell between two polls so `need_stable` stayed 2 (guard id at
t+7.33 s, done at 8.85 s). Still open: both live probes still show `lastSeen` empty (old bubbles
unmount with the side-chat switch), so the hash escape hatch is only proven by fixture 21 and
never reproduced live; the hash treats ANY text change on a stamped bubble as fresh (copy-button
labels, a markdown re-render) and `key()` strips whitespace and clips at 32 000 chars, so
whitespace-only or over-long edits are invisible; a streaming window shorter than the poll
interval is missed and keeps two polls; a snapshot that fails twice only adds a diagnostic (the
weak `current == baseline` rule stays); a React remount still drops the stamps (inferred); B1
unreproduced.

Nineteenth pass (P8.17 — 300 ms streaming-flag tick, body-text-only content hash). Closes
the two gaps rev31 left. The poll loop is now a tick loop: every `REPLY_TICK_MS` (300 ms) it
only calls `reply_is_streaming`, and a full reply read (`last_reply` + `read_bubble_guard` +
`reply_is_stale` + the two-equal-read settle) happens every `REPLY_TICKS_PER_POLL` ticks
(`REPLY_POLL_MS / REPLY_TICK_MS` = 5, asserted divisible in a test). `Ok(true)` still sets
`need_stable = REPLY_STABLE_POLLS + 1`, clears `candidate` / `candidate_id` / `stable` and now
also resets `ticks_since_reply`, so the full read is deferred a whole poll from the tick that saw
the flag; a probe `Err` is recorded in `probe_err` without triggering a reply read, and a
separate `err_ticks` counter (incremented on `Err`, cleared on `Ok(false)`, full after
`REPLY_TICKS_PER_POLL` errors) forces a read so an alternating ok/err probe cannot starve it
(rev32). Because the flag is sampled every 300 ms instead of every 1.5 s, a streaming window
longer than one tick (~316 ms measured: 300 ms sleep + one probe round-trip) now lands in
`Ok(true)` (build 18 live observations: muse-A 488 ms, muse-B 253 ms — the latter is below the
tick and is confirmed through the settle gap, see below; both would have been missed before). Both templates now hash **body text only**: `bodyKey(el)` walks
the bubble's text nodes and skips `BUTTON`, any element with `data-copy-exclude`, and any element
whose class contains `hatch-md-code-header`, then `key(parts.join(' '))`; the snapshot writes
`data-muse-h = hash(bodyKey(el))` and the guard computes `hNow = hash(bodyKey(owner))` (replacing
`key(innerText) + '\u0001' + key(textContent)`), so a copy button flipping to 已复制 or a
re-rendered code header no longer reads as an in-place rewrite. (The extractor itself still reads
button / header text into the reply; the narrowing applies to the hash only.)
Tests: `musedesk-desktop` 11 passed (template test now asserts `bodyKey` + `hash(bodyKey(el))` +
`hash(bodyKey(owner))` and that the old a+b string is gone; the poll test asserts the tick
constants, `sleep(...REPLY_TICK_MS)`, `ticks_since_reply += 1`, the `< REPLY_TICKS_PER_POLL`
gate before the reply read, exactly two resets of `ticks_since_reply` plus a position check that
the `Ok(true)` arm resets it right after `need_stable`, `err_ticks`, the `continue` behind the gate
and the deadline check ahead of the flag probe; the two `src.find` needles are `concat!`-split so
a deleted production line cannot match the test itself), `extract_fences_smoke.mjs` 26/26 (four
new fixtures: button + code-header change stays stale, body text node change is fresh (control,
also true under the old hash), `data-copy-exclude` block change stays stale, and a bare `<button>`
label change stays stale — the only fixture that exercises the `tagName === 'BUTTON'` rule on its
own), runtime 0+23+13+4+26+13+10+0 and `graph_flow` 35 unchanged (no runtime/core edits this
pass). Build-time PIDs / durations are terminal output and were not written to disk. Debug build
18 (40.88 s, PID 16788, main CDP 57509): mock `run21`
`proj-1a28cccfc8c-0` 4.99 s, `run22` verbatim repeat 5.00 s / 5.00 s (`CONST-R-REPLY`), and a
new mock mode `?inplace=1` in `mock_muse.py` plus `run23_inplace_rewrite.mjs`: the page keeps one
`OLD-REPLY` bubble from load and rewrites that same element on every send, so the pre-send stamp
and its `data-muse-h` are on the bubble that becomes the answer — the guard's hash mismatch
accepts it, `proj-1a28cd06a92-7` 5.02 s, `out = INPLACE-b` (the first end-to-end proof of the
in-place escape hatch in the shell; before it was fixture-only). Live: muse-A probe 29.82 s
(249 samples, streaming flag `true` only 23145→23633 ms = 488 ms observed span, last body change
24154 ms, done 5771 ms later), muse-A `run20` `proj-1a28ccf2457-5` 11.15 s (`PONG-P89`), muse-B
probe `proj-1a28cce899c-4` 11.36 s (109 samples, flag `true` 4792→5045 ms = 253 ms span, done
6255 ms after the last body change), muse-B `run20` `proj-1a28ccf70f0-6` 10.15 s (`PONG-B89`).
Both probes hold the body / guard id / extractor length constant after the first `data-muse-bid`
(58 samples each), so `doneWall - first bid` = `need_stable × P_eff`: 4749 ms / 4729 ms → the
effective full-read period is `P_eff ≈ 1.58 s` (300 ms tick + probe round-trip). With `P_eff`,
`need_stable = 2` covers (3.17, 4.75] s of silence and cannot explain 5.77 s / 6.26 s, while
`need_stable = 3` covers (4.75, 6.33] s and holds both — i.e. the tick loop did see both
sub-second windows (muse-B's 253 ms window is below one tick, so it is this gap, not a sample,
that proves it was caught); all runs attempt 1. After the rev32 fixes the shell was rebuilt (build 19, 23.60 s, PID 39176, main CDP
54939): mock `run21` `proj-1a28cd83131-0` 5.00 s, `run22` 4.96 s / 4.96 s, `run23`
`proj-1a28cd87cad-3` 4.98 s (`INPLACE-b`), live muse-A `proj-1a28cd8dfba-4` 34.52 s (`PONG-P89`)
and muse-B `proj-1a28cd9a2a2-5` 41.58 s (`PONG-B89`), all attempt 1. Still open: both live probes still
show `lastSeen` empty (old bubbles unmount with the side-chat switch), so an in-place rewrite is
still unreproduced on muse.ai (mock only); a snapshot that fails twice only adds a diagnostic; a
React remount still drops the stamps (inferred); B1 unreproduced; `parse_bubble_guard` still
drops `picked` / `count`; the tick costs four extra `reply_is_streaming` evals per poll interval
(mock runs unchanged at 4.96-5.02 s; live runs are dominated by site streaming time); `bodyKey`
joins text nodes with a space, so at the 32 000-char clip the extra `nodes - 1` characters can
move the cut-off (unseen: replies are far shorter).

Twentieth pass (P8.18 — empty-snapshot retry + post-send late stamp, B1). A snapshot that
reports zero assistant bubbles *or fails outright* is retaken before the send:
`REPLY_EMPTY_SNAPSHOT_MS = [300, 500]`, the loop breaks on `!snapshot_needs_retry(&bubbles)` (a
pure helper: `!(ok && count > 0)`), and the retry count `empty_retries` lands in the timeout
diagnostics (`；空快照重拍 N 次`). The snapshot is split into `mark_assistant_bubbles` (mints the
run token `m<now_ms>`, two tries) and `stamp_bubbles_once` (one try, no 400 ms retry window that
could catch the real reply); after `inject_message`, every `muse.ai` send gets one more stamp pass
with the **same** token — unconditional, because a snapshot that saw one bubble can still miss a
later batch, and re-stamping is idempotent — and `absorb_late_bubbles` merges the keys (dedup),
takes `max(count)` (the late pass sees a superset, never the sum) and clears a stale snapshot
error. Mock hosts skip the pass, so a 200 ms mock reply is never stamped. Tests at build 20: `musedesk-desktop` 13 passed (two new:
`late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot` and
`empty_snapshot_is_retried_and_a_late_bubble_is_stamped_after_send`),
`extract_fences_smoke.mjs` 26/26 (templates untouched), runtime and `graph_flow` unchanged.
After rev33 the tests were updated (count is `max`, `base.err` cleared, `snapshot_needs_retry`
behaviour test, loop-body / single-attempt assertions) and the suite reports 14 passed. Build 20 (1m 02s, PID 35160,
main CDP 49278): mock `run21` `proj-1a28cec0b76-0` 5.89 s, `run22` 5.95 / 4.98 s, `run23`
`proj-1a28cec6e2c-3` 4.99 s (`INPLACE-b`), new `?late=<ms>` mock mode + `run24_late_bubble.mjs`
(activate → immediately `project_start`): `late=400` `proj-1a28cec9316-4` 6.10 s and `late=700`
`proj-1a28cece46b-5` 6.69 s, both `out = LATE-REPLY` with the late `OLD-LATE` bubble stamped by the
pre-send retake (`data-muse-seen=m1797660645270` / `m1797660666579`; `data-muse-h=i9484l` and the
reply's `data-muse-pick=3` were only sampled on the `late=400` run). Live `run25_switch_send.mjs`
(switch to the other account, then activate target and start the project in one eval) reproduced
B1 and showed the retry is **not enough**: muse-B cold window `proj-1a28ced42b5-6` 46.54 s
(attempt 1 failed on the 15 s composer wait, attempt 2 `PONG-SW-B`), muse-A warm window
`proj-1a28cee2bb3-7` 257.43 s (attempt 1 timed out at 240 s with `发送前气泡 0 个；空快照重拍 2 次`,
attempt 2 `PONG-SW-A`; the thread afterwards holds two copies of the prompt and a single reply —
observed facts only: the first prompt entered the thread, no assistant bubble for 240 s, and the
snapshot stayed `ok && count == 0` after two retakes; whether the page was still painting, the new
side chat was legitimately empty, or the site never answered the first prompt is not
distinguished). After the rev33 review the post-send pass became unconditional on muse.ai and
single-attempt, `count` became `max`, a successful late pass clears `base.err`, and
`snapshot_needs_retry` got a behaviour test: build 21 (38.60 s, PID 8052, main CDP 57849, no
dead-code warning), `musedesk-desktop` 14 passed (adds `snapshot_needs_retry_covers_failed_and_empty_snapshots_only`
plus the updated assertions listed above); mock `run21` `proj-1a28cfd75d2-0` 5.93 s,
`run22` 5.94 / 5.00 s, `run23` `proj-1a28cfdcc1c-3` 4.99 s (`INPLACE-b`), `run24` `late=400`
`proj-1a28cfdf4b5-4` 6.33 s / `late=700` `proj-1a28cfe0e74-5` 6.64 s (`LATE-REPLY`); live
`run20`: muse-A `proj-1a28cfe5403-6` 141.69 s (attempt 1 hit the 15 s composer wait on the cold
window, attempt 2 `PONG-P89`), muse-B `proj-1a28d009b49-7` 39.70 s (`PONG-B89`) and muse-A warm
`proj-1a28d014df2-8` 10.67 s (`PONG-A89`), both attempt 1 — the unconditional post-send stamp did
not disturb a normal live turn. Still open: retries cap at 800 ms with no total budget and do not
cover a page still painting after a switch; the post-send pass was never observed saving a live
turn (no diagnostics on success) and cannot run on mock hosts; a cold window can still blow the
15 s composer wait (2 of 3 cold activations).

Twenty-first pass (P8.19 — cold-start composer budget + stall resend). The first
`wait_for_composer` of a turn no longer uses the 15 s handoff budget: `FIRST_COMPOSER_TIMEOUT_MS = 90_000`
(side-chat wait still `SIDE_CHAT_COMPOSER_TIMEOUT_MS`). 45 s was tried first and measured insufficient on
the live site: a fresh WebView2's first navigation failed at ~36 s (`chrome-error://chromewebdata/`,
`ERR_TIMED_OUT`), the page re-navigated at 52.4 s and the composer appeared at 53.7 s
(`verify-shell/measure_cold_composer.mjs`). On `muse.ai`, a send that yields neither the streaming flag nor
any non-stale reply for `REPLY_STALL_RESEND_MS = 30_000` (`!saw_streaming && candidate.is_empty()`, max
`REPLY_STALL_MAX_RESENDS = 1`) is re-injected once with the same prompt. Timeout diagnostics: the stale
`气泡快照失败（已重试 1 次）` wording is now `气泡快照失败：{e}` (a late-pass failure is single-attempt) and
the message adds `；补拍新增 N 个气泡` and `；停滞补发 N 次`. Tests: `musedesk-desktop` 15 passed (new
`cold_start_wait_and_stall_resend_are_wired_into_the_turn`), runtime 23 + 13, smoke 26/26. Build 22 (1m 11s,
PID 4632, CDP 54373): mock `run21` 5.90 s (`proj-1a28d379510-6`), `run22` 5.90 / 4.97 s, `run23` 4.97 s
(`proj-1a28d37e972-9`), `run24` `late=400` 6.67 s (`proj-1a28d37fdaf-a`) / `late=700` 6.49 s
(`proj-1a28d381927-b`) — archived logs; live `run20` muse-A first run hit a muse.ai outage (page on `chrome-error`, `curl` 49.7 s
timeout, local proxy 10808 not listening) and burned two 45 s waits (92.19 s), after a reload the warm run
`proj-1a28d3b8899-d` finished in 11.78 s (`PONG-C22B`); cold muse-A `proj-1a28d3c19d5-0` 47.56 s
(`PONG-C22C`, attempt 1) but cold muse-B `proj-1a28d3ced80-1` 76.29 s (attempt 1 hit the 45 s wait, attempt 2
`PONG-C22D`) — hence 90 s. Build 23 (46.97 s, PID 15172, CDP 54839): live muse-A cold `proj-1a28d420c2d-0`
72.18 s attempt 1 `PONG-C23A`; `run25_switch_send.mjs` target muse-A / other muse-B `proj-1a28d434457-1`
10.28 s attempt 1 `PONG-SW-A` (muse-A already warm, so the 240 s stall did not reproduce); mock `run21`
5.90 s, `run24 late=700` 9.38 s. Still open: the stall resend never fired on the live site (pure-helper behaviour test +
source assertions only) and cannot tell "site never got it" from "site got it and is silent for 30 s";
a second reply produced by the resend can land after the turn has returned and, if it is still
growing when the next turn snapshots it, be read as that turn's answer (content-hash escape hatch); 90 s
covers the measured cold samples only and `wait_for_composer` neither detects nor reloads a `chrome-error`
page.
After the rev35 review the resend decision moved into a pure `stall_resend_due(resends, muse,
saw_streaming, candidate_empty, past_stall)` with a six-case behaviour test, a failed re-injection is
counted (`；停滞补发失败 N 次`) instead of silently consuming the one shot, and `late_added` only
counts growth of an already usable snapshot (a snapshot rescued by the late pass reports
`；补拍救回气泡快照`). Build 24 (37.94 s, PID 38040, CDP 62454): `musedesk-desktop` 15 passed, mock
`run21` and `run24 late=700` green, live `run20` muse-A cold `proj-1a28d4ceedc-2` 107.06 s attempt 1
`PONG-C24A`.

Twenty-second pass (P8.20 — resend / timeout diagnostics cleanup, the rev36 lows). `resends` is split
into `resend_ok` and `resend_failed`; `stall_resend_due(resend_ok + resend_failed, …)` is fed the
attempt count (a failed re-injection also spends the single shot — the `resends = REPLY_STALL_MAX_RESENDS;`
assignment is gone) and the timeout message prints `；停滞补发 {resend_ok} 次` / `；停滞补发失败
{resend_failed} 次` only when non-zero, so both never appear together. `bubbles.err` is named by origin:
a fine pre-send snapshot with a failed late pass prints `；补拍失败：{e}`, a failed pre-send snapshot
prints `；气泡快照失败：{e}` (which therefore never sits next to `；发送前气泡 N 个`). The
`REPLY_EMPTY_SNAPSHOT_MS` comment now says zero bubbles **or a failed snapshot** retrigger the retake.
The test pins the resend block inside the `other` arm (`i_ok_arm < i_other < i_stall`) and the new
argument / counter / diagnostic strings. Counterfactuals: feeding only `resend_ok`, collapsing the two
snapshot-failure branches back into one, and moving the resend block into the `Ok(true)` arm each make
`cold_start_wait_and_stall_resend_are_wired_into_the_turn` fail (assertion texts: the `stall_resend_due(`
argument check, the `if bubbles.ok {` check, and `i_ok_arm < i_other && i_other < i_stall` — line numbers
from that build; P8.21 replaced the last one); restored
→ `musedesk-desktop` 15 passed, `git diff --check` clean. Build 25 (49.24 s, PID 21772, CDP 55811):
mock `run21` and `run24 late=700` green; live `run20` muse-A `proj-1a28d5ae4ca-2` 11.74 s attempt 1
`PONG-C25A`. Still open: the stall resend has still never fired on the live site, and the new
diagnostic branches (`补拍失败`, `停滞补发失败`) are covered by source assertions + counterfactuals only.

Twenty-third pass (P8.21 — the rev37 lows). `stall_resend_due`'s first parameter is now `attempts`
(attempts so far, failed ones included); the dead `stall_at = now + 30 s;` reset inside the resend block
is gone and `stall_at` is no longer `mut` (no `unused_mut` warning); `absorb_late_bubbles` keeps both
errors when both passes fail (`气泡快照失败：{pre}；补拍：{late}`) instead of dropping the late one. The
test now **also** pins the resend block's **upper** bound (`candidate = current; … stable = 0; } if
stall_resend_`) — the earlier arm-order assertion `i_ok_arm < i_other && i_other < i_stall` stays — and
replaces the global negative `!contains("resends =
REPLY_STALL_MAX_RESENDS;")` with positive assertions (the `if inject_message(…) { resend_ok += 1; } else
{ resend_failed += 1; }` block plus `matches("stall_at = ") == 1`), and the absorb test gains a
double-failure case (`pre-boom；补拍：late-boom`). Counterfactuals: re-adding the `stall_at` reset,
moving the resend block out of the `other` arm, and restoring the drop-late-err branch each fail the
suite; restored → `musedesk-desktop` 15 passed, smoke 26/26, `git diff --check` clean. Build 26
(35.24 s + 30.66 s rebuild after dropping `mut`, warning-free; PID 5084, CDP 49650): mock `run21` and
`run24 late=700` green; live `run20` muse-A `proj-1a28d6775ee-2` 12.74 s attempt 1 `PONG-C26A`. Still
open: the stall resend has still never fired live, and the new double-failure wording is covered by the
unit test only.

Twenty-fourth pass (P8.22 — the rev38 lows 1 and 4, test-only). The trivially-true arm-order term
`i_ok_arm < i_other` is gone (only `i_other < i_stall` stays, and `i_ok_arm` is still used by the
`saw_streaming` position check); the resend-block structure assertion stops at
`resend_failed += 1;\n                    }\n` and no longer pins the `// no stall_at reset`
comment (it carries its own failure message now); and the whole-file `matches("stall_at = ") == 1`
count is replaced by a local check — `resend_block = &src[i_stall..i_tail]` (up to
`if candidate.is_empty() {`) must contain `resend_failed += 1;` and must not contain
`stall_at = `. Counterfactuals: C1 re-adding `stall_at = now` inside the block (with `mut` restored)
fails `the resend block must not reassign stall_at`; C2 moving the block out of the `other` arm
still fails the upper-bound assertion (not the truncated block assertion, which only guards the
counters); C3 rewording the comment stays green (the test no
longer pins it); C4 changing `resend_failed += 1;` to `+= 2;` fails the block assertion; restored →
`musedesk-desktop` 15 passed, `git diff --check` clean. Build 27 (28.68 s, wall 28.99 s, warning-free;
PID 25476, CDP 56191): mock `run21` (6195 ms) and `run24 late=700` (7149 ms) green; live `run20`
muse-A `proj-1a28d74f1ea-2` 12.74 s attempt 1 `PONG-C27A`. Build timings / PIDs are now recorded in
`verify-shell/builds.log` (builds 25–27). No production code changed this pass.

Twenty-fifth pass (P8.23 — the rev39 lows 2 and 3, test-only). The redundant arm-order check
`i_other < i_stall` and its `i_other` needle are gone (the upper-bound assertion already places the
resend block inside the `other` arm), and the `stall_at` check is now a scan from the declaration to
the timeout branch (`after_decl = &src[i_decl + decl.len()..i_tail]`): full-line `//` comments are
dropped (`code_only`), the slice must still reach `stall_at`, and after stripping all whitespace the
text must not contain `stall_at=`. So `stall_at = x`, `stall_at=x` and `stall_at   = x` all fail,
and an assignment anywhere before the resend block (e.g. in the `Ok(true)` arm) fails too, while
`>= stall_at,` and a full-line comment mentioning `stall_at =` stay green. Counterfactuals: D1
(no-space assignment, `mut` restored) and D2 (multi-space) fail `nothing after the declaration may
reassign stall_at`; D3 (assignment in the `Ok(true)` arm) fails the same; D4 (block moved out of
the `other` arm) still fails the upper-bound assertion; D5 (a full-line comment spelling `stall_at
=`) stays green; restored → `musedesk-desktop` 15 passed, smoke 26/26, `git diff --check` clean.
Build 28 (58.67 s, wall 59.13 s, warning-free; PID 27332, CDP 59578): mock `run21` (6211 ms) and
`run24 late=700` (7050 ms) green; live `run20` muse-A `proj-1a28d866967-2` 31.69 s attempt 1
`PONG-C28A`. No production code changed this pass.

Twenty-sixth pass (P8.24 — the stall resend, exercised live for the first time). Production code
change is one function: `is_muse_host` (`rust/crates/musedesk-runtime/src/site.rs`) now honours a
debug-only `MUSEDESK_TEST_MUSE_HOSTS` override (comma-separated `host[:port]` entries, matched
against the URL authority exactly, so `127.0.0.1:8799` counts as a muse host while `8765` / `8798`
stay mock; release builds pass an empty list and ignore the variable). The parsing moved into
`is_muse_host_with(raw_url, extra)` and a unit test (`test_override_matches_only_the_listed_authority`,
site.rs:66-76) pins: listed authority true, other mock port false, no override false, real muse hosts
unaffected, unparsable / non-http false. Counterfactuals: E1 (override never consulted) fails
site.rs:68; E2 (host-only compare, port ignored) fails site.rs:69 `other mock ports stay mock`;
restored -> runtime 1/23/13/4/26/13/10/0 passed, desktop 15 passed, smoke 26/26, release check clean.
Outside the repo the mock gained `?noreply=1` / `?noreply=first` (and a `send` sequence number in
its event log) and `verify-shell/run26_stall_resend.mjs` runs three modes on the shell started with
`MUSEDESK_TEST_MUSE_HOSTS=127.0.0.1:8799`. Build 29 (48.09 s, wall 48.32 s, warning-free; PID 28116,
CDP 62982): `first` (8799, `?noreply=first&reply=NOREPLY-REPLY`, `proj-1a28daa3129-6`) 38.73 s,
two sends 31.22 s apart with the same prompt, `out-1.md` = `NOREPLY-REPLY`, bot done attempt 1 —
the 30 s stall resend re-injected the prompt and the second send got the reply; `timeout`
(8799, `?noreply=1`, `proj-1a28da15c83-3`) 483.36 s, four sends (gaps 31.17 / 210.40 / 31.20 s),
bot failed attempt 2 with error `等待「mock-NOREPLY-timeout」回复超时（240s）；发送前气泡 0 个；
空快照重拍 2 次；停滞补发 1 次` (no `停滞补发失败`); `negative` (8798, not in the override) 45 s,
one send, no resend, cancelled. Regressions on build 29: `run21` 5912 ms, `run24 late=700`
8238 ms, live muse-A `proj-1a28dab9dc4-9` 21.01 s attempt 1 `PONG-C29A`. The script itself hit two
traps, both fixed: `window.__r26` was overwritten by the previous (cancelled) project's late
`project_start` promise, so results now carry the project id and the poll only accepts its own;
and re-using the same account does not reload the mock page, so the page still held the earlier
run's two sends (`send=3`) — the `first`
mode now deletes and recreates its account each run. The resend still has not fired on the real
site.

Twenty-seventh pass (P8.25 — the resend tail absorbs the other send's late reply). A turn that
resent the prompt can still be answered twice (the site queues both sends); if the earlier send's
answer lands after the turn returned, the next turn's wait window reads it as its own fresh reply.
`run_prompt_in_webview` now holds a resent turn for one more stall window: `REPLY_RESEND_TAIL_MS =
30_000`, helper `resend_tail_done(other_settled, past_tail)`, state `settled` / `settled_id` /
`tail_deadline` / `tail_candidate` / `tail_id` / `tail_stable` (bot_cmds.rs:826-831). A turn with no
resend returns on the spot (`resend_ok + resend_failed == 0`, :901-903); a resent one stores the
settled answer and arms the tail (:906-909). The tail branch heads the if/else chain (:876-895):
`fresh_other = current_id != settled_id && !reply_is_stale(...)` (:881-882), the late bubble needs
the same `need_stable` equal polls (:883-889), and `resend_tail_done(tail_stable >= need_stable, now
>= tail_deadline)` returns the *settled* answer (:890-895) — the late bubble was only watched until
it was in the DOM, so the next turn's pre-send snapshot stamps it stale. After the loop a cleared
`candidate` (a streaming tick during the tail) is restored from `settled` (:936-942) before the
timeout branch. Unit test `resend_tail_absorbs_the_other_sends_late_reply` (:1726-1781) pins the
constant, the helper's three states, the plain/hold/arm order, the single `settled = Some(current);`,
the chain order (`i_guard < i_chain < i_settle`), the `fresh_other` pair, the two-equal-poll block,
the `resend_tail_done` call + settled return and the restore block; the older needles stay valid
(`candidate = current; ... }` still closes the chain, `saw_streaming = true;` once, `stall_at` never
reassigned). Counterfactuals: E1 (no tail, settle returns at once) fails `bot_cmds.rs:1731:137`;
E2 (`>= REPLY_STABLE_POLLS` instead of `need_stable`) fails `:1763:9` `the tail returns the settled
answer, never the late bubble`; E3 (no restore block) fails `:1771:12` on `unwrap()`; restored ->
desktop 16 passed, runtime 1/23/13/4/26/13/10/0, smoke 26/26, `git diff --check` clean. Outside the
repo the mock gained `?latefirst=<ms>` (send #1 answers after `<ms>` with `FIRST-LATE#1`, every
other send 200 ms later with `SECOND-FAST#<n>`) and `verify-shell/run27_resend_tail.mjs` runs two
projects back to back on one account. Build 30 (47.34 s, PID 3404, CDP 60612,
`MUSEDESK_TEST_MUSE_HOSTS=127.0.0.1:8799`): the first run used `latefirst=36000` and settled on
`FIRST-LATE#1` in 71.68 s (the late reply collided with the resend reply's own settle at ~36 s, so
the tail had nothing left to wait for and burned its full window; kept as
`run27.b30.late36.out`); with `latefirst=40000` two runs are green — `run27.b30.out` turn 1 45.52 s
`SECOND-FAST#2`, turn 2 5.63 s `SECOND-FAST#3`, sends 3, gaps `[31201, 13450]`, and
`run27.b30.rerun.out` 45.55 s / 5.64 s, gaps `[31189, 13490]`. The counterfactual is a rebuilt shell
without the tail running the same script (`run27.b30.notail.late40.out`): turn 1 37.91 s, gap
`[31231, 5796]`, turn 2 `out` = `FIRST-LATE#1` — the late reply lands in the next turn. Regression
`run26 first` on build 30 (`run26.b30.first.out`) 69.52 s (the +30 s tail left only 484 ms under the
old 70 s bound), so that assertion is now [55 s, 90 s]. Still open: the tail is 30 s from the settle
instant, an in-place rewrite of the settled bubble keeps the same element id (not `fresh_other`), and
the resend itself has still never fired on the real site.

Twenty-eighth pass (P8.26 — `wait_for_composer` reloads a `chrome-error` page). A cold-start
account webview whose first navigation fails sits on Chromium's network-error document
(`chrome-error://chromewebdata/`), where the old poll only waited for the composer and burned the
whole budget. The poll now asks `HAS_COMPOSER_SCRIPT` first and, when that is false and the caller
passed a url, `ERROR_PAGE_ORIGIN_SCRIPT` (the error document's `performance.timeOrigin` as a
string, `""` on a real page; `location.protocol === 'chrome-error:'` || `#main-frame-error` ||
`body.neterror`, theater.rs:38-59). Reloads are keyed on the error **document**:
`error_page_reload_due(last_origin, origin, since_last_ms)` (theater_cmds.rs:127-135) reloads a
never-seen document at once, a new document at most once per `ERROR_PAGE_RELOAD_GAP_MS = 5_000`,
and leaves the document it already reloaded alone (its navigation is still in flight) until
`ERROR_PAGE_STUCK_MS = 40_000` is reached (longer than the ~36 s navigation timeout measured for
muse.ai). A hit navigates the webview back to the account url with `win.navigate(url)` after the
url parses, stamping `last_reload` + `last_origin` first (:144-172). `wait_for_composer` gained a
`url: &str` argument: 5 call sites pass the account url (theater_cmds.rs:254, :339, :393;
bot_cmds.rs:749 — `theater_wait_composer` now takes `State` and reads `account.url` from the
book, :237-254) and the 2 side-chat waits pass `NO_RELOAD_URL = ""` (theater_cmds.rs:346, :405;
bot_cmds.rs:758) because reloading there would land on the main chat and post into the wrong one.
Unit test `wait_for_composer_reloads_a_chrome_error_page` (:421-499) pins the three constants,
nine states of the helper, the probe needles, the `composer -> guard -> origin -> due -> parse ->
stamp -> navigate` order and every call site; `p2_parity.rs:54-59` pins the probe script.
Counterfactuals: E1 (level trigger again) fails `:435:9`; E2 (5_000 -> 1_000) fails `:428:9`
`left: 1000 right: 5000`; E3 (40_000 -> 10_000) fails `:429:9`; E4 (stamp before parse) fails
`:472:77`; restored -> desktop 17 passed, runtime 1/23/13/4/26/13/10/0, smoke 26/26.
Live: Chromium's own error page does retry the failed navigation but with backoff (counting
socket: 162 connections in 47 bursts over 150 s, gap tiers 1 s / 5 s / 30 s, quiet windows up to
30 s at 39.5 -> 69.5 s and 91.8 -> 121.8 s; an untouched error page recovered by itself 1554 ms
after the mock came up), so the reload only matters when the host returns inside a quiet window.
`probe_err_origin` shows every failed navigation is a new document with a new `timeOrigin`, and
`probe_slow14` (build 31, 14 s slow host) shows the old 5 s re-navigate was de-duplicated by
WebView2 (one request, commit at 14059 ms) — the rev43 hypothesis that it aborted the pending
navigation did not hold here. `verify-shell/run28_chrome_error_reload.mjs` holds the error page
until age >= 42 s and 6 s without a connection before swapping the counting socket for the mock:
build 32 (45 s, PID 32372, CDP 53005, `MUSEDESK_TEST_MUSE_HOSTS=127.0.0.1:8799,127.0.0.1:8797`)
phase A `theater_wait_composer(20000)` true in 267 ms with the page now the mock and its
composer, phase B the bot turn completes in 6651 ms with `[ERRREL] echo:...#1`, phase C a dead
port (8796) returns false in 6080 ms and stays on chrome-error, phase D a slow host (first byte
after 8 s) commits in 8327 ms; the no-reload rebuild of the same script
(`run28.b31.noreload.out`) goes red — phase A false after 20067 ms, phase B 18431 ms (Chromium's
own retry), phase C green. Regression `run27` on build 32 (`run27.b32.out`): turn 1 45.59 s
`SECOND-FAST#2`, turn 2 5.63 s `SECOND-FAST#3`, gaps `[31215, 13533]`. Still open: the reload
always targets `account.url`, both gaps are constants, a site-served 5xx page is not an error
page, each poll may cost two 2 s evals (timeout up to ~4.25 s over budget), and the real muse.ai
cold start was not re-run.

Twenty-ninth pass (P8.27 — `bot_pool` / `merge_judge` / `subgraph` on the real muse.ai site).
Build 32 was not rebuilt; `verify-shell/run29_real_stage_nodes.mjs` drives three projects through
the real shell with the two hand-logged accounts (`muse-A` wendy / `muse-B` haha, both
`https://muse.ai`) and three real bots (`real-bot-A` `bot-1a288fa020f-0`, `real-bot-B`
`bot-1a288fa5bcc-1`, judge `real-judge-A` `bot-1a28e2bc45f-2`). Final run `run29.muse.out` (31
lines, no duplicated rows) all green: pool `proj-1a28e396da4-f` 27.57 s / 4 dispatches,
`in/pool/out` done attempt 1, both candidates `{"status":"done","contract":"done","text":"POOL-OK"}`
(`runs.pool.output` ok 2 / failed 0); judge `proj-1a28e39d990-10` 37.72 s / 5 dispatches,
`in/pool/judge/out` done attempt 1, `runs.judge.output` = choice 1 / judge
`bot-1a28e2bc45f-2` / out `JUDGE-OK` / score 0 / scores two (A -> 1, B -> 2, both 0) / keywords
`["更简洁","更贴合指令（只回一行","judge-ok）的候选更好"]`, `judge-1.md` = a raw `1` plus
`ARTIFACT status: DONE files: -`; subgraph parent
`proj-1a28e3a6d29-12` 11.73 s / 5 dispatches, `runs.sg.output = {"dispatches":2,"out":"SUB-OK",
"projectId":"proj-1a28e3a6d1f-11"}`, parent `out-1.md` = `SUB-OK`, the event reads
`project proj-1a28e3a6d1f-11: 2 dispatch(es), completed=true failed=false cancelled=false`, child
dir snapshot identical (`project.json` 16-hex sha256 prefix + size) with no artifact files; the
previous green run (`run29.muse.v3.out`) gave 23.04 s / 29.23 s / 12.31 s. Shape facts the first
runs got wrong: `output_file` fed by `bot_pool` stores the candidates **array** (`ok` / `failed` /
`candidates` live only in `runs.pool.output`); `merge_judge`'s `out` port is the picked **text**,
so `out-1.md` is `JUDGE-OK` (the score JSON is `runs.judge.output`); `project_graph_state(child)`
is `null` until the child has run standalone (never called for the child here, so its attempt is
unobserved); a child ending at `output_file` forwards `{}` (a `bot_chat` sink forwards its text);
and a child's `artifacts/` dir exists from creation (empty) without any artifact files. The rev44
review tightened the script (non-empty snapshot assertion, `POOL-OK` / `JUDGE-OK` / `SUB-OK`
markers, attempt 1 on pool / judge / parent runs, `dispatches >= 2`, `failed=false` /
`cancelled=false` in the event) and the final run is that hardened script. Still open: the keyword
splitter keeps full-width parentheses and identical candidates all score 0; the serial `bot_pool`
is from the `run_pool` source comment (only phase wall times were measured); the real-site cold
start / reload was not re-run; concurrency / cancel on the real site; a three-way or non-identical
judge candidate set.

Thirtieth pass (P8.28 — real-site cold start and `chrome-error` reload on muse.ai). Build 32,
no rebuild. New scripts outside the repo: `verify-shell/run30_cold_real_site.mjs`,
`verify-shell/proxy_toggle.mjs`, `verify-shell/run30b_err_reload_realsite.mjs`. Cold start
(`run30.cold.out`, green): the shell auto-activates muse-A at launch, so the script first
`hibernate_account`s each account (closing its webview), then `activate_account` (fresh
webview, first navigation to `https://muse.ai`), samples that webview's own CDP every 200 ms
and calls `theater_wait_composer` (script-default 120 s timeout; the `.out` does not print the argument). muse-A: new CDP 58987, attached +464 ms,
https loading +2280 ms, composer +3363 ms, wait **true 2687 ms**, complete +3677 ms; muse-B:
new CDP 50881, attached +413 ms, loading +2459 ms, composer +2666 ms, wait **true 2466 ms**,
complete +3293 ms; `errorDocs=0` in both (direct navigation reached the site). Error reload
(`run30b.errreal.out` / `run30b.errreal6.out`, both green): shell restarted with
`--proxy-server=127.0.0.1:8795` (proxy_toggle: blackhole drops CONNECT → chrome-error,
forward tunnels to muse.ai); blackhole 4 s → two chrome-error docs (+770 ms, +982 ms, gap
212 ms), forward at +4024 ms, https doc first sampled +6520 ms, wait **true at +7101 ms**;
blackhole 6 s → error docs +733 ms and +5786 ms (gap 5053 ms: a fresh error doc while still
blackholed), forward at +6002 ms, https doc sampled +10829 ms
(`evalErrs=2`), wait **true at +19271 ms**. Sampler "first seen" times are wall-clock polls
and lag the doc's `performance.timeOrigin` (e.g. +10829 ms vs ~+6.8 s after activate);
Chromium's own CONNECT retries show in the proxy log, so error-doc count is not a navigate
count; the script asserts wait=true, >=2 error docs before forward, the final state and the
proxy counters, not who issued each navigation (in `errreal6` the https doc origin is only
1023 ms after the second error doc's origin), so 'the wait's own navigate recovered it' is
inference. Still open: OS-level cold start (profile cleared); real-site concurrency / cancel.

Thirty-first pass (P8.29 — real-site concurrency and cancel on muse.ai). Build 32, no rebuild;
fresh shell PID 9568 (from `tasklist`; the `.out` files do not record the shell PID) / main CDP
65043 (`run31.real31d.out:1`) without proxy args (the shell from the Thirtieth pass was killed). New script `verify-shell/run31_real_concurrency_cancel.mjs` drives real bots
`real-bot-A` (`bot-1a288fa020f-0`, muse-A) / `real-bot-B` (`bot-1a288fa5bcc-1`, muse-B). Final
run `run31.real31d.out` green: stage A (different accounts, same tick) P1 `proj-1a28e81f7ae-a`
11.10 s / P2 `proj-1a28e81f7b9-b` 11.49 s (gap 389 ms, total 11.49 s), `out-1.md` `CONC-A` /
`CONC-B`, all nodes attempt 1; stage B (both `real-bot-A`) P3 `proj-1a28e822b81-c` 14.47 s / P4
`proj-1a28e822b90-d` 26.13 s (gap 11.66 s = one full turn, total 26.13 s), `CONC-C` / `CONC-D`,
attempt 1; stage C (`in -> bot_chat{A} -> bot_chat{B} -> out`, `project_cancel` at +1.21 s while
botA ran) ends `status=cancelled`, `in` / `botA` done, `botB` cancelled attempt 1, `out` cancelled
attempt 0, only `botA-1.md` (no `botB-1.md` / `out-1.md`), events end `node.dispatched botB`
then `project.cancelled "2 node(s) stopped"`, flag cleared. Shapes: `get_project().status` stays
at its last persisted value (`idle`) during a step (`state.json` is written at step end), so
"in flight" is read from disk (events has `node.dispatched botA`, no `node.completed botA`, no
`state.json`); `project_cancel` returns `{ok, status:"idle"}` at once while the step is in flight
(it builds a throwaway `Executor` at `bot_cmds.rs:1169` just for `emit_report`, no step runs) and
the cancel fires at the next checkpoint (right after botA returns, +10.723 s -> +10.726 s);
the event log still contains `node.dispatched botB` because `chain` records `EmitEvent` before
`RunNode`'s `poll_cancel()` (`executor.rs:511`) — botB never ran. The first run used the shell
launched with `--proxy-server=127.0.0.1:8795`; `run31.real31.out` only covers the first 120 s
of polling (`status=idle disp=0 runs=null out=null`, events stop at `node.dispatched bot`; P5
stops at `node.dispatched botA`, flag left on disk). The later disk state lives in the project
dirs: `proj-1a28e77fb06-0/events.jsonl:5` has muse-A's `node.retrying "等待「muse-A」回复超时
（240s）；发送前气泡 0 个；空快照重拍 2 次"`, `proj-1a28e77fb5f-1/events.jsonl:5` has the muse-B
one and its `state.json` shows `bot` done on `attempt: 2` with `out="CONC-B"` (state.json mtime
21:27:16, ~278.7 s after `project.started` ts 1797686557620; in-step event `ts` are pinned to
step start at `executor.rs:349`, so the "~4 min" has no event timestamp to back it). The
muse-A page texts `未确认送达` / `仍在发送中` were seen via the probe only and are not archived
in any `.out`. A shell without proxy args ran all three stages in 10–16 s per turn, attempt 1
— do not use the test proxy for real-site runs. Red runs were over-strict script assertions:
`real31b` failed `C-botB-not-dispatched` (expected no `node.dispatched botB`), `real31c` failed
`A-gap` (different-account gap <= 3 s; actual 6186 ms). Parallelism evidence is the timing
contrast (different-account total
~ one turn vs same-account total ~ two turns, same-account gap 11.6–12.5 s), not server-side
send timestamps; different-account gaps varied 0.39–6.19 s. Still open: OS-profile-cleared cold
start; a three-way / non-identical `merge_judge` set; rev42 low 1–4.

Thirty-third pass (P8.31 — account-card settings parity with the Electron app). The account
tab card now carries the original repo's account-level settings instead of name + url only: a
colored initial avatar (`color`), `置顶` / `静音` / group badges, a `note || host` subtitle
(`extractHost`, so no note shows `muse.ai`), and a right-click / gear `编辑账号设置` form (colour,
note, group, proxy, UA default/Chrome/Firefox/custom + custom UA, zoomFactor 0.5–3.0, pin, mute);
`+` opens the same form in `新建账号 / 创建` mode. `AccountDraft` takes `pinned` / `muted` /
`zoomFactor`, `AccountPatch` takes `color` / `zoomFactor`; the eight swatches (hex + Chinese
labels) follow `src/theme/tokens.ts`, `create_account` trims `color` like `update_account` does,
and a rejected patch leaves the stored account untouched (the store patches a clone and commits
only after validation). `update_account` applies effects to a live webview: url → `navigate`,
zoom → `set_zoom` (also applied when a window is first built), and a UA / custom UA / proxy
change closes the window and only after a successful `close()` marks the account hibernated
(clearing the active pointer) so the next wake rebuilds it with the new spec; a failed close
returns the error without touching the book. Evidence: `cargo test --offline -p musedesk-runtime`
runtime_flow 11 passed (new `original_account_settings_survive_create_and_patch`); `node
rust/scripts/ui_smoke.mjs` 148 → 169 passed (21 `accounts:` assertions); real shell
`verify-shell/run_p831.mjs` (`p831_real.out`, release rebuilt after the rev1 fixes, shell PID
31036 / CDP 59461): temporary account `acct-1a28ed67c0e-0` created with rose / note / group /
pinned / muted / custom UA / zoom 1.25 → card avatar `rose`, subtitle `主号备注`, badges
`置顶|静音|工作`; activate keeps it active on zoom 1.5; UA change returns `active: null` with the
id in `hibernated` and the card hibernated (color `sky`, badges `置顶|工作`); `color: "neon"`
errors `unknown color: neon` and leaves `sky`; right-click form prefilled (`f-zoom=1.5`,
`f-ua=auto`, custom UA hidden); re-activate returns `wake-after-ua` (active restored, hibernated
cleared, spec ua=auto/zoom 1.5 — ledger only); temp account deleted and `accounts.json` restored
byte-equal to the two real accounts (`muse-A` / `muse-B`), screenshot
`verify-shell/shots-release/06-account-settings.png`. Not observed / open: both `set_zoom` return
values are ignored and the actual WebView2 page zoom was never read; the wake after a UA change
only checked the ledger, not the rebuilt window's `navigator.userAgent` (and not that a fresh
window was built); `ensure_account_window` still returns any existing window unconditionally, so
a close still pending when the account is re-activated could reuse the old spec (not reproduced);
`muted` is stored and badged only (no notification consumer in the Rust shell); `pinned` skipping
auto-hibernation is covered by the runtime unit test only, not re-run in the real shell. Not
ported in this pass: drag reorder, group filter strip, per-account cooldown timer, split view,
context-menu items beyond settings, avatar upload / profile sync.

Thirty-fourth pass (P8.32 — sidebar group filter strip + drag reorder). The accounts tab now
ports the other two pieces of the Electron `Sidebar.tsx`: a group filter strip above the list
(`全部` + each group in account order + `未分组` when some account has no group, with the
selected chip marked `on`) and HTML5 drag & drop on the account cards. When a concrete group is
selected a ⏾ button calls the new `hibernate_group` command (empty group string = ungrouped),
which marks same-group accounts that are neither hibernated, pinned nor active and closes their
live windows — same rules as Electron `viewManager.hibernateGroup` minus the `isGenerating` /
open-tab checks the Rust shell does not model. Drops compute the new order from the full account
array (precisely Electron's `handleDrop`) and call the new `reorder_accounts` command, backed by
`musedesk_runtime::accounts_store::reorder_accounts` (listed ids first, unlisted keep relative
order, unknown/duplicates ignored). The filter is view state only (not persisted) and falls back
to `全部` when the selected group disappears. Evidence: `cargo test --offline -p
musedesk-runtime` runtime_flow 11 → 13 passed (`reorder_accounts_follows_order_and_appends_unlisted`,
`hibernate_group_targets_only_same_group_unpinned_non_active`); `node rust/scripts/ui_smoke.mjs`
169 → 183 passed (14 new `accounts:` assertions, three counterfactual runs 4 / 2 / 3 red);
real shell `verify-shell/run_p832.mjs` (`p832_real.out`, release built 7m29s, shell PID 26172 /
CDP 62960): 4 temp accounts over the two real ones → chips `全部|工作|个人|未分组`, filter `工作`
shows only the two work cards, moon hibernates only the unpinned work account, `未分组` shows the
two real + ungrouped temp card, dragging the last card onto the first reorders to
`P832-无组, muse-A, muse-B, P832-工作1, P832-工作2, P832-个人` (state + DOM, drag state cleared),
cleanup returns to `muse-A / muse-B` with `active` unchanged and `accounts.json` byte-equal to
the backup, screenshot `verify-shell/shots-release/07-group-filter.png`. Note: the first
real-shell run exposed a bug in the acceptance script's cleanup (it deleted every id including
the two real accounts); it was killed, `accounts.json` restored byte-equal from the backup, the
script fixed to delete only the temp ids and re-run. Not observed / open: the ungrouped moon
button was exercised in smoke + unit tests only (not clicked in the real shell to keep the real
accounts untouched); drag was driven by synthetic `DragEvent` data (no human drag recording);
no generating / tab skip in `hibernate_group`; reorder has no concurrency versioning. Still not
ported: avatar upload / profile sync, cooldown timers, split view, other context-menu items.

Thirty-fifth pass (P8.33 — account context menu). Right-clicking an account card now opens an
in-app context menu (ported from `electron/menu.ts::showAccountContextMenu`) instead of jumping
straight to the edit form: `刷新当前账号` calls the new `reload_account` command (evals
`window.location.reload()` in the account webview, disabled for hibernated accounts), `复制备注`
works on `navigator.clipboard.writeText` with an `execCommand("copy")` fallback (disabled when the
note is empty), `编辑账号设置…` opens the form, `清除此账号登录缓存…` confirms then calls the new
`clear_account_data` command (closes the window, marks the account hibernated, clears the active
pointer when it pointed there, saves, then removes the account's WebView2 profile dir with up to
20 × 100 ms retries), and `删除账号…` (red danger style) shares `deleteAccountFlow` with the card's
✕ button. The menu opens at the pointer clamped into the viewport and closes on an outside
mousedown, Escape, scroll/blur or any picked item. Evidence: `node rust/scripts/ui_smoke.mjs`
183 → 205 passed (22 new `accounts:` assertions, two earlier ones rewritten, 24 added names / 2 removed, net +22; fake backend gains
`reload_account`, `clear_account_data`, `delete_account`; four counterfactual runs 1 / 1 / 3 / 2
red, restored sha256 prefix `60919d7a692c`); release rebuild 09:31:46 → 09:33:53 (2m07s
incremental, dist exe 7,955,968 B sha256 `f6a090001d98…`); `verify-shell/run_p833.mjs`
(`p833_real.out`, 10 lines, shell PID 22368 / CDP 54160): menu shows the five items + two
separators at the pointer, `刷新当前账号` reloads the local test page (hits 1 → 2), `复制备注`
puts the note on the real system clipboard (read back as `P833备注测试`), `清除此账号登录缓存…`
flips the card to hibernated and deletes `accounts/<id>` (467 ms), reload is then disabled,
Escape / outside mousedown close the menu, menu delete removes the temp account and cleanup
leaves `accounts.json` JSON-equal to the backup with only the two real account dirs; screenshot
`verify-shell/shots-release/08-account-menu.png`. The first real-shell run exposed three bugs in
the acceptance script itself (BOM-prefixed clipboard read-back, checking dir deletion before the
backend retry loop finished, failing to restore an originally empty clipboard); fixed and re-run
on the same shell. Still not ported from the menu: split view, separate window, handoff, new tab,
force reload (ignore cache), mute/pin toggles, cooldown timers, wake/hibernate, profile sync and
devtools; `reload_account` needs a live window (Electron wakes the account instead) and has no
ignore-cache; the 2 s delete retry may still fail on a locked profile after the account is marked
hibernated.

Thirty-sixth pass (P8.34 — context menu toggle items). The account context menu (ported from
`electron/menu.ts`) gains three toggle entries between `刷新当前账号` and `复制备注`: `静音此账号` /
`取消静音` (`update_account` with `{muted: !acc.muted}`), `置顶防休眠` / `取消防休眠置顶`
(`{pinned: !acc.pinned}`) and `休眠释放内存` / `唤醒账号` (`hibernate_account` vs `activate_account`
by `isHibernated(acc.id)`), all through a shared `toggleFlag` → `render()`; the menu is now 8 items
and 3 separators. No Rust source changed this pass. Evidence: `node rust/scripts/ui_smoke.mjs`
205 → 222 passed (the fake backend's `activate_account` / `hibernate_account` / `get_state` /
`update_account` now drive a live `activeAccountId` + `hibernated` instead of constants; 17 new
`accounts:` assertions plus one renamed and one expectation widened (19 added / 2 changed, net
+17); four counterfactual runs 7 / 1 / 3 / 1
red, restored sha256 prefix `10c740928593`); `cargo test --offline -p musedesk-runtime` all green;
release rebuild 10:11:46 → 10:15:20 (3m31s, dist exe 7,956,480 B sha256 `34c136f2d81db527…`,
README.txt 1200 B, zip 2,513,971 B). Real-shell acceptance was NOT executed this pass: Windows
session 1 has been disconnected since 10:05:01, so WebView2 starts without a renderer and CDP lists
only a blank `page` target (`Runtime.evaluate` times out, `cdp_client.connect` reports no
`tauri.localhost` target); the 12-19 debug exe behaves the same and `tscon 1 /dest:console` is
denied (error 5). `verify-shell/run_p834.mjs` is written but has never run to completion
(`p834_real.out` absent, no screenshot). Still open: mute only writes the `muted` flag + card badge
(no WebView2 `ICoreWebView2::put_IsMuted`; Tauri's `WebviewWindow` has no `setAudioMuted`); the three
toggles sit between reload and copy-note (reload → mute → pin → sleep), whereas Electron's order is
reload → force reload → mute → pin → cooldown submenu → sleep, i.e. only sleep comes after the
cooldown; split view,
separate window, handoff, new tab, force reload, cooldown timers, profile sync and devtools are
still not ported.

Launch note (this sandbox, settled in P8.37): the shell needs
`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox"` and **the tool call
that launched it must stay alive** — the WorkBuddy sandbox injects `tsbx.dll` into every child process
and binds it to that call's session (`LSBOX_SHMEM_NAME` / `LSBOX_AUDIT_SHMEM`); once the call returns,
`CreateCoreWebView2EnvironmentWithOptions` for the next account UDF fails with `0x80080005` (57ms) or
wedges the main thread. So: Bash `run_in_background: true`, or PowerShell `run_in_background: true`
with a `Start-Sleep` keep-alive. While the call is alive, 13/13 activations succeed (561-995ms; the 282ms sample is the t+70s A/B in that same run) with
`Start-Process` and every `subprocess.Popen` flavour — the old "PowerShell cannot, Bash can" rule was
an artefact of the call lifetime, not of the shell. Job limits (KILL_ON_JOB_CLOSE only), token
(medium), env vars and stdio redirection were all ruled out. Details and evidence in
`VERIFICATION.md` («第四十一轮（P8.37）»).

Thirty-seventh pass (P8.35 — group_chat node, the OpenMausBot mechanism). A new `group_chat`
node kind (15 of 15 in `NodeKind::ALL`, label `Bot 群聊（圆桌）`, ports in `task` / `context` Text →
out Text + `transcript` Json = the per-turn entry array `round` / `botId` / `name` / `role` / `kind`
/ `status` / `text`, review entries also carry `verdict` / `reason`, failed ones `error`; `verdict`
/ `rounds` / `reworks` / `turns` / `ok` / `failed` / `delegations` / `skipped` / `warnings` live on
the node output top level only) lets several bots take turns over one shared transcript: `botIds`
(required, unknown / disabled members land in `skipped`), `mode` = `round_robin` (default: every
member once, cyclically from the start, the reviewer moved to the tail) / `lead` (`NEXT: 名字`) /
`auto` (`deciderBotId` picks 1..N or N+1 = keep order, fails open), `@mention` jumps a member to
the front (and may re-open a drained ring), an optional `reviewerBotId` answers `VERDICT: PASS` or
`VERDICT: REWORK | 修改点` (rework restarts from `reworkFrom`, default first member, and still walks
the whole ring; `maxReworks` default 3, clamped to 4, then `verdict = "rounds_exhausted"`; a missing
or unrecognised verdict fails open), `DELEGATE: <bot> | <task>` hands a sub-task to another enabled
bot (or one of `delegateBotIds`) on a fresh thread and records it under `delegations`, and
`maxTurns` (default 12, clamped 1..=24, decider and delegate turns count) caps the whole group.
Every turn re-checks `poll_cancel()`; failed / empty turns are recorded and the group goes on,
with `all N turn(s) failed` retryable when none succeed. Output JSON: `{ out, verdict, rounds,
reworks, turns, ok, failed, transcript, delegations, skipped, warnings }` with `turns == ok +
failed` (a decider turn counts in `ok` when it ran and in `failed` when its dispatch failed);
`cacheable` skips degraded (`failed > 0`) results like `bot_pool`. The per-turn context puts
`## 群聊记录` first (tail-truncated to `MAX_ARTIFACT_CHARS − 240`) and `## 上游输入` second
(capped at 1200 chars) so a long upstream context can never push the newest turns out of the
4000-char artifact window. UI: `#ins-group-row` in the inspector (mode, lead, decider, reviewer,
reworkFrom, maxReworks, maxTurns, member + delegate checkboxes, members labelled "按 Bot 列表顺序
发言") and card meta `N 人群聊`. Evidence: `tests/p8_group_chat.rs` 32 tests + `cargo test
--offline -p musedesk-core -p musedesk-runtime` 0 / 35 / 1 / 23 / 13 / 4 / 26 / 13 / 32 / 13 / 0 /
0 all green (`verify-shell/p835_test3.out`); `node rust/scripts/ui_smoke.mjs` 222 → 256 passed (34
`P8.35:` assertions, `p835_smoke2.out`); eight counterfactual runs 6 / 11 / 2 / 4 / 2 / 2 / 1 / 1
red (`p835_cf.py` E1–E4, `p835_cf_rev52.py` F1–F3, restored byte-identical from
`verify-shell/executor.rs.p835.bak` / `app.js.p835.bak` / `executor.rs.p835.rev52.bak`);
`cargo check --offline -p musedesk-desktop` green (`verify-shell/p835_check_rev52.log`). Real-shell
acceptance was NOT executed this pass (no `main.rs` change; session 1 still disconnected) and
`group_chat` has not been run on the real muse.ai site. Not ported: Jev's external LLM classifier,
multi-provider second opinion, cloud computer / Composio / Inbox / Departments / swarm; `@mention`
/ `NEXT:` use a case-insensitive substring match on member names (no real mention parsing); the
delegate thread carries no transcript; a failed reviewer turn also fails open to `verdict: "pass"`
(with `failed: 1`), so consumers that only look at `verdict` should check `failed` too.

Thirty-eighth pass (P8.36 — drag-to-connect canvas + the two video nodes, muse2api architecture).
Two new node kinds (`NodeKind::ALL` 15 → 17): `video_generate` (`视频生成（站点任务）`, inputs
`prompt` / `firstFrame` Text, `refImages` Json, `context` Text → outputs `video` Json + `file`
Text) runs a site task the muse2api way — submit → poll → download — through a new
`VideoDriver` trait (`submit` / `poll` / `cancel` / `download`; `VideoError { Busy, Timeout,
SiteChanged, Auth, Cancelled, Io, Config }` with only Busy / Timeout / Io retryable), and
`video_compose` (`视频合成（ffmpeg）`, inputs `clips` Json + `audio` Text → the same outputs) runs
local ffmpeg. Task rows live in `projects/<id>/video/tasks.json` (`version: 1`, `VideoTaskStore`),
the state machine is `Queued → Submitting → Processing → Downloading → Completed | Failed |
Cancelled | Interrupted`, and every entry into `run_video` first calls `recover_interrupted(now)`
so rows left unfinished by a previous process become `Interrupted` with `error = "app restarted
mid-task"` (progress kept as evidence, terminal rows untouched). Submit backs off `poll_ms * 2^k`
(capped 8 s) on `Busy` up to `busyRetries`; the poll loop checks `Completed` / `Failed`, then
`poll_cancel()`, then the deadline (timeout cancels the remote and fails retryable); downloads
retry `Io` twice; the mp4 is written with `Store::write_artifact_bytes` as
`v-vt-xxxxxxxx-<attempt>.mp4` (dimensions read from the `tkhd` box when the driver did not supply
them). `cacheable` caches a video node only when `value["status"] == "completed"`. Aspect ratio is
never stretched: `contain` = `scale=W:H:force_original_aspect_ratio=decrease,pad=W:H:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1`,
`cover` = `scale=W:H:force_original_aspect_ratio=increase,crop=W:H,setsar=1`, clips joined with
`concat=n=N:v=1:a=0` (single clip `null`), and there is no bare `scale=W:H` anywhere in the module
(`video::tests::clip_filter_never_stretches`). The shell side is `apps/desktop/src/video_site.rs`
(centralised site selectors, `SITE_SCRIPT_VERSION = 1`, `VIDEO_PATH = "/video"`; every script is a
synchronous IIFE returning a plain object because `eval_value` JSON-serialises the return value,
so a Promise would arrive as `{}`; `task_from` treats `{error: kind}` as a driver error only when
the snapshot has no `status` field) wired through `WebviewRunner::video` (`video_eval` takes the
per-account turn lock, activates the window, `ensure_video_page`, then evaluates; `video_download`
polls `window.__musedeskVideoDl` up to 120 s) plus the `project_artifact_media` command (base64,
`MAX_MEDIA_BYTES = 8 MB`). Canvas side (M1): drag any port onto another port — a dashed ghost
bezier (`#wb-ghost`) follows the pointer, snaps to the hovered target, turns red on a bad target;
`edgeVerdict` is the single "may these connect" decision shared by the click flow and the drag, so
both reject unknown ports / type mismatches / duplicate edges with the same wording; a drag only
adds an edge (card `left` / `top` never move), a sub-threshold (< 6 px) move stays a click, Esc or
`pointercancel` cancels, and a drop on empty canvas is a silent cancel; every edge is now drawn as
a 14 px transparent `edge-hit` path (click to delete) plus the visible `edge-line`. UI (M2): the
inspector gets `#ins-video-row` (bot, duration 5/6/8/10, aspect 9:16/16:9, prompt fallback,
timeout 1–1800, poll 1–60000, busy 0–5) and `#ins-compose-row` (aspect, height 16–4320, fps
1–120, fit contain/cover, ffmpeg path) with `clampCfgNum` (blank removes the key so the executor
default applies); cards show a progress bar driven by the newest `node.video_task` event
(`videoProgressOf`), and clicking an `.mp4` / `.m4v` / `.webm` / `.mov` artifact calls
`project_artifact_media`, builds a Blob URL and opens `<video controls>` in `#wb-preview-stage`
(`object-fit: contain`, stage `aspect-ratio` set from `videoWidth / videoHeight`; `closePreview`
pauses, clears `src`, calls `load()` and revokes the URL). Evidence: `tests/p8_video.rs` 13 tests;
`video_site::tests` 6 tests; `cargo test --offline` all green (0 / 35 / 23 / 6 / 23 / 13 / 4 / 26
/ 13 / 32 / 13 / 13, `verify-shell/p836_test.out`); `node rust/scripts/ui_smoke.mjs` 256 → 326
passed (70 `P8.36:` assertions, `p836_smoke.out`; the fake backend gained
`project_artifact_media` and the palette CATALOG the two kinds, and every `#wb-edges path` count
assertion now counts `path.edge-line`); four counterfactual runs 6 / 4 / 3 / 1 red
(`verify-shell/p836_cf_rev54.py` F1–F4, restored byte-identical from `app.js.p836.bak` /
`video.rs.p836.bak` / `executor.rs.p836.bak`). Real-shell acceptance (M4) was NOT executed this
pass: session 1 is still disconnected, `WebviewRunner::video` and the `video_site.rs` selectors
have never run against the real muse.ai site, and this machine has no ffmpeg / ffprobe, so
`video_compose` was only verified through its config-error paths and filter-string assertions.
Still open: `project_artifact_media` caps at 8 MB and there is no asset-protocol fallback, so
bigger clips just `alert`; `mp4_dimensions` reads `tkhd` only (the whole file is loaded into
memory); `model` reaches `VideoSubmit` but `submit_script` ignores it, and `firstFrame` /
`refImages` are not wired into the site selectors yet; `audio` only gets `-c:a aac -shortest`; the
download base64 round-trip doubles memory for large files; the drag was exercised only with
synthetic `PointerEvent`s in headless Chrome (no real pointer / touch / high-DPI pass).

Thirty-ninth pass (P8.36 rev55 — the 7 low-severity notes from rev54). `edgeVerdict` now rejects
self-loops (`from.node === to.node` → `不能连自己`) so the click flow and the drag share one
verdict; the poll loop treats a `cancelled` / `interrupted` snapshot as terminal instead of
spinning to `timeoutSec` (and the trailing sleep is `!task.status.is_terminal()`); the submit busy
backoff is clamped by the deadline (`Instant::now() >= deadline` at the top of the loop,
`sleep(min(backoff, remaining))`, one shared `video_timeout` helper for both the submit and poll
timeout paths); `videoProgressOf` checks keywords before the percentage regex and only accepts the
exact `TASKID STATUS N%` shape, plus `busy` (`submit busy, retrying`) and `cancelled` branches
(`cancelled` is checked after `failed`, so `failed: … task cancelled …` still reads as failed;
the dead `composed` branch is gone). Smoke grew 326 → 331 (click-flow self-loop, `mutePortClick`, `busy`, `cancelled 40%`,
`failed … 30%`; the tautological "compose has no bar" is labelled an invariant and the compose
event case now asserts it never bleeds into the video_generate bar); `p8_video` grew 13 → 15 (terminal poll snapshot, busy backoff deadline).
Counterfactuals G1–G3 (`verify-shell/p836_cf_rev55.py`): 2 / 1 / 1 red, restored identical. Docs
synced: `DESIGN-video.md` §10 heading de-duplicated, `bot_cmds.rs:1034`, "9 keys", new §11;
`VERIFICATION.md` stale DESIGN parenthetical rewritten.

Fortieth pass (P8.36 rev56 — M4 real-site acceptance; the site script is now **v2, a chat turn**).
muse.ai has no `/video` page: `https://muse.ai/video` is the chat shell and the library's 创建视频
button only opens `https://muse.ai/` with the composer pre-filled with `I want to create a video
of`. The v1 script failed on the first real run with `site_changed: generate button not found
(script v1)`; driving the account webview over CDP showed the actual flow — type the prompt into
`textarea[data-hatch-composer-prehydration-input]`, click `[data-hatch-composer-action="send"]`,
wait for a new `[data-hatch-thread-media][data-hatch-video-wrapper="true"]` bubble whose
`aria-label` carries the site uuid, click it to mount `[data-hatch-media-lightbox]` and read the
`blob:` `<video src>` (1280x720, 10 s for the observed run). `video_site.rs` was rewritten to
match (`SITE_SCRIPT_VERSION = 2`): `chat_url_of` → `https://host/`, `ensure_video_page` returns at
once when the composer is already there, submit remembers `window.__musedeskVideoBase` /
`__musedeskVideoLastBody` so poll can tell a new bubble (and a new failure line) from the old
ones, poll parses the uuid into `remoteId` and reports the player's `width` / `height` (now mapped
in `task_from`), cancel clicks the composer stop button, and `video_download` closes the lightbox
after the bytes are in hand. Real run on muse-A (project `proj-1a2963d42a2-0`, 116 s): submit →
`processing 20/40/60%` → `completed`, `remoteId 0287bfa1-6e87-4b85-8fd8-aa9dd35b9d34`, 1280x720,
artifact `video-vt-d749bc43-1.mp4` 12,793,914 B (`ftyp isom` + `moov` + `mdat`). Desktop tests 23
→ 24 (`video_site::tests` 6 → 7); smoke unchanged at 331. Counterfactuals G1–G3
(`verify-shell/p836_cf_rev56.py`): 1 / 1 / 1 red, restored identical. Docs: `DESIGN-video.md` §12,
`VERIFICATION.md` round 40. Known limits: the chat flow cannot pick duration / aspect (the site
decides), a full page reload loses the poll baseline (the poll waits out `timeoutSec` instead of
claiming an old video), and the `data-hatch-*` names are the site's own.
After the rev56 review (PASS WITH NOTES, 1 medium + 5 low) the poll now checks that the
lightbox belongs to this task (`mine`, dismisses a stale one and reports `processing 55`),
waits for `videoWidth > 0 && videoHeight > 0` before `completed` (a 0x0 player is `80`), the
failure line needs a known previous body (`seen &&`), submit only accepts the composer
textarea (no arbitrary fallback), and cancel closes a stale lightbox first. Desktop tests
25 (`video_site::tests` 8, new `rev56_guards_stale_lightbox_zero_size_and_old_failure_line`);
counterfactuals G1–G4 (`verify-shell/p836_cf_rev56.py`, backup 24,991 B): 1 / 1 / 2 / 2 red,
restored identical.

Forty-second pass (P8.38 rev58 — the last six notes from rev55 / rev56; the Forty-first pass,
rev57, was the environment-only `0x80080005` investigation recorded in `VERIFICATION.md` round 41
and a launch note above, no code change). The poll sleep is now
clamped by the deadline (`sleep(poll_ms.min(remaining))` in the busy branch and at the loop tail),
so a 60 s `pollMs` cannot oversleep `timeoutSec`; a `VideoAction::Cancel` is only sent when the task
has started (`video_started`: a `remote_id` or past `Submitting` / `Queued` — `cancel_remote_if_started`,
shared by the submit / poll cancel-flag paths and `video_timeout`), so the submit phase does not
click the page's stop button for someone else while a task that is still generating without a
remote id (the v2 chat flow gets the uuid only with the final video bubble) is still cancelled; a
new `VideoAction::CloseLightbox` (`close_lightbox`; desktop: `video_eval_raw` +
`CLOSE_LIGHTBOX_SCRIPT`, no `ensure_video_page`) is sent by `video_timeout` and `fail_video` once
the task has started (`dismiss_video_lightbox`), so a timeout or a failure leaves the account page
on the chat instead of on the video modal and a submit-phase failure does not activate the account
window for a lightbox it never opened; `video_download` closes the lightbox through the same raw
eval (it no longer reloads the chat and clears `window.__musedeskVideoBase` after the bytes are
read); `HAS_PROMPT_SCRIPT` only accepts the composer textarea
(`textarea[data-hatch-composer-prehydration-input]`, no arbitrary `textarea` fallback); and
`cancel_script` replies `{status:"not_running"}` instead of `cancelled` when no stop button is
mounted (the desktop Cancel branch maps that to a Config error). `SITE_SCRIPT_VERSION` 2 → 3.
Desktop tests 25 → 26 (`video_site::tests` 9, new `rev58_probe_and_cancel_report_the_truth`);
`p8_video` 15 → 18 (new `video_generate_poll_sleep_never_overshoots_the_deadline`,
`video_generate_cancel_still_sent_while_generating_without_remote_id`,
`video_generate_failure_closes_the_lightbox`); smoke unchanged at 331. Counterfactuals G1–G7
(`verify-shell/p836_cf_rev58.py`, backup `video_site.rs` 27,003 B / `executor.rs` 141,651 B):
1 / 1 / 1 / 1 / 1 / 2 / 3 red, restored identical. Docs: `DESIGN-video.md` §13,
`VERIFICATION.md` round 42.

Forty-third pass (P8.38 rev58 — M4 real-shell re-verification, docs only, no code change).
The rev58 release (`dist/MuseDesk/MuseDesk.exe`) was launched with the P8.37 recipe
(`run_in_background` launch script, `--remote-debugging-port=0 --no-sandbox`, activeAccountId
temporarily set to muse-A) and ran `video_generate` on the live chat flow with muse-A
(`bot-1a288fa020f-0`). On the idle chat page `HAS_PROMPT_SCRIPT` evaluated `true`,
`cancel_script(null)` returned `{status:"not_running", remoteId:null}` (not `cancelled`) and
`CLOSE_LIGHTBOX_SCRIPT` without a lightbox returned `{closed:false}`. A — cancel while generating
(`proj-1a2970d0e07-0`, `timeoutSec 120`): `vt-732b6253 submitted (5s, 9:16)` → `processing 20%`
with `stop=1` and no remote id → `project_cancel` → `cancelled` at 1.9 s (that sample still read `stop=1`; the post-terminal FINAL read at 05:22:28,
about t+3.9 s, read `stop:0`), `base=2` / `bubbles=2` untouched, page stayed on
`https://muse.ai/`. Per `video_started` a `Cancel` goes out without a remote id and the desktop
arm runs `cancel_script`; the run logged no Cancel return value, so that call is inferred from the
code path plus the DOM samples. B —
timeout (`proj-1a2970dc057-1`, `timeoutSec 8`): attempt 1 `vt-fd711844` timed out with `stop=1`,
`stop` sampled 0 at t+5.8 s (consistent with the cancel click); attempt 2 `vt-c6d3c23d` first replied `submit busy, retrying: the
site is still generating the previous reply`, then submitted, reached `processing 40%`, timed out
with `stop=0` (the cancel script's no-stop branch would answer `not_running`, mapped to a `Config`
error and discarded by `let _ =`; the reply itself was not read this run), and the
node failed → `project.failed` at 13.0 s; both task rows carry `remoteId:null`, page never changed
(`base=2`, `ta=1`, `lb=false`). Site-side follow-up (`p838_m4_after.out`): about 1.5 minutes later
the thread gained two video bubbles (`bubbles` 2 → 4) after three submissions (one cancelled, two
timed out); the log only has the aggregate count, so "one per timed-out attempt, none for the
cancelled one" is an inference, not a per-submission mapping — what the site does internally is
undetermined, so this is not evidence that stop cannot cancel an accepted generation. What is
confirmed is app-side: the `cancelled` / `failed` rows never claim those late bubbles, and the page
never changed. Not observed this round: `CloseLightbox` /
`video_eval_raw` with a lightbox actually open (neither run opened one), a submit-phase `stop=0`
timeout on the real site, and the full success path on the live site (still only the rev56 116 s
run). `VERIFICATION.md` round 43.

Forty-fourth pass (P8.39 — > 8 MB preview through the Tauri asset protocol).
`project_artifact_media` no longer errors above 8 MiB: `media_reply(name, path, len)`
(`bot_cmds.rs:275`) keeps the `{name, mime, bytes, base64}` reply up to `MAX_MEDIA_BYTES`
(`:269`, 8 MiB) and returns `{name, mime, bytes, assetPath}` above it without reading the file;
the page (`app.js:1828` `openVideoArtifact`) turns `assetPath` into `convertFileSrc(assetPath)`
(`http://asset.localhost/<percent-encoded path>` on Windows) and creates no Blob URL
(`wb.previewUrl` stays `null`). The asset scheme is enabled by the `tauri` `protocol-asset`
feature (`apps/desktop/Cargo.toml`; pulls `http-range 0.1.6`, new in `Cargo.lock`) plus
`app.security.assetProtocol = { enable: true, scope: ["$APPDATA/workspace/projects/*/artifacts/*"] }`
in `tauri.conf.json` — `$APPDATA` is `app_data_dir()` and the store root is `app_data_dir/workspace`,
so the design doc's `$APPDATA/com.musedesk.rust/projects/...` path and the `asset:default`
capability do not apply (tauri 2.13.1 has no asset permission; core protocols ignore capabilities).
tauri-build rejects a half-changed config at compile time (enable false + feature on, or feature off
+ enable true). Tests: desktop 26 → 28 (`media_preview_switches_to_an_asset_path_above_eight_megabytes`,
`asset_protocol_config_covers_media_previews`); ui_smoke 331 → 336 (fake `convertFileSrc` +
big-media handler + 5 P8.39 assertions); `cargo test --offline --workspace` green at
`0 / 35 / 28 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 18 / 13`. Control experiments (`verify-shell/p839_cf.py`,
backups under `verify-shell/*.p839.bak`, restored identical): G1 (old hard cap) / G2 (old scope path) /
G3 (`>` → `>=`) red the unit tests; G5 (ignore assetPath) / G6 (raw path as src) red ui_smoke
(335 passed / 1 failed); G4 (drop the feature) / G7 (`enable: false`) fail in tauri-build before the
tests run. Real shell (rebuilt `dist/MuseDesk/MuseDesk.exe`, 8,502,272 B sha256 `95117b2b630ff576…`,
main CDP port 57023, `verify-shell/p839_asset_shell.mjs` → `verify-shell/p839_shell.out`): a synthetic
13,400,000 B `v-big-1.mp4` in a throwaway project opened through `selectProject` + `openArtifact`;
`<video src>` = `http://asset.localhost/C%3A%5C...%5Cartifacts%5Cv-big-1.mp4`, `wb.previewUrl === null`;
in-page `fetch(src)` → 200, `content-type: video/mp4`, `content-length: 13400000`, 13,400,000 bytes;
`fetch(src, {Range: "bytes=0-99"})` → 206 `bytes 0-99/13400000`, 100 bytes; `<video>` itself sent
`Range: bytes=0-` and got 206 `bytes 0-1023999/13400000` (tauri's 1000 KiB chunk);
`convertFileSrc("C:\\Windows\\win.ini")` → 403; closing the preview cleared `src` and left
`previewUrl` null. Decode was not exercised (`readyState: 0`, `videoError: 4` — the test file is a
zero-padded fake mp4 and this machine has no real > 8 MB clip / ffmpeg). The launched shell was killed,
`accounts.json` restored byte-for-byte (902 B sha256 `6d7fcd6c4528783c…`), the throwaway project
deleted. dist: exe 8,342,016 → 8,502,272 B, README.txt 2,193 B, zip 2,721,139 B
sha256 `41d03985b801b137…`. Docs: `DESIGN-video.md` §4.7 / §10 / §14, `VERIFICATION.md` round 44.

Forty-fifth pass (P8.39 rev59 — M4 real-site > 8 MB playback re-verification, docs only, no
code change). The P8.39 release (`dist/MuseDesk/MuseDesk.exe`, 8,502,272 B sha256
`95117b2b630ff576…`) was launched with the P8.37 recipe (`verify-shell/run_p839_real_launch.sh`,
`activeAccountId` temporarily `acct-1a28888b5ad-0` muse-A; main CDP port 61685, muse-A webview
port 54753 `聊天 — wendy https://muse.ai/` — both ports match the two `DevToolsActivePort` files
but are not in the `p839_real_*` archive, nor is the mjs command line) and ran `video_generate` on the live chat flow with
real-bot-A (`bot-1a288fa020f-0`, 5 s, 9:16, `timeoutSec 300`, `pollMs 1500`;
`verify-shell/p839_real_video.mjs` → `p839_real_video.out` 65 lines, `p839_real_state.json`,
`p839_real_tasks.json`, `p839_real_events.jsonl`, `p839_real_project.json`). Project
`proj-1a2978d777c-0`: `vt-a0a00c87 submitted (5s, 9:16)` / `processing 20%` at t+4.0 s → 40% at
t+12.1 s → `lb=true` with 60% and 65% already logged at t+100.4 s (the false→true flip is inferred
from the `video_download` polling path; no eval return was captured) → `completed 100%` at
t+112.8 s (`lb` still true) → `state=done attempt=1`, `lb=false` at t+116.8 s; `tasks.json` completed, progress 100,
`remoteId 895ad5fa-395d-4062-8619-9f00f8e472ae`, `width 1280 height 720`, no warnings. Artifact
`video-vt-a0a00c87-1.mp4` 17,007,472 B (2.03× the 8 MiB cap; the sha256 `b2b9b633d0b03ac734b6c9c3…`
was taken ad hoc before the throwaway project was deleted and is not in the archive), so `project_artifact_media` took the `assetPath` branch. Workbench preview (`selectProject` +
`openArtifact`): `<video src>` = `http://asset.localhost/C%3A%5C...%5Cvideo-vt-a0a00c87-1.mp4`,
`readyState: 4`, `networkState: 1`, `videoWidth: 1280`, `videoHeight: 720`, `duration: 10`,
`err: null`, `previewUrl: null`, `stageAspect: "1280 / 720"`; muted `play()` advanced
`currentTime` to 2.460048 s after 2.5 s (`paused: false`); `fetch(src)` → 200 `video/mp4`
17,007,472 bytes; closing the preview cleared `src` and kept `previewUrl` null. So the asset
protocol path decodes and plays on the live clip (the round-44 synthetic file could only reach
`readyState 0` / `videoError 4`). Site-side notes: 9:16 was requested but the site returned
1280×720, and `durationSec 5` came back as `duration: 10` (`durationMs 0`); the stage takes the
clip's real ratio and `object-fit: contain` keeps it unstretched. Attribution left open: `lb`
false → true at t+100.4 s and true → false between t+112.8 s and t+116.8 s are consistent with the
`video_download` poll opening the site player lightbox and the tail sending `CloseLightbox` via
`video_eval_raw` (no `ensure_page`), but no eval return value was captured this run; `activate_window` focus-stealing still unsampled. Cleanup: only
the launched `E:\...\dist\MuseDesk\MuseDesk.exe` (pid 3500, from the live
`Get-CimInstance Win32_Process` output, not archived) was stopped — the seven
`D:\Program Files\MuseDesk\MuseDesk.exe` processes are the original Electron app started by the
user at 15:34 and were not touched; `accounts.json` restored byte-for-byte (902 B sha256
`6d7fcd6c4528783c…`), throwaway project deleted (`workspace/projects` empty). No cargo / smoke
re-run (no code change). `VERIFICATION.md` round 45.

Forty-sixth pass (P8.40 rev60 — the `video_download` Io retry sleep is clamped by the
deadline; code change). `run_video`'s download retry branch used to sleep a bare
`Duration::from_millis(cfg.poll_ms)` (`executor.rs:2308`, `pollMs` up to 60 s -> two retries up
to 120 s), oversleeping the generation budget; it now takes the same `deadline` the submit-busy
and poll sleeps use: `let remaining = deadline.saturating_duration_since(Instant::now());
sleep(Duration::from_millis(cfg.poll_ms).min(remaining));` (`executor.rs:2308-2312`; with zero
budget left `min` is 0, so the retry fires immediately; `DOWNLOAD_RETRIES = 2`, the
`download failed: ... (retry)` warning and `dl_left` are unchanged). New test
`video_generate_download_retry_sleep_is_clamped_by_the_deadline` (`tests/p8_video.rs:852`:
`timeoutSec 1` + `pollMs 5000` + a `Completed` snapshot + two `VideoError::Io` failures -> the
third download succeeds; asserts `elapsed < 3 s`, `NodeState::Done`, 3 download calls, 2
`download failed` warnings). `p8_video` 18 -> 19; `cargo test --offline --workspace` green
`0/35/28/6/23/13/4/26/13/32/19/13` (`verify-shell/rev60_cargo_ws.out`, rc 0). Counterfactual
(`verify-shell/rev60_cf.py`, backup `executor.rs.rev60.bak` sha256 `028d858c20f59e8d...`,
restored identical): G1 revert to the bare `sleep(poll_ms)` -> the test fails at
`tests/p8_video.rs:882:5` with `download retry sleep overshot the 1s deadline: 10.0493839s`
(`rev60_cf_G1.out`); G2 a fixed 4 s cap instead of the deadline -> fails with `8.0471794s`
(`rev60_cf_G2.out`). Not re-run on the live site (runtime-only logic; the live run never hit a
download Io retry). `DESIGN-video.md` section 15, `VERIFICATION.md` round 46.

Forty-seventh pass (P8.40 rev60 M4 — real-site `video_generate` re-verification on the rebuilt
dist, docs only, no code change). The P8.40 release (`dist/MuseDesk/MuseDesk.exe`, 8,502,784 B
sha256 `f04a3d20e0807c6b...`) was launched with the P8.37 recipe (`verify-shell/run_p840_real_launch.sh`;
`accounts.json` backed up to `p840_real_accounts.backup.json` 902 B sha256 `6d7fcd6c4528783c...`
and `activeAccountId` set to `acct-1a28888b5ad-0` muse-A; three stale `DevToolsActivePort` files
removed first; main CDP port 64630, muse-A webview port 51076; probe `p840_probe.out` shows both
accounts enabled and the muse.ai page ready with `ta=1 stop=0 lb=false bubbles=3`). Script
`verify-shell/p840_real_video.mjs` -> `p840_real_video.out` (64 lines) + `p840_real_state.json`.
Project `proj-1a297b50be8-0`: `vt-1cdc79c8 submitted (5s, 9:16)` / `processing 20%` at t+4.0 s
(`stop=1 base=3 bubbles=3 ev=6`) -> `stop=0` at t+12.1 s -> `processing 40%` at t+16.1 s -> at
t+96.3 s `stop=1` with the site reporting `processing 20%` again (progress went 40% -> 20%, a
site-side wobble) -> `lb=true bubbles=4` with 60% / 65% at t+100.4 s -> `state=done attempt=1
mdone=true` (`ev=15`, `lb=false`) at t+112.4 s; `tasks.json` completed, progress 100,
`remoteId 6f761b71-bdae-4477-9ecc-6a53dd7cdd61`, `url blob:https://muse.ai/24cb5734-...`,
`width 1280 height 720`, `warnings []`. Artifact `video-vt-1cdc79c8-1.mp4` 15,542,731 B (1.85x
the 8 MiB cap) — this time the script itself hashed it: sha256
`a4c83b9ab74528c45795bc1cb7838753d17dcd53fd3602707f8e335de9f1a07b` (closes the round-45 "sha
not archived" note). Preview (`selectProject` + `openArtifact`): `<video src>` =
`http://asset.localhost/C%3A%5C...%5Cvideo-vt-1cdc79c8-1.mp4`, `readyState: 4`, `videoWidth:
1280`, `videoHeight: 720`, `duration: 10`, `err: null`, `previewUrl: null`, `stageAspect:
"1280 / 720"`; muted `play()` -> `currentTime 2.460064`, `paused: false`; `fetch(src)` -> 200
`video/mp4` 15,542,731 bytes; closing cleared `src`, `previewUrl` stayed null. So the rev60
change does not break the live path — though the clamped download-retry branch itself was not
triggered (`warnings []`, the download succeeded first try) and rests on the unit test +
counterfactual only. Cleanup: only the launched `E:\...\dist\MuseDesk\MuseDesk.exe` (pid
22764, started 16:25:21, from the live Get-CimInstance output, not archived) was stopped; the five `D:\Program Files\MuseDesk\MuseDesk.exe`
processes are the original Electron app started by the user at 15:34 and were not touched;
`accounts.json` restored byte-for-byte (`6d7fcd6c4528783c...`, active back to
`acct-1a28888b60a-1`); throwaway project deleted (`workspace/projects` empty). No cargo /
smoke re-run (no code change). `VERIFICATION.md` round 47.

Forty-eighth pass (P8.41 rev61 — firstFrame / refImages are uploaded as composer attachments, script v4; code change). `video_site.rs` adds `RefImage` + `resolve_ref_images` (artifact name / path / data URL, 6 MiB per image, 12 MiB total) and three sync scripts scoped to the composer root (`[data-hatch-composer-chrome="true"]`): `clear_attachment_script` (one `移除附件` click per eval, `busy` while a reply generates), `attach_script` (`DataTransfer` + `set input.files` + `change`, refuses while a leftover is mounted), `attach_state_script` (root-scoped `img[alt="<name>"]` + `leftovers` count; a missing root is `siteChanged`). `bot_cmds.rs` `video_submit` resolves the refs from the Store and runs clear (both the with-refs and the no-refs path) -> attach -> wait (6 s, one retry; ready only when every thumbnail is mounted and `leftovers == names.len()`; every failed attempt clears the strip) -> send under one account turn lock; `clear_composer_leftovers` confirms an empty strip after at most 24 click ticks (else `siteChanged`); the data URL error preview truncates by chars. Desktop tests 28 -> 35 (`video_site::tests` 16), workspace 0/35/35/6/23/13/4/26/13/32/19/13, ui_smoke 336. Counterfactual G1 (drop the attach call) / G2 (attach only the first image) / G3 (document-wide `img[alt]` lookup) / G4 (byte-sliced error preview -> panic) / G5 (no clear on the no-refs path) all red. Release rebuilt after the first review fixes (rev61 REVISIONS_REQUIRED: high 1 root-scoped thumbnails, medium 2 byte-slice panic + no-refs clear, low 4) and again after the incremental re-review (rev61 rev2, PASS WITH NOTES: low 1 clear script root missing -> `siteChanged`; low 2 the clear helper reads `left` in the loop and sleeps one tick after the last remove click; low 3 `attach_script` looks the file input up INSIDE the composer root; MiB wording in the dist README): `dist/MuseDesk/MuseDesk.exe` 8,560,640 B sha256 `e0a862645de4ce8c…`, `dist/MuseDesk/README.txt` 2,845 B sha256 `57996938e813b70a…`, zip 2,741,621 B sha256 `943f11e2381cc193…`. Live muse.ai runs on the rebuilt dist: `proj-1a297e4d1b2-0` / `vt-3beed80b` (16,451,229 B) and, on the rev2 build, `proj-1a297fddb56-0` / `vt-60383a74` (17,893,514 B, sha256 `ed1c3573…`, 1280x720, preview plays) - two thumbnails + 2 remove buttons inside the composer root at t+0.22 s, `sawSend: true` (send only after both thumbnails), the composer root empty afterwards while the thread keeps the same-named `img[alt]` (3 then 6 document-wide, 0 in the root), task done at t+132 s.
Forty-ninth pass (P8.42 rev62 — `video_compose` real-ffmpeg verification; test-only, no production code changed). Adds `video_compose_runs_real_ffmpeg_when_a_binary_is_provided` to `tests/p8_video.rs` (1204 -> 1603 lines, 20 tests): opt-in via `MUSEDESK_TEST_FFMPEG` (returns with a printed skip note before touching anything when unset, so plain `cargo test` stays hermetic); when set it generates lavfi fixtures (1080x1920 / 2 s, 640x480 / 1.5 s, a 640x480 gray clip with a red 100x100 top-left box, and PCM .wav tones of 1 s and 4 s), runs the InputText -> Transform(`{{in_json}}`) -> VideoCompose graph through the executor, and checks what ffmpeg produced: `mp4_dimensions` from the real tkhd (1080x1920), ffprobe csv streams, nb_frames 105 (30 fps x 3.5 s), the cropdetect content box (contain: 1060x810 at 2.3 s = the 4:3 clip letterboxed; cover: 1080x1920 = no bars), a pixel probe on the gray/red clip under cover (rgb(128,128,128) at (4,4) = the box was cropped away, not stretched), the `node.video_task` event, no leftover `video/compose-*.mp4`, and the `-shortest` behaviour (1 s tone under a 2 s clip: aac,audio,1.000000, container 2.0; 4 s tone: aac,audio,2.020000, container 2.0). Run with `MUSEDESK_TEST_FFMPEG=E:/.../tools/ffmpeg/package/ffmpeg.exe cargo test --offline -p musedesk-runtime --test p8_video -- --nocapture` -> 20 passed, rc=0; without the variable 20 passed (one skipped note), rc=0; workspace 220 passed (14 suites) rc=0; ui_smoke 336 rc=0. Counterfactual `verify-shell/rev62_cf.py` (backup `video.rs.rev62.bak` sha256 `48156f40bef1ccbb`) all red at the intended assertion: CF1 contain without pad -> got 1080x1920, CF2 no `-shortest` -> aac,audio,4.000000, CF3 audio input ignored -> no audio stream, CF4 cover without increase+crop -> the corner stays red rgb(253,0,0); restored byte-identical. Gotcha recorded: `shutil.copy2` restore keeps the old mtime, so cargo reused the sabotaged build (the baseline run then failed with `unused variable: audio`); the script now `os.utime`s the restored file. No production code touched, so dist was not rebuilt (exe 8,560,640 B sha256 `e0a862645de4ce8c…`, zip `943f11e2381cc193…` unchanged). Still open: a short tone is not padded with silence, no loudness normalisation, no multi-clip audio, `+faststart` not asserted, only this ffmpeg/ffprobe build on Windows, and the composed mp4 was not opened in the real shell preview.
Fiftieth pass (P8.43 rev63 — `video_compose` audio: pad a short track with silence, then cut it at the picture). `video.rs` 978 -> 993 lines: `compose_args`' audio branch now emits `-map {i}:a? -af apad -c:a aac -shortest` (before: no pad at all, so a 1 s tone under a 2 s clip left the last second silent); `-shortest` still cuts a longer track at the picture end and is also what terminates the infinite `apad`. Unit test `args_map_the_filter_and_audio` asserts `-af apad` + `-shortest` with audio and neither without. `tests/p8_video.rs` 1603 -> 1607 lines: the real-ffmpeg short-tone assertion is now `(1.95..=2.3)` on the audio stream (was `<= 1.2`), the long-tone one gained the same lower bound. Real ffmpeg run: `[real-ffmpeg audio 1s] tone1=2.020s | h264,video,2.000000` + `aac,audio,2.020000` (before: `tone1=1.000s`, `aac,audio,1.000000`), `[real-ffmpeg audio 4s] tone4=2.020s` + `aac,audio,2.020000`; contain / cover / cover-crop lines unchanged. `rev63_p8v_real.out` 20 passed rc=0; `rev63_p8v_noenv.out` 20 passed rc=0 (skip note); `rev63_cargo_ws.out` 220 passed / 14 suites rc=0; `rev63_smoke.out` 336 rc=0. Counterfactual `verify-shell/rev63_cf.py` (backup `video.rs.rev63.bak` sha256 `3050a6bbecdc7ed2`, run timeout 420 s, CF2 now swaps `-shortest` for `-t 5` because removing it under `apad` would run forever) -> CF1 contain stretch :1471, CF2 over-pad aac 5.000000 :1566, CF3 audio dropped :1552, CF4 cover stretch rgb(253,0,0) :1536, CF5 no `-af apad` aac 1.000000 :1566 — all rc=101, restored identical. dist rebuilt: `MuseDesk.exe` 8,561,152 B sha256 `707031d3ed2649fa…` (release build 2m 38s, exit=0), `README.txt` unchanged 2,845 B `57996938…`, zip 2,741,786 B sha256 `5b12c0ea7a017672…` (both members hash-equal to the loose files). No real-shell launch this round (the change is local ffmpeg arguments, covered by the real-ffmpeg tests). Still open: loudness normalisation, multi-track audio, `+faststart` unasserted, ffmpeg-build-sensitive assertions, composed mp4 never opened in the shell preview.
Fifty-first pass (P8.44 rev64 — `video_compose`: wall-clock cap + kill for the ffmpeg child; review fixes: UI field, error variants, doc sync). Closes rev63 review mid #1 (`Command::output()` waited forever while `-af apad` is unbounded and `-shortest` was the only thing ending it). The bounded-pad alternative (`apad=whole_dur=…` / `-t`) was rejected: it needs the concatenated picture duration and the node only has clip paths (no duration in config, executor has no ffprobe dependency). `video.rs` 993 -> 1155 lines: `DEFAULT_COMPOSE_TIMEOUT_SEC = 120` (min 1 / max 3600), `ComposeConfig.timeout_sec` read from `config.timeoutSec` (out of range -> `config.timeoutSec must be within 1..=3600, got N`), new `ChildOutcome { Exited, TimedOut { secs, stderr } }` / `ChildError { Spawn, Log, Kill, Wait }` and `run_child_with_timeout` (`.try_wait` every 10 ms, `kill()` + `wait()` at the deadline; a failing `kill()` first re-checks `try_wait` for a race-exit and otherwise returns `ChildError::Kill` instead of blocking in `wait()`; stdin null, stdout discarded, stderr captured to `%TEMP%/musedesk-child-<pid>-<seq>-<nanos>.log` and deleted — a pipe would need a draining thread that an orphaned grandchild holding the write end blocks forever). Unit test `compose_timeout_defaults_and_is_validated` (120 default, 30 honoured, 0 and 99999 rejected; also asserts the `video_compose` `node_catalog()` default carries `timeoutSec: 120` and parses to 120). `executor.rs` `run_compose` spawns through `run_child_with_timeout(&mut cmd, Duration::from_secs(cfg.timeout_sec))`; `TimedOut` removes `out_tmp` and returns the config error `video_compose {id}: ffmpeg timed out after {secs}s and was killed (raise config.timeoutSec, max 3600, for a longer compose): {tail}`; `Spawn` still reads `ffmpeg not found (…)`, `Log`/`Kill`/`Wait` get their own messages. `musedesk-core/src/catalog.rs` gained `"timeoutSec": 120` in the `video_compose` defaults (contract: every key the executor reads has a default); `ui/index.html` + `ui/app.js` gained the `ins-compose-timeout` field (clamped 1..=3600) and `ui_smoke.mjs` the matching mock default + 3 clamp/sync assertions; `DESIGN-video.md` now documents `timeoutSec` and the cap. `tests/p8_video.rs` 1607 -> 1718 lines: `hanging_ffmpeg(dir, marker)` (a `.cmd`/shell script that sleeps ~3 s and only then writes a marker file) + always-on `video_compose_kills_a_hanging_ffmpeg_at_timeout_sec` (`timeoutSec: 1` -> node Failed, error has `timed out after 1s and was killed` + `timeoutSec`, elapsed < 10 s, no `compose-*` tmp, no `node.retrying`, marker still absent 4 s later, then the script dir is removed); the opt-in real-ffmpeg test gains a block running `ffmpeg -re -stream_loop -1 -i clipA.mp4 -f null -` under a 1 s cap -> `TimedOut { secs: 1 }`, `[real-ffmpeg timeout] killed after 1.0417427s`. Runs: `rev64_kill.out` 1 passed rc=0 5.12 s (`[compose-timeout] killed at 1.0880498s`); `rev64_p8v_real.out` 21 passed rc=0 5.33 s; `rev64_p8v_noenv.out` 21 passed rc=0 5.22 s with `--nocapture` (skip line present); `rev64_cargo_ws.out` 222 passed / 14 suites rc=0; `rev64_smoke.out` 339 passed rc=0. Counterfactual `verify-shell/rev64_cf.py` (backups `video.rs.rev64.bak` / `executor.rs.rev64.bak`, run timeout 420 s, `all(rc == 101)`): CF1 deadline never fires (`if false`) :1265, CF2 abandon without kill -> marker written :1285, CF3 `from_secs` -> `from_millis` (error says `after 0s`) :1265, CF4 `timeoutSec` ignored (hardcoded 120) video.rs:1111 — all rc=101, restored identical (`ef6dcea2…` / `8c076b01…`). dist rebuilt: `MuseDesk.exe` 8,562,176 B sha256 `2c056005cb9e3fe0…` (release build 1m 29s, exit=0), `README.txt` unchanged 2,845 B `57996938…`, zip 2,742,526 B sha256 `4e0c11ab05de9667…` (both members hash-equal to the loose files). No real-shell launch this round. Still open: default 120 s cap never actually reached (only 1 s), a fixed cap can kill a very long compose on a slow machine (non-retryable config error; the message now points at `config.timeoutSec`, and the inspector has the field), a `.cmd`/wrapper `ffmpegPath` leaves grandchildren alive (no Windows process-group kill; real ffmpeg has none), `musedesk-child-*.log` cleanup is unasserted, plus the rev63 list (silence level, multi-track audio, `+faststart`, build-sensitive assertions, composed mp4 not opened in the shell preview).

Fifty-second pass (P8.45 rev65 — `ui_smoke.mjs` waits for the browser to exit and retries the removal, so the smoke's temp dir no longer leaks into %TEMP%; review fixes: comment wording, a 3 s child-exit diagnostic). Root cause (evidence): HEAD's tail `child.kill(); try { rmSync(work, {recursive, force}) } catch {}` deleted `index.html` / `app.js` / `fake_tauri.js` and then failed on `profile\` (EBUSY/EPERM, swallowed) — Windows `kill()` is an async TerminateProcess and Chromium helpers still hold the files; all 68 leftover `musedesk-ui-smoke-*` dirs have top-level entries `profile` + `style.css` and add up to 1,364.3 MB of 1,521.8 MB of `musedesk-*` in %TEMP% (8,338 entries; newest 12-21 19:49 = the rev64 smoke). A 3-run probe of the HEAD script leaked 2/3 (probabilistic race). `rust/scripts/ui_smoke.mjs` 1713 -> 1744 lines (125,398 B, sha256 `3dbf0205d9236987…`, CRLF, 0 bare LF): `waitChildExit(c, ms)` at :1651-1659 (`exitCode`/`signalCode` set -> true, else `once("exit")` or the timeout), `removeWork(dir)` at :1660-1671 (8 x 250 ms `rmSync` retries), `stopBrowser()` at :1672-1677 = `child.kill()` -> `if (!(await waitChildExit(child, 3000))) console.error("browser still alive 3 s after kill: pid " + child.pid)` -> `if (!(await removeWork(work))) console.error("temp dir left behind: " + work)`; the early `devtools target not found` exit calls `await stopBrowser()` at :1690 and the WebSocket section sits in `let res; try { … } finally { await stopBrowser(); }` (:1694-1727), so a ws error or page exception cleans up too. TEST_SRC, the 339 assertions and all Rust/UI code are untouched. Runs: `rev65_smoke_run.out` + `rev65_smoke1/2/3.out` 339 passed rc=0 each, dir count 68 -> 68 every time, no `temp dir left behind` line. Counterfactual `verify-shell/rev65_cf.py` (`rev65_cf_run.out`, `.rev65.bak`, restore + `os.utime`): CF1 = old `stopBrowser` body (call site stays in `finally`) -> leak 1/3 runs (run 3, rc 0, 339 passed), CF2 = wait/diagnostic lines dropped, retry loop kept -> 0/4 leaks; `restored identical: True 3dbf0205d9236987 | dirs left: 68`. dist not rebuilt (script only), no real shell. Still open: the 68 old dirs and ~157 MB of Rust-test `temp_dir()` dirs (fences 26.6, p8v-compose-real-* ~62.7, media-reply 8.4, p3/p5/p6/p7/p8/ref/rev prefixes) are still in %TEMP% (manual cleanup pending); a failed `removeWork` or a 3 s timeout only logs (exit code unchanged); nothing permanent asserts a clean smoke leaves no new dir; CF1 hits only some of the time; the `devtools target not found` cleanup path is unasserted; `child` has no `on("error")` handler if `spawn` itself fails (pre-existing).

Fifty-third pass (P8.46 rev66 — the round-table (group_chat) tutorial is now in the panel: a workbench-header 「圆桌教程」 button opens a `#wb-guide` overlay with steps 0-8, two step buttons fill/open the real Bot / project forms, `Escape` closes it; +27 smoke assertions). The tutorial used to live only in the chat, so step 0 (reviewer role card) had to be copied by hand and step 1 required finding the sidebar forms from memory. `ui/index.html` 17,247 -> 28,355 B (434 lines, LF, sha256 `652de636500888ae…`): `:159` adds `<button id="wb-guide-btn" title="圆桌（群聊）搭建教程：0–8 步">圆桌教程</button>` at the left of `.wb-actions`; `:286` comment, `:287-414` adds `<div id="wb-guide" class="guide hidden" role="dialog" aria-modal="true" aria-labelledby="wb-guide-title">` inside `#workbench` (before `#wb-preview` at `:416`) — the overlay covers the whole workbench (header + canvas + right inspector/events/artifacts), so the right-hand panels and 「开始」 need the tutorial closed first (关闭 / Esc); the app sidebar stays usable: `.guide-head` (`#wb-guide-title`, `.guide-sub`, `#wb-guide-toggle` 展开全部/收起全部, `#wb-guide-close`) + `#wb-guide-body` (`.guide-intro` at `:299` says so explicitly + 9 `<details class="guide-step" data-step="0".."8">`, step 0 `open` by default). Copy matches `executor.rs` `run_group_chat` (:1334-1342 doc, :1509-1522 `round_sequence`, VERDICT / DELEGATE / NEXT parsing) and `catalog.rs` `default_config(GroupChat)`: step 0 reviewer bot (`reviewer` is only a label — the real reviewer is step 5's 审核 Bot; `<pre id="guide-reviewer-card">` at `:311` card sample with `VERDICT: PASS` / `VERDICT: REWORK | 具体要改什么`, do not reuse `real-judge-A`, edit `%APPDATA%\com.musedesk.rust\workspace\bots.json` for existing bots) + `#guide-fill-bot` (`:313`); step 1 project (brief / member bot / dispatch budget 24) + `#guide-fill-project` (`:325`); step 2 the 3 nodes (任务输入 / Bot 群聊（圆桌） / 产出文件); step 3 `{ "text": "…" }` via `config（JSON 对象）` (input_text has no dedicated field); step 4 the 2 edges (`任务输入.out → 圆桌.task`, `圆桌.out → 产出文件.content`; several edges may enter one input port but only the last one wins, click an old line to delete it before re-linking — `connectPorts` pushes and `resolve_inputs` overwrites); step 5 group settings (`round_robin` / `lead` `NEXT: 名字` / `auto` decider costs 1 extra dispatch and falls back to round-robin, no reviewer = `no_reviewer`, reworkFrom, caps 0–4 and 1–24 where maxTurns counts dispatches: speech / delegate / decider 1 each, members in Bot-list order with the reviewer moved to the tail, `DELEGATE:` outside bots); step 6 start (`VERDICT: PASS` ends, `REWORK | …` restarts, no VERDICT line = treated as pass; the right-hand 「事件」 list only prints `round N · done (X chars)` without names or verdicts — read the node card output preview, the per-turn artifacts `{node}-r{r}-t{t}-{botId}-{attempt}.md` (delegates `-del-`, decider `-dec-`) or `runs.<node>.output` in `state.json` for verdict / rounds / reworks / warnings; cancel lands between speeches, pause only between nodes — the pause button is grey while the group chat node runs); step 7 acceptance (artifacts `*.md`, `out` text with ` · 审核` / ` · VERDICT: …`, `transcript` port = JSON array of per-turn entries round/botId/name/role/kind/status/text (+ verdict/reason on reviewer entries, delegatedBy on delegate entries) while the totals verdict/rounds/reworks/turns/warnings sit beside it in output, `产出文件.content` becomes the file); step 8 rules (one turn = one dispatch, same-account webviews serial, `@成员名`, `NEXT:`, `DELEGATE: <Bot 名或 ID> | <任务>`, one round = everyone once, `max_turns` ends with a warning). `ui/app.js` 82,434 -> 84,936 B (2,472 lines, LF, sha256 `9da64830c4285baf…`): `wb.guideOpen` (:48), `setGuide(open)` (:1900, toggles `.hidden`, resets `#wb-guide-body.scrollTop` and focuses `#wb-guide-close` at :1905 when opening), `guideSteps()` (:1909), `syncGuideToggleAll()` (:1913, any closed `<details>` -> 展开全部 else 收起全部); `toggleBotForm(forceOpen)` (:2120) / `toggleProjectForm(forceOpen)` (:2184) extract the old inline `classList.toggle` from `#btn-add-bot` / `#btn-add-project` — `forceOpen === undefined` keeps toggle semantics, `true` only opens (repeat clicks do not close the form), and the `open` branch first expands a collapsed sidebar section (`if (collapsedSections.bots) toggleSection("bots")` at :2126 / projects at :2190) so the form is actually visible; listeners `#wb-guide-btn` (:2266), `#wb-guide-close` (:2270), `#wb-guide-toggle` (:2274 all open <-> all closed), `#wb-guide-body` capture-phase `toggle` listener for `<details>` (:2282, the event does not bubble), `#guide-fill-bot` (:2284 → `toggleBotForm(true)` + `b-role=reviewer` + `b-name=圆桌主编` + `b-card` from `#guide-reviewer-card` `textContent.trim()`, single source for the card), `#guide-fill-project` (:2291 → `toggleProjectForm(true)`); `Escape` (:2425) order is drag -> guide -> link. `ui/style.css` 27,061 -> 30,082 B (1,746 lines, LF, sha256 `6ca898a0169dcdb3…`, untouched by the review fixes): `:1110-1290` new block `.guide` (`position:absolute; inset:0; z-index:6; rgba(251,246,236,0.98)`), `.guide-head` / `.guide-body` (`overflow:auto`, `max-width:920px`), `.guide-step` + `summary::before` ▸/▾ (`[open]` shows ▾ and an `--accent` border), `.guide-num`, `code`/`pre` on `--well`, `.guide-btn`. `rust/scripts/ui_smoke.mjs` 125,398 -> 131,127 B (1,856 lines, CRLF, 0 bare LF, sha256 `f0da95976dbc3385…`): TEST_SRC `:492-600` adds 27 assertions (339 -> 366): hidden at boot, `parentElement === #workbench`, header button text, 9 `details` numbered 0..8, step 0 open and the rest closed, toggle label starts 展开全部, body contains 13 keywords (`VERDICT: PASS`, `VERDICT: REWORK`, `no_reviewer`, `NEXT:`, `DELEGATE:`, `max_turns`, `round_robin`, `config（JSON 对象）`, `只有最后连的那条生效`, `按派发次数算`, `state.json`, `warnings`, `整场群聊跑完才停`), 2 `.guide-btn` elements; then open via the header button, toggle-all opens all 9 with label 收起全部, hand-closing step 2 polls the label back to 展开全部 (50x10 ms cap instead of a fixed `sleep(30)`), toggle-all re-opens, toggle-all closes all, header button closes, reopen + `Escape` closes; `guide-fill-bot` opens the form, prefills reviewer / 圆桌主编 / card exactly equal to the `<pre>` `trim()` (both VERDICT prefixes present), overlay stays open, second click stays open (force-open), cancel closes; collapse the bots section -> `guide-fill-bot` expands it (`#bots-sec-body` without `collapsed`, localStorage flag cleared, computed display of `#bot-form` not none); `guide-fill-project` opens the project form, second click stays open, cancel, collapse the projects section -> `guide-fill-project` expands it and the form is visible; `#wb-guide-close` hides. Independent review (rev66, `VERDICT: REVISIONS_REQUIRED`) found three factual errors in the copy (one edge per input port / re-link replaces; pause+cancel between speeches; the events list printing speakers and verdicts) plus one edge-case bug (guide buttons opening forms inside a collapsed sidebar section) — fixed by copy edits, 2 JS lines and 4 assertions; full findings and the per-item fix log are in `REVIEW.md` / `verify-shell/rev66_review.md`. Runs (`verify-shell/`): `rev66_smoke2.out` 366 passed rc=0 (27 `PASS guide:` lines); `rev66_cargo_ws.out` 222 passed / 14 suites rc=0 (Rust untouched, not re-run); screenshots `rev66_shot.mjs` re-shot -> `verify-shell/shots-rev66/{wb_header,guide_default,guide_step5,guide_bottom}.png` (1280x820, same `FAKE_TAURI` mock: the 7 header buttons fit on one row, sidebar visible with the overlay open, step 0 renders fine). Counterfactual `verify-shell/rev66_cf.py` (`rev66_cf_run.out`, backup `app.js.rev66.bak`, restore + `os.utime`, each runs the real smoke): CF1 drop the `#wb-guide-btn` click listener -> `guide: header button opens the overlay` red (+ `overlay stays open…`), rc=1 / 364 passed 2 failed; CF2 toggle-all handler left with only `syncGuideToggleAll()` -> `guide: toggle-all opens all 9 steps` red (+2), rc=1 / 363 passed 3 failed; CF3 `toggleBotForm(true)` -> `toggleBotForm()` -> `guide: fill-bot is force-open, not a toggle` red, rc=1 / 365 passed 1 failed; CF4 drop the card prefill line -> `guide: fill-bot prefills role/name/card from the sample` red, rc=1 / 365 passed 1 failed; CF5 drop the `Escape` guide branch -> `guide: Escape closes the overlay` red (+1), rc=1 / 364 passed 2 failed; CF6 drop the bots-section expand line -> `guide: fill-bot expands a collapsed bots section` red, rc=1 / 365 passed 1 failed; CF7 drop the projects-section expand line -> `guide: fill-project expands a collapsed projects section` red, rc=1 / 365 passed 1 failed; `restored identical: True 9da64830c4285baf`. dist rebuilt after the fixes (`cargo build --release --offline -p musedesk-desktop` in 1m 25s, exit=0, `rev66_build2.log`; the first build was `in 1m 26s`, `rev66_build.log`): `MuseDesk.exe` 8,566,784 B sha256 `d021e4b446f952c7…` (was 8,565,760 B `5268cadf…`); `README.txt` 4,161 B sha256 `19e616137a12b9af…` (exe size bumped; the 圆桌教程 line was already there); zip 53,881,841 B sha256 `2f0163f7af7857ca…` (5 members, DEFLATE 6, date_time (2026,12,21,22,15,0), member sha == loose files). Real-shell check (WebView2, dist `d021e4b4…`, `verify-shell/rev66_real.mjs` -> `rev66_real.out`): 28 assertions ALL PASS / rc=0 over CDP on the real DOM (header button, 9 steps, toggle-all, fill-bot prefills the real form without submitting, Escape / 关闭, corrected copy); the old dist instance PID 6264 was closed gracefully and `MuseDesk.exe.old-20261221` removed (dist/MuseDesk is the 5-member set again); `%APPDATA%/com.musedesk.rust` files are byte-identical before and after. Still open: the real-shell check ran at 1280x820 only (990x750 workbench) — other zoom levels and the dark system theme were not looked at; the copy is static HTML and will not follow executor semantics changes (only 13 keywords are asserted); no state-aware linking (step 5 fields only exist with a `group_chat` node selected, step 3 has no "fill the sample task" button); the header button is covered by the overlay once open (real mouse path: 关闭 / Esc only); `guide-fill-bot` overwrites whatever was typed in the Bot form; open/expanded state is not persisted; steps 2 / 4 / 5 still have to be done by hand; verdicts / warnings are only visible via artifacts, the node-card preview and `state.json` (the event stream does not carry them); plus the rev64 / rev65 lists.

Fifty-fourth pass (P8.47 rev67 — the chat window from the screenshot becomes the third tab 「聊天」: icon rail + message stream + composer + profile side, driving the bound account's real webview through the existing `theater_*` commands; +66 smoke assertions, +1 optional Rust arg). `ui/index.html` 28,355 -> 38,726 B (541 lines, LF, sha256 `4d6b2c3b41e33e57…`): a `button.tab[data-tab="chat"]` joins the tab strip and `<section id="chat" class="chat hidden">` sits inside `#stage` after `#workbench` (`position:absolute; inset:0`), holding a 56 px `#chat-rail` (10 SVG buttons: chat / search / notes / tips / tasks / notify / apps / newchat / export / menu), `.chat-main` (`#chat-account-chip`, `#chat-refresh` / `#chat-page` / `#chat-new`, `#chat-banner`, `#chat-searchbar` + `#chat-search-count`, `#chat-stream`, `#chat-sub`, `#chat-composer` = `#chat-plus` + `#chat-input` + `#chat-send`) and `#chat-side` (`#chat-avatar` / `#chat-name` / `#chat-status`, four `#chat-side-tabs` buttons list / shield / fingerprint / mail with `aria-selected` + `aria-controls`, `#chat-side-body` as `role="tabpanel"`). `ui/app.js` 84,936 -> 110,107 B (3,160 lines, sha256 `be52efb70838db9c…`): `chat` state (`error` = extract failure -> 「同步失败」, `actionErr` = failed send / fill / new-chat / export -> red banner, `syncSeq` + `enterSeq` generation counters) + `CHAT_POLL_MS` 4000 / `CHAT_AFTER_SEND_MS` 2000 / `CHAT_MAX_MESSAGES` 30 / `CHAT_MAX_CHARS` 12000; `updateStageVisibility` keeps the account pane on the chat tab and toggles `#chat`; `switchTab` calls `enterChat` / `leaveChat` and re-checks `wb.tab` after its await; `enterChat` checks `alive()` after every await; `activate` re-binds `chat.accountId` instead of leaving the tab and passes `show: false`; `chatSync` = `theater_extract_conversation({accountId, maxMessages, maxChars})` polled every 4 s, drops a reply whose `seq` / binding went stale, and when the messages are unchanged only refreshes the chrome (`renderChat({keepBody:true})`) so the stream DOM, scroll position, selection and `aria-live` survive; `renderChatStream` keeps `scrollTop` unless the reader was at the bottom; `chatSend` = `theater_wait_composer({accountId, timeoutMs: 8000})` then `theater_inject_message({accountId, text, autoSend: true})` with an optimistic user bubble and a 2 s re-sync; `chatFill` = `theater_inject_message(..., autoSend: false)`; `chatNewSideChat` = `theater_new_side_chat`; `chatExport` = `navigator.clipboard.writeText` of the 「我：/ 助手：」 transcript (a failed copy is a red banner); `#chat-page` leaves through `switchTab("accounts")` + `activate()`; Escape clears `chat.query` and the search box (a card re-bind empties both too); `enterChat` drops `chat.messages` when the picked binding differs from the previous one; the `state-changed` listener re-binds the chat when the bound account is deleted (or falls back to the empty state with zero accounts); the profile side reads the real records (`wb.projects` 预定任务, `wb.events` 历史记录, account UA / zoom / proxy / partition rows, `wb.bots` filtered by `accountId`). `rust/apps/desktop/src/main.rs` 27,677 B (745 lines, CRLF, sha256 `e0de2efe736c4c43…`): `activate_account` gains `show: Option<bool>` (default true) — `if show.unwrap_or(true) { win.show()?; let _ = win.set_focus(); }`; the chat tab passes `show: false` (both in `activate` and when `enterChat` wakes a hibernated account) so the account webview is created / positioned without flashing over the chat panel or stealing focus; every other caller is unchanged. The account webview stays hidden on the chat tab (`accounts_set_visible(false)` in `switchTab` and again in `enterChat`). `ui/style.css` 30,082 -> 41,737 B (2,425 lines, sha256 `e1223207ac85bb4a…`): a P8.47 block on the shared tokens plus `--flag-soft` / `--flag-ink` / `--on-accent` (4 px spacing grid with 14px horizontal padding on the search pill / bubbles / tip cards and 1px 5px on inline code as optical nudges, 120 ms `cubic-bezier(0.2,0,0,1)` transitions, hover / `:active` / `:focus-visible` / `:disabled` on the clickable controls, `:focus-within` ring on the composer, no gradients; the only shadows are the 4 px `--well` avatar ring and the 1 px lift under the active side tab). `scripts/ui_smoke.mjs` 131,127 -> 163,611 B (2,418 lines, CRLF, sha256 `e48d6d995ac40e64…`): the fake backend gains `db.theater` (2-message convo + wait / inject / extract / newSide logs + `failExtract` / `delayExtractMs` / `tagExtract` switches) and `window.__emit`; 66 `chat:` assertions (366 -> 432 passed, 0 failed) covering the leave / re-enter timer, the 4 s poll, unchanged-poll DOM identity, stale-reply drop, `show: false`, zero accounts, deleted account, extract failure, failed send vs failed sync, failed export, `#chat-page`, notes / notify rails, a11y attributes. Counterfactuals `verify-shell/rev67_cf.py` CF1-CF18 (eighteen single-point mutations, each turns its named assertion red and exits 1; `restored identical: True be52efb70838db9c`). `cargo test --workspace --offline` 222 passed / 0 failed; `cargo build --release --offline -p musedesk-desktop` 1m 18s -> `rust/target/release/musedesk-desktop.exe` 8,587,776 B `e8403c34a7672186…`. Screenshots `verify-shell/shots-rev67/*.png` (five) from `rev67_shot.mjs` (real ui/ + fake backend, `--window-size=1280,820`, PNG viewport 1254x720). Not verified at smoke time (the two real-shell follow-ups below then drove the live shell over CDP): `theater_*` against a hidden live WebView2 (the smoke uses the fake backend); still open: `theater_cmds::activate_window` shows + focuses the account window during bot steps / `broadcast_prompt` (would cover the chat tab), no dark theme, the 4 s poll has no backoff. Real-shell follow-up: the rebuilt dist `MuseDesk.exe` (8,587,776 B `e8403c34a7672186…`) was launched with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9444 --no-sandbox"` and driven read-only over CDP by `verify-shell/rev67_real.mjs` -> `rev67_real.out`: 23 assertions ALL PASS / rc=0 (3 tabs, `#chat` hidden at rest, rail 10 / side 4, chat bound to `acct-1a28888b60a-1` as `muse-B` with 已连接, `theater_extract_conversation` returned 8 live messages with `err=""`, refresh re-extracted (syncedAt moved), search rail count / no-hit / Escape, 5 rails, 4 side tabs with aria-selected + aria-labelledby, menu collapse / restore, composer enabled but not clicked, leave -> poll null, re-enter -> rail reset + poll restarted); top-level `%APPDATA%/com.musedesk.rust` files unchanged (only `accounts/*/EBWebView` cache churn). That read-only pass sent nothing to the live account. A leftover dist instance (PID 55860) still holding `%LOCALAPPDATA%/com.musedesk.rust/EBWebView` had to be force-closed first: a new instance otherwise exits 101 with `WebView2 error: WindowsError(HRESULT(0x8007139F))`. Write-path follow-up (same dist exe launched by `verify-shell/run_rev67w_launch.sh` with `--remote-debugging-port=0`, so each webview writes its own `DevToolsActivePort`: main 63779, muse-B account 62283 on run 2; `verify-shell/rev67w_prep.py` backs up `%APPDATA%/com.musedesk.rust/accounts.json` 863 B `ffc1f1f1f641c2ae…` and flips only `activeAccountId` `acct-1a28888b5ad-0` -> `acct-1a28888b60a-1` (863 B `7d89500d9d4f46c3…`), because `boot()` activates the saved account and the chat tab binds the active one; `rev67w_post.py` restores the backup): `verify-shell/rev67_real_write.mjs` -> `rev67w_real2.out` (run 2, rc=1, 4 FAILED; run 1 aborted on a wrong extract assertion plus a 20 s `evaluate` timeout). Fill PASS (`#chat-plus` -> toast 「已填进账号页面的输入框（没发送）」, live `TEXTAREA aria-label="消息"` 0 -> 22 chars, `#chat-input` draft kept; composer cleared again via the prototype setter). Send PASS (`#chat-send` -> toast 「已发送到账号页面，2 秒后自动刷新回复」, optimistic bubble 9 -> 10, draft cleared, live DOM holds the text with 11 bubbles, the 2 s `chatSync` re-extracted `user|你：\n\nMuseDesk 壳验收：这是一条自动化验收发出的测试消息，请忽略。` at `syncedAt 1797908447380 -> 1797908451389`; the reply-wait loop (25 s cap) returned on its first sample because an older identical test message was already not last, newest message still `user|`, no assistant reply observed, elapsed time not logged). New side chat FAILS on the live site: `NEW_SIDE_CHAT_SCRIPT` looks for `[data-testid="hatch-chat-compose"]`, which is not among the 35 visible test ids (only `hatch-composer-placeholder-overlay` is), and its fallback `hatch-chat-switcher-trigger` only opens the side-chats panel (panel shell / sliding-surface / content and `hatch-side-chats-options` visible, panel text carries 「新旁聊」) while `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` still reports `hdr=false` because the entry is not in the `top<=76` header strip; three `trigger` results (`SIDE_CHAT_SETTLE_MS = 450` each) make `open_new_side_chat` return false, and `chatNewSideChat`'s trailing `await chatSync()` then clears the `chat.actionErr` it just set, so the run only saw `actionErr=""`, `toast=""`, 9 -> 9 messages and no header (the probe that saw an untestided button in the panel saved no output, so it is a lead only). Export FAILS without focus (`复制失败：… Document is not focused.`) and PASSES after `Page.bringToFront` (`verify-shell/rev67_real_export.mjs` -> `rev67w_export.out`, ALL PASS: toast 「已复制 9 条消息到剪贴板」, 642-char clipboard == `transcriptOf(snapMsgs)`; that run logged `before bringToFront` focus:true already, so it does not show the false -> true transition). `rev67w_post.out`: `accounts.json` back to 863 B `ffc1f1f1f641c2ae…`, top-level 0 changed / 0 added / 0 removed apart from the restored `accounts.json` (independent snapshot diff: only `accounts.json` + 57 cache files changed; `workspace/bots.json` 1,231 B `568cf18906e3d988…` untouched), only `accounts/*/EBWebView` cache churn (57 / 9 / 9). Two test messages now sit in the live muse-B conversation. Screenshots `shots-rev67/real_write_{fill,newside,sent,export,export_ok,final,reply}.png` (317,060 / 326,132 / 313,701 / 310,907 / 306,544 / 317,281 / 317,281 B); the hidden account-webview shots are all black (15,016 B) and kept only for the record. New side-chat fix follow-up (2026-12-22): `NEW_SIDE_CHAT_SCRIPT` in `rust/crates/musedesk-runtime/src/theater.rs` (9,983 B `e1ea0370696b5a2e…`) now walks legacy compose button -> the 「新旁聊 / New side chat」 entry inside `[data-testid="hatch-side-chats-panel-content"]` (clicks its closest `button / [role="button"] / a`) -> chat-switcher trigger, and returns `'none'` when the panel is visible without the entry; `p2_parity.rs` (24,463 B `2380278ea6b3815a…`) gains `new_side_chat_script_finds_the_panel_entry` (8 assertions). Counterfactual `verify-shell/rev67w2_cf.out`: reverting `theater.rs` to HEAD fails that test at `p2_parity.rs:67` (`hatch-side-chats-panel-content`), restoring gives `24 passed; 0 failed`. `cargo test --workspace --offline` 223 passed / 0 failed; `cargo build --release --offline -p musedesk-desktop` (build duration not logged) -> exe 8,588,288 B `d983788713312146…`; `verify-shell/rev67w2_dist.py` -> `rev67w2_dist.out` (dist exe 8,588,288 B, `README.txt` 4,931 B `393269ae6f2bb2b2…`, stale `MuseDesk.exe.old-20261222` removed, zip 53,892,802 B `ea160ab42f66dacc…`). Live probe `verify-shell/rev67w2_probe.mjs` -> `rev67w2_probe.out` (muse-B): with the panel closed the 31 visible test ids (34 with the panel open, 26 on `/thread/new`) contain no `hatch-chat-compose`; the trigger opens the panel whose only 「新旁聊」 match is a `SPAN.truncate` inside an untestided `BUTTON`; clicking it lands on `https://muse.ai/thread/new` with the header at 140,20, `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` true, 0 bubbles and the trigger gone. Real-shell re-check `verify-shell/rev67w2_verify.mjs` -> `rev67w2_verify.out` (10 assertions ALL PASS; the out has no rc line — the script exits on `fails === 0`; main CDP 58846 / account 60561): chat tab on muse-B with 7 messages -> `#chat-new` -> 7 -> 0 messages, `syncedAt 1797910158336 -> 1797910162387`, `actionErr=""`, live page at `/thread/new` with the 新旁聊 header and 0 bubbles, panel closed, stream shows the empty-state hint; invoking `theater_new_side_chat` again on `/thread/new` returns false (no entry to click — recorded, and noted as a gap: the Rust `open_new_side_chat` lacks Electron's already-on-an-empty-new-side-chat guard, and Electron's own `clickNewSideChat` has no panel branch either — `electron/theater.ts:1021` still looks for the vanished `hatch-chat-compose` — so the Electron build cannot open a new side chat on the live DOM either). The 7 -> 0 message drop is the end state only (`chatNewSideChat` clears `chat.messages` then awaits `chatSync()` while the page may still be navigating; the 4051 ms `syncedAt` delta ~ `CHAT_POLL_MS` suggests the first post-click sync re-read the old thread, inference from the timestamp, not logged). Two script limits are recorded in VERIFICATION.md: a visible panel whose 「新旁聊」 entry has not rendered yet returns `'none'`, so `open_new_side_chat` gives up on attempt 1 (`_ => return false`) and leaves the panel open; and the TreeWalker matches the first panel text node equal to 「新旁聊 / New side chat」 anywhere, so a side chat titled exactly 「新旁聊」 would be clicked instead of creating one (theoretical on the current DOM). The `taskkill /PID 33264` close echoed success but its rc was not archived. Screenshot `shots-rev67/real_write_newside_ok.png` 149,344 B. `rev67w_post.out`: `accounts.json` restored to 863 B `ffc1f1f1f641c2ae…`, top-level 0/0/0 besides it, cache 57 / 9 / 7, snapshots 3,269 / 3,271; the live muse-B account got two more 「新旁聊」 clicks (probe + verify). Side-chat guard + banner + Electron follow-up (2026-12-22, commit on top of 5b56321): `NEW_SIDE_CHAT_SCRIPT` now returns `'pending'` (not `'none'`) when the side-chats panel is visible but its 「新旁聊」 entry has not rendered yet (`theater.rs` 10,475 B `d4f7865dedbed335…`), and `open_new_side_chat` (`theater_cmds.rs` 25,739 B `f7f4013095426164…`) first runs Electron's guard — `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` true and no reply (`extract_last_reply_script(400)`) -> true — then loops `SIDE_CHAT_MAX_ATTEMPTS` = 5 times with `SIDE_CHAT_PENDING_MS` = 200 ms for `'pending'` (new test `theater_cmds::tests::open_new_side_chat_guards_empty_side_chat_and_retries_pending`); `p2_parity.rs` 25,663 B `28af5c352616b4f7…` adds the `'pending'` and order assertions (panel selector < pending return < trigger selector < trailing `'none'`); `ui/app.js` 110,468 B `5c31926d209490da…` makes `chatNewSideChat` skip `chatSync()` on failure so the red banner is not wiped (smoke `failNewSide` + `chat: a failed new-chat keeps its red banner (no chatSync wipe, no re-extract)`, 432 -> 433 passed); `electron/theater.ts` 44,256 B `725850d18589800e…` gains `NEW_SIDE_CHAT_ENTRY_SCRIPT` + `getNewSideChatEntryCenter` and `clickNewSideChat` clicks the panel entry before the trigger (panel already open) and polls 4 x 150 ms after the trigger, keeping the legacy compose check and the empty-header guard (Electron build not repacked; no node_modules — verified by `--experimental-strip-types --check`, an unchanged `gen_theater_scripts.py` output and a 13-assertion fake-DOM run `verify-shell/rev67w3_electron_entry_test.mjs` -> `.out`). `cargo test --workspace --offline` 224 passed / 0 failed; `cargo build --release --offline -p musedesk-desktop` rc=0 1m 36s (`verify-shell/rev67w3_build.log`) -> exe 8,600,064 B `77a7545713c7685c…`; `rev67w3_dist.py` -> `rev67w3_dist.out` (dist exe 8,600,064 B, README.txt 4,931 B `ee59f66ba9c2111b…` with 「8,600,064 字节」, zip 53,896,884 B `75fba20d8f5c1520…`). Counterfactuals `verify-shell/rev67w3_cf.py` -> `rev67w3_cf.out` CF1-CF5 (pending->none, panel moved after trigger, guard removed, app.js back to HEAD, electron/theater.ts back to HEAD — each fails its named test, restored byte-identical). Real-shell re-check `verify-shell/rev67w3_verify.mjs` -> `rev67w3_verify.out` (12 assertions ALL PASS; main CDP 56119 / account 58847): chat tab on muse-B 7 messages -> `#chat-new` -> `/thread/new` with the 新旁聊 header, 0 bubbles, panel closed, stream empty; `theater_new_side_chat` on `/thread/new` now returns true (the rev67w2 binary returned false) and a second `#chat-new` leaves the page on `/thread/new` with `actionErr=""` and banner `chat-banner ok hidden` (no red banner); screenshot `shots-rev67/real_write_newside_guard_ok.png` 54,061 B. `rev67w3_close.out` records `taskkill /PID 41940` rc=0; `rev67w3_post.out`: accounts.json restored 863 B `ffc1f1f1f641c2ae…`, top-level 0/0/0 besides it, cache 57 / 12 / 9, snapshots 3,271 / 3,274, bots.json untouched. First verify run threw on `SNAP` because the account page was still loading (`document.body` null; output overwritten by the rerun) — `!document.body` guards added to `SNAP` / `IS_EMPTY`, then the run above passed. Electron's `clickNewSideChat` panel branch was source-only at that point (follow-up #3, never run against the live DOM). Follow-up #4 (2026-12-22, on top of 1812fc9) ran that Electron branch against the live site with a scratch Electron 40.9.3 app (electron.exe from the cached zip unpacked to verify-shell/electron-rt, electron/theater.ts bundled by an external esbuild 0.28.1, userData pointed at a copy of %APPDATA%/muse-desk so the real dir stayed identical at 13,278 files / 627,997,122 B with no electron.exe left over): on muse.ai a 1320x840 window docks the side-chat panel on the left (no hatch-chat-switcher-trigger) and the panel content renders asynchronously, so the old post-trigger 380 ms single compose probe plus 4x150 ms entry poll could click nothing; clickNewSideChat now has isSideChatPanelOpen (SIDE_CHAT_PANEL_VISIBLE_SCRIPT) and clickPanelNewSideChat (2 s deadline, 150 ms steps, clicks hatch-chat-compose or the 新旁聊 entry whichever is clickable first), with the panel-already-open pre-check moved ahead of the trigger lookup. admin@huan1 and dwen(haha) both pass A (trigger path, dtA 622-1360 ms) / B (guard on /thread/new) / C (panel already open, dtC 28-103 ms) / D+E (docked panel, 0 bubbles + composer) in two full runs (rev67w4_run1.out, rev67w4_run3.out); a later run (rev67w4_run4.out) had one transient B failure where the guard read the async header before it rendered (page still /thread/new, 0 bubbles) - the wide-layout header is the role chip, so IS_EMPTY_NEW_SIDE_CHAT_SCRIPT is false there. The static test was rewritten to 16 checks (RESULT ALL PASS 16 passed 0 failed) and CF1-CF4 in rev67w4_cf.py all come back named-fail + restored_identical. Still no repackaged Electron build (the repo has no node_modules). Follow-up #5 (2026-12-22, on top of 6e5317d) brings the Rust shell to the same semantics: `open_new_side_chat` in `theater_cmds.rs` (25,739 -> 28,453 B `3f34fa0bb68a994d...`) drops `SIDE_CHAT_PENDING_MS` / `SIDE_CHAT_MAX_ATTEMPTS` for `SIDE_CHAT_PANEL_WAIT_MS = 2_000` / `SIDE_CHAT_POLL_MS = 150`, loops with a `clicked_trigger` flag (a second `'trigger'` returns false instead of toggling the panel) and a `tokio::time::Instant` deadline (set 2 s after the 450 ms settle; `'pending'` returns false once `now() >= due`, else sleeps 150 ms); the empty-new-side-chat guard stays in front. Running that on muse.ai found a new defect: `/thread/new` briefly shows the participant chip as `haha\n正在预热` (probe3 samples 7-10, a 300 ms sleep before each sample, i.e. ~2.4-3.3 s after navigation; sample 6 ~2.1 s and sample 11 ~3.6 s are null), which tier 2 took as an assistant reply (`pick=1`, 112x98 DIV under a `pointer-events-none` ancestor), so `has_reply` was true and the guard answered false on the page it exists to accept; `HEADER_CHIP_RE` in `electron/theater.ts` (45,303 -> 45,316 B `fd79975db647175c...`) now also lists `正在预热`, `theater_scripts.rs` (28,926 B `3b3cab3ca3f79628...`) was regenerated from it and `p2_parity.rs` (26,244 B `6bdfc8e1c989ee1e...`) asserts both the selector and the exact regex. `cargo test --workspace --offline` 224 passed / 0 failed; `cargo build --release --offline -p musedesk-desktop` 1m 35s (`rev67w5_build.log`) -> exe 8,578,048 B `92b1d21b2cb41769...`; `rev67w5_dist.py` -> `rev67w5_dist.out` (README.txt 4,931 B `32d64fd88f10459e...` with 8,578,048 字节, zip 53,889,489 B `d63a76be406b1ee9...`). CF1-CF5 in `rev67w5_cf.py` all named-fail + restored_identical. Real-shell re-check `rev67w5_verify.mjs` -> `rev67w5_verify.out` ALL PASS (main CDP 63381 / account 59543): chat tab on muse-B extracts 7 -> `theater_new_side_chat` true in 507 ms -> `/thread/new` with the 新旁聊 header, 0 bubbles, composer, panel closed, trigger gone -> a second call on `/thread/new` returns true -> a second `#chat-new` leaves the page on `/thread/new` with no red banner and a fresh syncedAt; screenshot `shots-rev67/real_write_newside_guard_ok.png` 54,073 B; `rev67w5_close.out` `taskkill /PID 104284 /T /F` rc=0; `rev67w5_post.out`: accounts.json restored 863 B `ffc1f1f1f641c2ae...`, top-level 0/0/0, cache 51 / 8 / 8, snapshots 3,280 / 3,280, bots.json untouched. A trigger click that opens the 主聊天 / 旁聊 switcher panel still ends in a 2 s timeout + false in both shells (Rust 2,516 ms that run, output overwritten by a rerun; Electron 2,417 ms in `rev67w4_run2.out`) since neither clicks the 旁聊 tab; the verify script has a branch for it that the archived ALL PASS run did not take. Follow-up #6 (2026-12-22, on top of 4f78646) makes both shells click the 旁聊 tab of that switcher: in `rust/crates/musedesk-runtime/src/theater.rs` (10,511 -> 12,067 B `c08670f6960eb4d3...`) `NEW_SIDE_CHAT_SCRIPT` gains `clickSideTab()` which only fires when both a visible 主聊天/Main chat tab and a visible 旁聊/Side chat tab exist (so a thread literally named 旁聊 is never clicked), marks the element with `dataset.museSideTab = '1'` so it is clicked once across polls, and is called both inside the panel branch (before `return 'pending'`) and document-wide before the trigger lookup; in `electron/theater.ts` (45,316 -> 47,638 B `58a8a50454a52870...`) `SIDE_CHAT_SWITCHER_TAB_SCRIPT` + `getSideChatSwitcherTabCenter` return the 旁聊 tab centre (visibility + elementFromPoint hit test) and `clickPanelNewSideChat` clicks it once per call (`tabClicked`) between the compose/entry checks and the deadline check. `p2_parity.rs` (26,244 -> 27,555 B `ed1fbd2738d83a81...`) asserts the helper, both call sites and their order relative to `return 'pending'` and the trigger selector; `theater_cmds.rs` is unchanged (28,453 B `3f34fa0bb68a994d...`). Fake-DOM tests `verify-shell/rev67w6_rust_script_test.mjs` (12 ALL PASS, incl. the dataset one-click check and a thread named 旁聊) and `verify-shell/rev67w6_electron_tab_test.mjs` (11 ALL PASS) cover both scripts; `rev67w6_cf.py` CF1-CF5 all named-fail + restored_identical. `cargo test --workspace --offline` 224 passed / 0 failed; `cargo build --release --offline -p musedesk-desktop` 1m 38s (`rev67w6_build.log`) -> exe 8,579,072 B `2edc3e1f3c3a0687...`; `rev67w6_dist.py` -> `rev67w6_dist.out` (README.txt 4,931 B `c41b11f3cabf39b1...` with 8,579,072 字节, zip 53,889,978 B `2253064a55e6881d...`). Real-shell check: a local switcher mock (`rev67w6_mock_switcher.py` on 127.0.0.1:8766) driven over CDP by `rev67w6_mock.mjs` -> `rev67w6_mock2.out` ALL PASS (`theater_new_side_chat` true in 779 ms, click log `["trigger","tab","entry"]`; the earlier run on the pre-fix exe 8,578,560 B `6c5fcb93...` failed with `["trigger","tab","tab","entry"]`, which is what the dataset marker fixes); the live run `rev67w6_verify.mjs` -> `rev67w6_verify.out` ALL PASS (main CDP 50492 / account 55828): muse-B chat tab extracts 7 -> `theater_new_side_chat` true in 1,175 ms (the script logs `side-chats list` by default and only probes the tab labels when the call is not true, so this run does not establish which panel form the trigger opened; the switcher branch is evidenced by the mock — whose panel carries `hatch-side-chats-panel-content`, so it takes the Rust panel-branch call, leaving the document-wide call to the fake-DOM tests — and not by the live run) -> `/thread/new` with the 新旁聊 header, 0 bubbles, composer, panel closed, trigger gone -> a second call on `/thread/new` returns true -> a second `#chat-new` leaves the page on `/thread/new` with no red banner and a fresh syncedAt; `rev67w6_close2.out` `taskkill /PID 35076 /T /F` rc=0, `rev67w6_post2.out`: accounts.json restored 863 B `ffc1f1f1f641c2ae...`, top-level 0/0/0, cache 48/11/7, snapshots 3,291/3,295, bots.json untouched. Still open: the Rust poll still returns false early when the panel disappears mid-poll (`'none'`), the Rust shell still has no `isSideChatPanelOpen` pre-check, and the Electron build is still not repacked (no node_modules).

### Next (P7+)

- Real muse.ai accounts `muse-A` (wendy) / `muse-B` (haha) are logged in the shell; the real-site
  `bot_chat` smoke runs on both (Twelfth/Thirteenth passes, `run20_real_bot_chat.mjs`) and the
  contract now parses as `done` on the rendered reply and the Fourteenth-pass guard pins
  pre-send bubbles (muse-A 3 runs + muse-B 2 runs green on build 9); the Fifteenth pass restores
  ```diff fences from the rendered DOM and both accounts produce a non-null `output.diff`
  (`proj-1a28a0d5ff2-0` / `proj-1a28a0f051a-3` on build 10, `proj-1a28a1b8c80-1` /
  `proj-1a28a1bff2a-2` on build 11); the Sixteenth pass also ran both accounts on build 12
  (`proj-1a28c29a0a5-1` / `proj-1a28c29f1d6-2`, build 13: `proj-1a28c366037-1` /
  `proj-1a28c36b633-2`) with the same non-null diff and pinned the live side-chat panel
  behaviour (compose click hides the bubbles; its header chip is no longer read as the reply).
  The Twenty-ninth pass ran `bot_pool` / `merge_judge` / `subgraph` on the live site
  (`run29.muse.out`); the Thirtieth pass ran the real-site cold start (`run30.cold.out`: hibernate -> activate fresh webview, wait true 2687 / 2466 ms) and `chrome-error` reload (`run30b.errreal.out` / `run30b.errreal6.out`: wait true at 7101 / 19271 ms after 4 s / 6 s of blackholed proxy then forward); the Thirty-first pass ran concurrency / cancel (`run31.real31d.out`: different-account pair total 11.5 s, same-account pair gap 11.7 s, cancel at +1.2 s ends `cancelled` with botB not run); still unrun: OS-profile-cleared cold start, a three-way / non-identical `merge_judge` set.
- **Reply guard is element-identity + content hash** (Seventeenth/Eighteenth pass): the pre-send snapshot stamps
  every assistant bubble (`data-muse-seen`) and the extractor tags the element it read
  (`data-muse-pick`), so `reply_is_stale` asks whether that element existed before the send and
  whether its content hash changed since — a verbatim repeat of the previous answer is accepted (build 15: muse-A
  `proj-1a28c512089-1` 11.87 s, muse-B `proj-1a28c523742-4` 7.35 s, both attempt 1; build 16:
  muse-A `proj-1a28c65e027-3` 8.86 s, muse-B probe 8.77 s, and the mock verbatim-repeat proof
  `run22` 4.97 s / 4.99 s on one account with a constant reply; build 17: `run22` 5.01 / 4.96 s,
  muse-A `proj-1a28c9c3282-5` 8.85 s, muse-B `proj-1a28c9ce8d9-8` 13.39 s; build 14 timed out at
  240 s, `proj-1a28c495bc9-1`, evidenced by its event log). Still open: if React remounts
  the message list the stamps go with the old nodes (inferred, not reproduced; the fallback then
  is the old text rule only when the guard probe itself fails), and `open_new_side_chat` still
  has no asserted effect on muse.ai. The Eighteenth pass adds: a snapshot retried once whose
  failure and bubble count show up in the timeout message, a per-bubble content hash so a
  stamped bubble whose text changed reads as fresh (in-place rewrite, fixture-only evidence; any
  text change counts, including copy-button labels or a markdown re-render), and a third equal
  read for turns that saw the streaming flag (4.5 s of silence instead of 3.0 s, +1.5 s
  latency; a streaming window shorter than the 1.5 s poll can still be missed).
  The Nineteenth pass adds: the streaming flag is sampled on a 300 ms tick (the reply is still
  read every 1.5 s), so sub-second streaming windows count — live build 18 windows of 488 ms
  (muse-A) and 253 ms (muse-B) both pushed `need_stable` to 3 (`done - first bid` = 4749 / 4729 ms
  ≈ 3 × `P_eff`, `P_eff` ≈ 1.58 s) — and the content hash covers body text only (text nodes minus buttons,
  `data-copy-exclude`, `.hatch-md-code-header`), with the in-place escape hatch now proven
  end-to-end in the shell against mock `?inplace=1` (`run23`, `proj-1a28cd06a92-7` 5.02 s,
  `out = INPLACE-b`) instead of fixtures only.
  The Twentieth pass adds the B1 net: a snapshot that reports zero bubbles or fails is retaken
  after 300 ms and 500 ms (`REPLY_EMPTY_SNAPSHOT_MS`, helper `snapshot_needs_retry`), and every
  `muse.ai` send gets one post-send stamp pass with the same run token (`stamp_bubbles_once` +
  `absorb_late_bubbles`). What mock `?late=400/700` + `run24_late_bubble.mjs` prove is the
  **pre-send retake**: the late `OLD-LATE` bubble is stamped and the reply still reads
  `LATE-REPLY` (`proj-1a28cec9316-4` 6.10 s / `proj-1a28cece46b-5` 6.69 s on build 20,
  `proj-1a28cfdf4b5-4` 6.33 s / `proj-1a28cfe0e74-5` 6.64 s on build 21). The post-send pass is
  host-gated to muse.ai, so it never runs on mock and was never observed saving a live turn
  either (source assertions only). Still open after build 21: the live switch-then-send run
  (`run25_switch_send.mjs`) reproduced B1 and the retry did not cover it — muse-A warm window
  `proj-1a28cee2bb3-7` timed out at 240 s on attempt 1 with `发送前气泡 0 个；空快照重拍 2 次`
  (first prompt in the thread, no assistant bubble for 240 s; not distinguished from a still
  painting page or a legitimately empty side chat) and muse-B cold window `proj-1a28ced42b5-6`
  failed attempt 1 on the 15 s composer wait; both succeeded on attempt 2. Build 21 live
  `run20` runs: muse-A `proj-1a28cfe5403-6` 141.69 s (attempt 1 composer wait, attempt 2
  `PONG-P89`), muse-B `proj-1a28d009b49-7` 39.70 s, muse-A warm `proj-1a28d014df2-8` 10.67 s
  (both attempt 1). The Twenty-first pass raises the first composer wait to 90 s
  (`FIRST_COMPOSER_TIMEOUT_MS`; cold composer measured at 53.7 s after a failed first navigation)
  and adds a one-shot 30 s stall resend on muse.ai (`REPLY_STALL_RESEND_MS`,
  `REPLY_STALL_MAX_RESENDS`): build 22 cold muse-A `proj-1a28d3c19d5-0` 47.56 s attempt 1,
  cold muse-B `proj-1a28d3ced80-1` 76.29 s (attempt 1 hit the 45 s wait); build 23 cold muse-A
  `proj-1a28d420c2d-0` 72.18 s attempt 1 (`PONG-C23A`) and switch-then-send
  `proj-1a28d434457-1` 10.28 s attempt 1 (`PONG-SW-A`, warm window so the 240 s stall did not
  reproduce). The resend itself has never fired live. The Twenty-second pass splits `resend_ok` /
  `resend_failed` (attempt count feeds `stall_resend_due`, so a failed re-injection also spends the
  shot), names `补拍失败` vs `气泡快照失败` by origin, and pins the resend block to the `other` arm;
  build 25: mock `run21` / `run24 late=700` green, live muse-A `proj-1a28d5ae4ca-2` 11.74 s `PONG-C25A`.
  The Twenty-third pass renames the helper parameter to `attempts`, drops the dead `stall_at` reset
  (`let stall_at`, no warning), keeps both snapshot errors on double failure, adds an upper-bound
  position check (the trivially-true arm-order assertion stays) and replaces the global negative
  assertion with positive block checks;
  build 26: mock `run21` / `run24 late=700` green, live muse-A `proj-1a28d6775ee-2` 12.74 s `PONG-C26A`.
  The Twenty-fourth pass drops the trivially-true `i_ok_arm < i_other` term, truncates the resend
  block assertion before the comment, and swaps the whole-file `stall_at = ` count for a local
  `resend_block` check (must hold `resend_failed += 1;`, must not hold `stall_at = `); build 27:
  mock `run21` (6195 ms) / `run24 late=700` (7149 ms) green, live muse-A `proj-1a28d74f1ea-2`
  12.74 s `PONG-C27A`, build timings recorded in `verify-shell/builds.log`.
  The Twenty-fifth pass drops the redundant `i_other < i_stall` check and turns the `stall_at`
  guard into a comment-stripped, whitespace-insensitive scan from the declaration to the timeout
  branch (`stall_at=x` / multi-space / `Ok(true)`-arm assignments all fail, full-line comments do
  not); build 28: mock `run21` (6211 ms) / `run24 late=700` (7050 ms) green, live muse-A
  `proj-1a28d866967-2` 31.69 s `PONG-C28A`. The Twenty-sixth pass adds a debug-only
  `MUSEDESK_TEST_MUSE_HOSTS` override in `site.rs` and mock `?noreply=1` / `?noreply=first` so the
  resend is now exercised live on the mock: build 29 (`MUSEDESK_TEST_MUSE_HOSTS=127.0.0.1:8799`)
  `run26` `first` 38.73 s (two sends 31.22 s apart, `NOREPLY-REPLY`, attempt 1), `timeout`
  483.36 s (four sends, bot failed attempt 2 with `；停滞补发 1 次`), `negative` (8798) one send no
  resend; live muse-A `proj-1a28dab9dc4-9` 21.01 s `PONG-C29A`. The Twenty-seventh pass adds the
  resend tail (`REPLY_RESEND_TAIL_MS = 30 s`, `resend_tail_done`): a resent turn holds its settled
  answer and watches one more stall window for the other send's fresh bubble (different element id,
  `need_stable` equal polls), then returns the settled answer, so the late bubble is already in the
  DOM when the next turn snapshots. Mock `?latefirst=<ms>` + `run27_resend_tail.mjs` (two projects on
  one account): build 30 `latefirst=40000` turn 1 45.52 s `SECOND-FAST#2` / turn 2 5.63 s
  `SECOND-FAST#3` (gaps 31201 / 13450), rerun 45.55 s / 5.64 s; the no-tail rebuild of the same
  script gives turn 2 `FIRST-LATE#1` (37.91 s, gap 5796 ms); `latefirst=36000` settled on the late
  reply in 71.68 s; `run26 first` 69.52 s (bound now [55 s, 90 s]). Still unrun on the real site:
  the resend itself. The Twenty-eighth pass makes `wait_for_composer` reload a `chrome-error` page once per error document (probe `ERROR_PAGE_ORIGIN_SCRIPT` returning `performance.timeOrigin`, 5 s gap + 40 s stuck fallback, `NO_RELOAD_URL` for side-chat waits); `run28` holds the error page inside Chromium's 30 s quiet window before the mock comes up: build 32 phase A true in 267 ms / phase B 6651 ms `[ERRREL] echo:` / phase C false 6080 ms / phase D slow host 8 s true 8327 ms; the no-reload rebuild fails phase A (false 20067 ms) and phase B (18431 ms). Chromium's own error page retries with backoff (quiet gaps up to 30 s), which is why the control needs the quiet window to tell the two apart.

- **Streaming / late-render windows on the live site** (Fifteenth pass observations, inferred,
  not fixed): after switching accounts the first send was answered with the previous bubble
  `PONG-B89` because the page had not rendered its bubbles when `before_bubbles` was
  snapshotted (guard can only pin bubbles that already exist); and a streaming code block that
  paused for 2 poll ticks (2 × 1.5 s) right after its `diff` header was accepted with the
  truncated text `…files: a.txt\ndiff`, leaving `output.diff = None` while
  `output.status = done`. Build 11 now leaves a streaming body unfenced, so that second case
  yields no diff instead of a truncated one, but the reply is still accepted as soon as its text
  is stable twice. Builds 12/13 add the streaming gate (`reply_is_streaming`: while
  `data-hatch-markdown-streaming="true"` or `aria-busy="true"` is visible the poll resets and
  drops the candidate), which removes the whole flagged part of the stream, and Tier 2 skips
  the side-chat header chip (`wendy` / `wendy\n空闲中`) or short single-line text **under a
  `pointer-events-none` ancestor**, so baseline/current are no longer chrome text and a real
  short reply outside the overlay is still taken. A wait for a stable bubble count / an
  unclosed-fence check / longer `REPLY_STABLE_POLLS` would still close the ~316 ms tail after
  the flag clears. Build 15 keeps the two-equal-poll rule and now also requires the same
  `data-muse-bid` element across the two polls, but `withFences` still cannot know the body is
  done.
- **Rendered-diff fences restored** (Fifteenth pass): `electron/theater.ts` `withFences`
  rebuilds a ```lang fence per `<pre>` from `code.textContent` and the code-block header, so
  `parse_diff` sees a fence again on the live site (`output.diff` non-null on muse-A and
  muse-B). What is still open is the streaming case above, not the fence itself.
- `bot_pool` parallel dispatch: currently sequential per worker (focus + reply-DOM contention);
  a real parallel mode needs per-account headless webviews (or a worker pool) — and note the shell
  now serialises webview turns **per account** (`account_turn_lock`, P8.5), so parallel workers
  would have to sit on distinct accounts.
- `subgraph` port passthrough (`in` of the parent node → child input node) and shared budget;
  `loop_map` iteration over a sub-graph per item; a real cron scheduler for `trigger_schedule`.
- `merge_vote` groups by normalised text only (case / width / whitespace / punctuation); no
  semantic similarity or embedding clustering. Merge candidates are still stored whole in
  state/cache.
- Cancel has no checkpoint *inside* a node: a `bot_chat` (or a `run_judge`) reply wait — up to
  `REPLY_TIMEOUT_MS = 240s` on the webview path — runs to completion, and a `subgraph` child runs
  to completion before the parent stops. Cancel takes effect before the next dispatch and between
  `bot_pool` workers; those nodes are then marked `Cancelled` with their partial work dropped.
- `state.json` has no file lock: steps are exclusive per project inside the desktop process
  (`RunningGuard::try_enter`), but `pause / resume / human_decision` arriving during a blocking
  step are refused with `STEP_BUSY` instead of being queued (there is no `pause.flag` like
  `cancel.flag`), and `atomic_write` still uses a fixed `<name>.tmp<pid>` temp name, so concurrent
  same-pid writers could in theory collide on `rename`. `cache.json` / `events.jsonl` are
  unbounded, and there is no retry backoff.
- Real-shell coverage is mostly a local mock page (`verify-shell/mock_muse.py`); the live muse.ai
  DOM has only been touched by the Twelfth pass `bot_chat` smoke (composer wait, send, reply
  extraction from `hatch-agent-bubble-bg`): `open_new_side_chat`'s effect, reply selectors beyond
  that path and scrolling are still covered only by the runtime script tests.
  Still not run in a real shell window: the focus switch on
  the real site; the `MAX_SUBGRAPH_DEPTH` rejection branch. `merge_judge` edges (unparseable /
  single candidate / disabled judge / unknown `judgeBotId` / 11 candidates, scenario E included)
  were run in the eighth pass; the multi-sink `subgraph` in the seventh (Skipped-branch `null`
  aggregate and parent → child → grandchild nesting in the ninth); three accounts at once in the
  tenth; the 驳回 button in
  the sixth (CDP Page domain, `window.prompt` filled and dismissed); the other JS dialogs in `app.js`
  (5 `alert(`, 5 `window.confirm(`) were not driven in the shell — the CDP dialog handler would
  auto-accept them.
  The webview reply baseline compares **text**, not bubble count (`bot_cmds.rs:314 / :325`): when the
  new reply is byte-identical to the previous assistant bubble the turn never settles and fails after
  `REPLY_TIMEOUT_MS` (240s) — seen in the eighth pass, worked around on the mock side with `{seq}`.
  Two-account concurrency was measured in the fifth pass (different accounts run in
  parallel; same-account turns serialise); three accounts at once in the tenth (`run18`).
  One blocking step uses a single `now_ms()` for every timestamp it writes (`events.ts`,
  `startedAt` / `finishedAt` / `completedAt` all equal the step start), so the event log cannot
  measure per-node wall time.
- Video M4 follow-ups (P8.36): `video_generate` now runs end to end on the real site (rev56), but
  `video_compose` still needs a machine with ffmpeg on PATH; the 12.8 MB real artifact is over
  `MAX_MEDIA_BYTES = 8 MB`, so the `<video>` preview only `alert`s (no asset protocol yet); a full
  page reload between submit and poll loses the bubble baseline.
- Shell environment (resolved in P8.37, not an app bug): the `HRESULT 0x80080005` on every new
  account webview is the sandbox's injected `tsbx.dll` losing its per-tool-call session; the window
  built at startup works only because that call was still alive. Keep the launching call alive
  (`run_in_background`), see the launch note above. No retry added to `ensure_account_window`: the
  failure is deterministic (57ms) for the life of that process.
- `musedesk-app`: tray, global shortcuts, updater, PIN lock, settings window.
- `musedesk-store`: WebDAV HTTP transport + bundle merge, SQLite FTS5.
- `musedesk-cli`: headless graph runner for CI.
- Release packaging (explicitly deferred).
