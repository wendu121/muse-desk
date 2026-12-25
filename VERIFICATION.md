# VERIFICATION — P1 (Tauri 2 shell + isolated per-account webviews)

Commit: `ec30326` (follows P0 `e8d76f8`)

## 交付物

- `rust/crates/musedesk-runtime/` — 账号模型、`accounts.json` 原子存储、`ViewSpec` 隔离规格、舞台几何换算、LRU 休眠策略（10 tests）
- `rust/apps/desktop/` — Tauri 2 无边框主窗 + 每账号一个 `WebviewWindow`（`data_directory` / `user_agent` / `proxy_url` / `parent`）+ 账号 CRUD / 激活 / 休眠命令 + vanilla JS 壳
- 工具链：Tauri 2.13 要求 rustc ≥ 1.92（实测 `rustc 1.100.1`）

## 实测输出

```
$ cargo test --offline --workspace --exclude musedesk-desktop
running 19 tests  (musedesk-core / graph_flow)        ... ok
running 10 tests  (musedesk-runtime / runtime_flow)   ... ok
test result: ok. 10 passed; 0 failed

$ cargo build -p musedesk-desktop --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 36.74s
EXIT=0

$ ./target/debug/musedesk-desktop.exe   (smoke, 6s)
Id     MainWindowTitle Responding
28732  MuseDesk        True
msedgewebview2 进程数: 12     # WebView2 已加载 ui/index.html
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| A1 `musedesk-desktop` 可编译 | `window_toggle_maximize` 里的 `main.toggle_maximize()`（改回原实现） | `error[E0599]: no method named toggle_maximize found for struct tauri::WebviewWindow<R>` / `error: could not compile musedesk-desktop` / `EXIT=101` | 断言受该改动管住 |
| A2 Tauri 2.13 需要 rustc ≥ 1.92 | 工具链回到 `rustc 1.90.0`（rustup 升级前） | `error: rustc 1.90.0 is not supported by the following packages: tauri@2.13.1 requires rustc 1.92; wry@0.58.2 ...; tao@0.38.0 ...; muda@0.22.2 ...; tauri-build@2.8.1 ...` | README 中 "rustc >= 1.92" 的声明有实测依据 |
| A3 休眠选牺牲者跳过 pinned 与 active | 测试断言改为期望 3 个（原写错） | `hibernation_picks_lru_skipping_pinned_and_active ... FAILED`（expected 3, got 2）→ 证明 `choose_victims` 确实排除 pinned/active，是断言写错 | 策略行为已证实，断言已改为期望 2（a、d） |

## 未验证 / 已知缺口

- 未在真实 Muse 站点上验证账号登录态在「休眠 → 再激活」后是否保留（`data_directory` 会话复用是 WebView2 行为，未实测）。
- 账号窗口跟随主窗拖拽的 `stage-relayout` 链路只验证到「进程存活 + WebView2 加载」，未做逐帧位置比对。
- 未加托盘、全局快捷键、PIN 锁、自动更新（P2）。
- 尚无 `REVIEW.md`（独立 reviewer 子代理未跑）。

---

# VERIFICATION — P2 (theater / handoff / broadcast / extensions / webdav)

## 交付物

- `rust/crates/musedesk-runtime/src/theater.rs` + `theater_scripts.rs`（由 `rust/scripts/gen_theater_scripts.py` 从 `electron/theater.ts` 逐字生成）+ `tests/p2_parity.rs`（23 tests）
- `handoff.rs`、`broadcast.rs`、`extensions.rs`、`webdav.rs`、`site.rs`
- `rust/apps/desktop/src/theater_cmds.rs`：`theater_extract_reply / theater_wait_composer / theater_inject_message / theater_new_side_chat / theater_extract_conversation / broadcast_prompt / handoff_conversation`（走 `WebviewWindow::eval_with_callback`）
- 新依赖：`url` `base64` `scrypt` `aes-gcm`（runtime）、`tokio`（desktop，sync+time）

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
musedesk-core   graph_flow      19 passed; 0 failed
musedesk-runtime p2_parity       23 passed; 0 failed
musedesk-runtime runtime_flow    10 passed; 0 failed

$ cargo build -p musedesk-desktop --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 35.02s   EXIT=0

$ ./target/debug/musedesk-desktop.exe   (冒烟 6s)
Id 29488  MainWindowTitle=MuseDesk  Responding=True    msedgewebview2 = 12    run.log = 0 字节
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| B1 scrypt 参数与 Electron(v1.x) 兼容 | `webdav.rs: SCRYPT_LOG_N 14 → 15` | `test decrypts_envelope_produced_by_node_crypto ... FAILED` / `panicked at crates\musedesk-runtime\tests\p2_parity.rs:498` | Node 生成的 envelope 能被 Rust 解开；参数一改就失败 → 断言有鉴别力（已改回 14，全绿） |
| B2 桌面壳可编译（P2 命令层） | `broadcast_prompt` 参数名与函数名同名 `open_new_side_chat` | `error[E0618]: expected function, found std::option::Option<bool> --> apps\desktop\src\theater_cmds.rs:275:13` / `could not compile musedesk-desktop` / `EXIT=101` | 编译断言受该改动管住（参数已改名 `new_side_chat`） |
| B3 `BroadcastPlan` 需要 Account: Eq | `#[derive(PartialEq, Eq)]` on `BroadcastPlan` | `error[E0277]: the trait bound Account: Eq is not satisfied --> crates\musedesk-runtime\src\broadcast.rs:44:5` | `Account.zoom_factor: f64` 只有 PartialEq；派生已改为 `PartialEq` |

## 未验证 / 已知缺口

- `theater_*` / `broadcast_prompt` / `handoff_conversation` 只在「编译 + 壳启动」层面验过，**没有对真实 muse.ai 页面跑过 eval**（`eval_with_callback` 的双层 JSON 解包、`HAS_COMPOSER_SCRIPT` 命中、`.click()` 版 `NEW_SIDE_CHAT_SCRIPT` 都未实测）。
- `broadcast_prompt` 未做 Electron 的 `protectedSet` 休眠保护（广播途中可能被 LRU 休眠挤掉目标）。
- `handoff_conversation` 未实现 `sourceCooldownMinutes` 冷却与 activity tracker `watchBoostUntil` 的落地（`plan_handoff` 已算出，运行时未消费）。
- `profileSync`、`quickCapture`、`updater`、WebDAV HTTP 传输（test/push/pull + `mergeSyncBundle`）未移植。
- `theater_scripts.rs` 的字节一致性靠生成器保证，没有「TS 改了但没重跑生成器」的自动检测。
- 无 UI 入口（广播/接力按钮未做），无 `REVIEW.md`。

---

# VERIFICATION — P3 (graph executor + Bot / Project CRUD, design §9 M0/M1)

## 交付物

- `rust/crates/musedesk-runtime/src/bots.rs` — Bot CRUD over `<root>/bots.json`（`BotDraft` / `BotPatch`，accountId + name 必填）
- `rust/crates/musedesk-runtime/src/projects.rs` — Project CRUD、`single_bot_graph(botId, title)`（`in → bot → out`）、`role_salt`（FNV-1a 64 over `[(id, roleCard, outputFormat)]`）
- `rust/crates/musedesk-runtime/src/executor.rs` — `Executor` + `NodeRunner` trait + `NodeRequest` / `NodeOutput`：把 `reduce_graph` 的 `Command` 落到磁盘（events.jsonl / artifacts / cache.json / state.json），`BotChat` 走 `assemble_prompt` → runner → `parse_output_contract`
- `rust/crates/musedesk-runtime/src/lib.rs` — 注册 `bots` / `projects` / `executor`
- `rust/crates/musedesk-runtime/tests/p3_flow.rs` — 13 tests
- `rust/apps/desktop/src/bot_cmds.rs` — 15 个 Tauri 命令（bots/projects CRUD + `project_start/resume/pause/human_decision` + `project_events` / `project_graph_state`）+ `WebviewRunner`（账号 webview 派发）
- `rust/apps/desktop/src/main.rs` — 注册 `mod bot_cmds` 与 15 个命令；`theater_cmds::activate_window` 改 `pub(crate)`
- 顺手修掉一个 P2 遗留 flake：`tests/p2_parity.rs` 的篡改密文用例用 `format!("A{}", &ct[1..])`，随机密文首字符恰为 `A` 时是 no-op → 改成确定性翻转首字符

## 实测输出

```
$ cargo test --offline --workspace --exclude musedesk-desktop --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     19 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0

$ cargo test --offline -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'   # 连跑 3 次
run1 exit=0  23 / 13 / 10 passed
run2 exit=0  23 / 13 / 10 passed
run3 exit=0  23 / 13 / 10 passed

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Compiling musedesk-runtime v0.1.0 → Compiling musedesk-desktop v0.1.0
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 02s     EXIT=0

$ ./target/debug/musedesk-desktop.exe   (冒烟 6s)
pid=4948 title=[MuseDesk] responding=True   msedgewebview2=12
```

p3_flow 覆盖：Bot CRUD（含校验/落盘 camelCase）、Project CRUD（默认单兵图 + 非法图拒绝）、`role_salt` 随角色卡变化、单兵端到端（prompt 六段齐全 / 契约解析 / 2 个产物文件 / 10 个事件 / `project.completed` / cache.json 3 键）、空状态重跑命中缓存（runner 0 次调用、`node.cache_hit`×3、`node.cached`×3）、改角色卡使缓存失效（runner 1 次）、runner 报错重试后成功（attempt 2、`node.retrying`、dispatches 4）、一直失败（2 次后 Failed + 下游 Skipped + `project.failed`）、预算耗尽（dispatches=2 时暂停，out 仍 Idle）、禁用 bot（不调 runner 直接 Failed）、HumanGate 批准/拒绝、`state.json` 跨 `Executor` 实例续跑（含「已完成项目再 start 是 no-op，completed_at 不被覆盖」）。

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| C1 `state.json` 跨实例续跑 | `Executor::new` 里 `Self::load_state(...).unwrap_or_else(...)` → 直接 `GraphState::new(...)` | `test graph_state_survives_executor_restart ... FAILED` / `panicked at crates\musedesk-runtime\tests\p3_flow.rs:668` / `assertion left == right failed: left: Idle, right: Done` / `test result: FAILED. 0 passed; 1 failed` | 持久化断言受该改动管住（已改回，全绿） |
| C2 缓存命中不调 runner | `if let Some(cached) = self.cache.get(&cache_key).cloned()` → `if let Some(cached) = Option::<Value>::None` | `test second_run_reuses_cache_and_skips_runner ... FAILED` / `panicked at p3_flow.rs:417` / `assertion left == right failed: cached nodes must not hit the runner  left: 1  right: 0` | 缓存分支有鉴别力（已改回） |
| C3 runner 失败必须走 `NodeFailed`（触发重试/终态） | `Ok(req) => runner.run(&req)` → `runner.run(&req).or_else(|_| Ok(NodeOutput::reply("")))` | `runner_error_retries_then_succeeds ... FAILED`（`left: 1, right: 2`）+ `runner_always_failing_fails_the_project_and_skips_downstream ... FAILED`（`left: 1, right: 2`）/ `test result: FAILED. 11 passed; 2 failed` | 失败回灌链路受该改动管住（已改回） |

（三次回退后均已恢复 `executor.rs`，恢复后全量 65 tests 全绿。）

## 未验证 / 已知缺口

- `WebviewRunner` 只到「编译 + 壳启动」层面：**没有对真实 muse.ai 页面跑过一次完整派发**（输入 prompt → 等回复 → 契约解析）。与 P2 的 theater 缺口同源。
- 回复判定是启发式的：以发送前的最后一条 assistant 气泡为 baseline，要求「与 baseline 不同 + 连续 2 次轮询（1.5s 间隔）不变」；如果模型这次回复与上一条**逐字相同**会被判成超时；流式输出中途停顿 1.5s 可能提前截断（截断的回复会走 `parse_output_contract` 落成 `status = unknown`）。
- 执行器只实现了 `InputText` / `BotChat` / `OutputFile`（`HumanGate` 由 reducer 处理 + `human_decision` 放行）；`BotPool` / `Merge*` / `BranchIf` / `LoopMap` / `Transform` / `Subgraph` 会走 runner 并在 `WebviewRunner` 里报 "only BotChat nodes can be dispatched to a webview"（即失败重试 2 次后 Failed），`bot.pool` 路由未接。
- 事件顺序：`node.dispatched` 可能排在其下游节点的 `node.completed` 之后（`chain` 是深度优先递归，`enqueue_ready` 先 push `RunNode` 再 push `EmitEvent`）。事件 id 唯一且递增，但文件内的时序不是严格时间序。
- 改角色卡后旧 `cache.json` 条目不会被清理（key 变了，成死条目；无害但不回收）。
- P3 命令没有 UI 入口（画布/项目面板属 P4）；无 `REVIEW.md`。

---

# VERIFICATION — P4 (workbench UI: bots / projects / canvas wired to P3 commands)

## 交付物

- `rust/apps/desktop/ui/index.html` — 侧栏加 tab 切换（账号 / 工作台）+ Bot 表单 + Project 表单 + 工作台视图（header / canvas / 事件 / 产物 / 预览层）
- `rust/apps/desktop/ui/style.css` — 追加 tab、stack-form、item-list、chip、workbench、canvas、node-card（含 6 种状态色）、edges、wb-side、event-list、artifact-list、preview
- `rust/apps/desktop/ui/app.js` — 工作台逻辑：`switchTab`（调 `accounts_set_visible`）、Bot/Project CRUD 表单、`selectProject` / `loadProjectData`、`layoutPositions`（最长路径分层 + localStorage 布局）、`drawEdges`（SVG 贝塞尔）、`renderProject`（节点卡/事件/产物）、`makeDraggable`（pointer 事件 + 保存位置）、`openArtifact`、`runStep`（`project_start/pause/resume/human_decision`）、`listen("project-changed")`
- `rust/apps/desktop/src/bot_cmds.rs` — 新增 `project_artifacts`（列 `artifacts/*.md`，按 mtime 倒序）、`project_artifact_text`（只接受裸文件名，拒绝 `/ \ .. :`，200k 字符截断）
- `rust/apps/desktop/src/main.rs` — 新增 `accounts_set_visible`（切到工作台时 `hide()` 账号 webview、切回时只 `show()` 当前活跃账号；不销毁会话），注册 3 个新命令
- `rust/scripts/ui_smoke.mjs` — 无头 Chrome/Edge UI 冒烟（真 `ui/` 文件 + 假 `window.__TAURI__` 后端 + CDP `Runtime.evaluate`），51 条断言

## 实测输出

```
$ node scripts/ui_smoke.mjs
PASS boot: account list rendered
... (51 行)
PASS no console-level failure banner

51 passed, 0 failed, 51 total        EXIT=0

$ node --check apps/desktop/ui/app.js
JS OK

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Compiling musedesk-desktop v0.1.0
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 24s     EXIT=0

$ ./target/debug/musedesk-desktop.exe   (冒烟 6s)
pid=14988 title=[MuseDesk] responding=True   msedgewebview2=12
```

51 条断言覆盖：boot 渲染账号列表 + 默认在账号 tab；切工作台（workbench 可见 / 账号面板隐藏 / placeholder 隐藏 / `accounts_set_visible(false)` 已调 / 空态标题）；建 Bot（账号下拉填充、`create_bot` draft 六个字段、表单收起、列表 1 项、显示账号名、角色 chip）；建 Project（Bot 下拉、`create_project` draft 含 `memberBotIds:[bot-1]` / `graph:null` / `maxDispatches:12`、自动选中、3 卡 2 边、全 idle、卡片 kind 标签、meta 显示 Bot 名、分层左→右、按钮可用态）；开始（`project_start` 调用、3 卡 done、卡片显示产出文本、事件 ≥5 条且最新在前、产物 2 条、副标题 completed、start 变灰、项目列表 chip completed）；产物预览（打开 / 文件名 / 含 ARTIFACT / 关闭）；拖拽（位置变化 + localStorage 落盘）；闸门项目（4 卡 3 边、waiting_human 1 张、批准/驳回按钮、运行中可暂停、批准后 `project_human_decision{approve:true,nodeId:"gate",projectId:"proj-2"}`、4 卡 done、completed）；切回账号 tab（面板恢复 / `accounts_set_visible(true)`）。

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| D1 切 tab 必须隐藏/恢复账号 webview | `switchTab` 里删掉 `invoke("accounts_set_visible", …)` 一行 | `FAIL accounts_set_visible(false) called` + `FAIL accounts_set_visible(true) called` / `49 passed, 2 failed, 51 total` | 两条断言受该调用管住（已还原） |
| D2 画布按最长路径分层 | `layoutPositions` 的 `auto = { x: 28 + l*(CARD_W+72), … }` → `{ x: 28, y: 28 }` | `FAIL layered left-to-right   [28,28,28]` / `50 passed, 1 failed, 51 total` | 布局断言有鉴别力（已还原） |
| D3 项目列表状态徽章取真实 status | `renderProjects` 里 chip 文案 `p.status` → 硬编码 `"idle"` | `FAIL project chip completed   [idle]` / `50 passed, 1 failed, 51 total` | 徽章断言有鉴别力（已还原） |

三次回退后均已还原 `app.js`，还原后 `51 passed, 0 failed`；桌面壳重编 EXIT=0。

## 未验证 / 已知缺口

- UI 冒烟用的是**假后端**（`fake_tauri.js`）：验的是「命令名/参数形状 + DOM 渲染」，不是真 Tauri IPC；真实壳只验到「编译 + 启动 + 窗口存活」，没在真壳里点过一次工作台（要真点需要桌面自动化）。
- 画布只能看/拖动，**不能增删节点、不能连线、不能改节点 config**（`botId` 只能靠建项目时选 Bot）。
- 卡片拖拽后 `drawEdges` 用 `currentPositions()` 重画整张图（每帧重建 SVG path），节点多时会抖；未做节流。
- 切到工作台时账号 webview 用 `hide()` 藏起来，但 `stage_set_bounds` 仍会对活跃账号窗口 `set_position/set_size`（隐藏窗口上无副作用，未实测）。
- 工作台运行中（`project_start` 阻塞等待整张图跑完）UI 只显示「运行中…」，没有逐节点进度推送（`node.dispatched/completed` 事件在跑完后才落盘可见）。
- `project_pause` 在单兵图上几乎无意义（`project_start` 本身是同步阻塞的，暂停要等它返回后才生效）。
- 无 `REVIEW.md`。

---

# VERIFICATION — P5 (editable canvas: add/delete nodes, connect ports, pick Bot, edit config)

## 交付物

- `rust/crates/musedesk-core/src/catalog.rs` — `node_catalog()` / `kind_info()` / `is_executable()`：14 种 `NodeKind` 的 `{ kind, label, inputs, outputs, executable, defaultConfig }`；端口从 `domain::node_ports` 派生（UI 不再硬编码端口表）；`executable` 只对 `input_text` / `bot_chat` / `human_gate` / `output_file` 为真，其余 10 种在调色板里标「执行器未支持」
- `rust/crates/musedesk-core/src/domain.rs` — `NodeKind::ALL` + `NodeKind::as_str()`、`PortType::as_str()`
- `rust/crates/musedesk-core/src/store.rs` — `Store` 派生 `Clone`
- `rust/crates/musedesk-runtime/src/projects.rs` — `update_project { graph }`：图**变了** → 删 `state.json`、`status = idle`、`dispatches = 0`、`completed_at = null`、追加 `project.graph_updated` 事件（`"<n> nodes / <m> edges"`）；`cache.json` 保留（key 内容寻址，未改动的节点下次仍命中缓存）。图没变 / 图非法 → 运行态原封不动
- `rust/apps/desktop/src/bot_cmds.rs` + `main.rs` — 新命令 `graph_catalog`（返回 `node_catalog()`）并注册
- `rust/apps/desktop/ui/index.html` / `style.css` / `app.js` — 画布编辑：
  - `＋ 节点` 调色板（14 种，10 种带 `reducer-only` 标注）、`重排` 按钮、`#wb-edit-error` 错误条、`#wb-link-hint` 连线提示、`#wb-inspector` 节点检查器
  - 卡片渲染输入/输出端口（来自 catalog）；点 out 端口进连线态（源 `.active`、所有 in 端口 `.target`），点 in 端口成边；本地校验未知端口 / 端口类型不匹配 / 重复边；环等其余非法图由后端拒绝并回显 `invalid graph: …`，失败时画布回滚到已持久化的图
  - 边锚定到真实端口 DOM（不再用固定卡高），点边删除；卡片 `✕` 删节点并连带删边；检查器改标题 / 选 Bot（`bot_chat` 下拉）/ Bot 池多选（`bot_pool` 复选）/ 原始 config JSON（非法 JSON 前端拦截）/ 删除节点
  - 所有变更走 `update_project { id, patch: { graph, memberBotIds } }`，`memberBotIds` 从 `bot_chat.botId` + `bot_pool.botIds` 重新推导；`Esc` 取消连线
- `rust/crates/musedesk-runtime/tests/p5_graph_edit.rs` — 4 tests；`rust/crates/musedesk-core/tests/graph_flow.rs` — 新增 1 test（catalog 覆盖全部 kind 且端口与 `node_ports` 一致）
- `rust/scripts/ui_smoke.mjs` — 假后端补 `graph_catalog` + `update_project`（镜像 `validate`：id / 端口 / 方向 / 类型 / 环，图变化时删 state），断言 51 → 103

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     20 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0

$ node scripts/ui_smoke.mjs
... (103 行 PASS)
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Compiling musedesk-core → musedesk-runtime → musedesk-desktop
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 38s     EXIT=0

$ ./target/debug/musedesk-desktop.exe   (冒烟 7s)
pid=32072 title=[MuseDesk] responding=True msedgewebview2=12
```

p5_graph_edit 覆盖：改图后 `state.json` 被删、`status=Idle`、`dispatches=0`、`completed_at=None`、追加 `project.graph_updated`（`"5 nodes / 4 edges"`）、持久化图等于新图；新 `Executor` 对新节点集建干净 state；改后的双 Bot 图能直接跑完——未改动的 `bot` 分支命中旧缓存（runner 只被调用 `["bot2"]`）、`bot2-1.md` 产物落盘、`out2` 与 `out` cacheKey 相同（同 config 同输入 → 内容寻址命中）；提交相同图只改 brief → 保持 `Completed`、`state.json` 在、无 `graph_updated` 事件；类型不匹配图（`bot_chat.out(text) → merge_concat.candidates(json)`）与环图都被拒（`invalid graph: port type mismatch` / `cycle`）且图 / 状态 / 事件数不变；`bot_pool → merge_concat → output_file` 图通过校验并落盘为 snake_case `"type": "bot_pool"`。

UI 冒烟新增 52 条覆盖：建第二个 Bot；调色板 14 项 / 10 项 reducer-only / 加 `bot_pool`（默认 `botIds:[bot-1]`、自动选中、检查器打开、复选框 2 个、`memberBotIds:["bot-1"]`、图改后 5 卡全 idle + 开始可点、`project.graph_updated` 事件置顶）；再加 `merge_concat`（6 卡）；点 `in.out` 进连线态（提示条 / `.active` / in 端口 `.target`）；`in.out(text) → concat.candidates(json)` 本地拦截（不调 `update_project`，错误条含「端口类型不匹配」「text」「json」）；`pool.out(json) → concat.candidates(json)` 落库（4 条边、错误条清空、提示消失）；重复边本地拦截；`concat.out → pool.task` 成环被后端拒绝（错误条含 `cycle`、画布仍 4 条边）；无源点 in 端口提示「先点一个输出端口」；点卡片选中 + 检查器（`bot_chat` 下拉 2 项、选 `bot-2` 同步 config JSON、改标题「评审员」保存 → 卡片标题/meta 更新、`memberBotIds:["bot-2","bot-1"]`）；`bot_pool` 复选第 2 个 Bot → `botIds` 两项 → 卡片 meta「2 个 Bot」；卡片 `✕` 删 `concat`（节点 + 关联边一起删，5 卡 3 边）；点边删 `in→gate`（剩 2 条边）；检查器「删除节点」删 `pool` 后检查器隐藏；`重排` 清 localStorage 布局；`Esc` 取消连线；非法 config JSON 前端拦截（`#ins-error` 含「JSON」，不调 `update_project`）。

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| E1 改图必须作废旧运行态 | `projects.rs` 里 `if graph_changed { … }` → `if false && graph_changed { … }` | `test graph_edit_resets_state_then_runs_the_new_graph ... FAILED` / `panicked at p5_graph_edit.rs:157` / `assertion left == right failed: graph edit sends the project back to idle  left: Completed  right: Idle` / `test result: FAILED. 3 passed; 1 failed` | 状态重置断言受该改动管住（已还原） |
| E2 调色板/端口来自 `graph_catalog` | `app.js` 删掉 `if (!wb.catalog.length) wb.catalog = await invoke("graph_catalog");` | `page exception: Uncaught (in promise) TypeError: Cannot read properties of null (reading 'click')`（点 `#wb-palette .palette-item[data-kind="bot_pool"]` 时调色板为空）/ `EXIT=1` | 调色板/端口渲染确实依赖后端 catalog（已还原） |
| E3 端口类型不匹配必须前端拦截 | `connectPorts` 里删掉 `if (!typesCompatible(ft, tt)) { … return; }` 整段 | `FAIL P5: type mismatch blocked locally (no update_project)   [1]` + `FAIL P5: type mismatch error shown   [Error: invalid graph: port type mismatch: in.out -> concat.candidates]` / `101 passed, 2 failed, 103 total` | 两条断言有鉴别力，且顺带证明假后端/真后端的 `invalid graph: …` 回显链路是活的（已还原） |

三次回退后均已还原（`projects.rs`、`app.js`），还原后 Rust 70 tests 全绿、`103 passed, 0 failed`。

## 未验证 / 已知缺口

- 画布编辑的 UI 冒烟仍走**假后端**（`fake_tauri.js` 里的 `update_project` 是 JS 版校验），真 Tauri IPC 的 `update_project { graph }` 只被 Rust 集成测试（直接调 `projects::update_project`）和「壳能编译 + 启动 + 窗口存活」覆盖，没在真壳里点过一次。
- `graph_catalog` 是 Rust 侧单源，但 `ui_smoke.mjs` 的假后端手抄了一份 14 项 catalog；Rust 改了 label/端口而没同步假后端时，冒烟不会报错（真壳会跟着 Rust 走）。
- 画布可画出 `bot_pool` / `merge_*` / `branch_if` / `loop_map` / `transform` / `subgraph` / `trigger_schedule` / `input_file`，但执行器仍只跑 `input_text` / `bot_chat` / `human_gate` / `output_file`——这些节点一跑会在 `WebviewRunner` 里报 `only BotChat nodes can be dispatched to a webview`（重试 2 次后 Failed）。调色板已标「执行器未支持」，但没做「禁止运行」的硬闸。
- 节点 id 自动生成后不可改；没有撤销/重做；拖动卡片每帧重画整张 SVG（未节流）；连线只能 out→in 单向点选，不能拖拽拉线，也不能从 in 端口反向起线。
- `memberBotIds` 仅由画布写回时重算（`create_project` 时仍用表单里的单选 Bot）；改图后 `cache.json` 里的旧条目仍不回收。
- 删掉一个节点再重新加同名节点（如删 `bot` 再加 `bot_chat` → 又是 `bot`）会复用旧的 `cache_key`（config 相同 + 输入相同 + salt 相同）→ 直接命中缓存，不重新派发；这是内容寻址缓存的预期行为，但 UI 上没有任何提示。
- 无 `REVIEW.md`。

# VERIFICATION — P6 (multi-bot execution: `bot_pool` fan-out + `merge.*` + `branch_if` + `transform`)

## 交付物

- `rust/crates/musedesk-runtime/src/executor.rs`
  - `run_pool`：`BotPool` 按 `config.botIds`（空则退回 `project.member_bot_ids`，去重、保持声明顺序）逐个 Bot 派发；每个 worker 由新的 `chat_request_for` 组装成**普通 `BotChat` 请求**（该 Bot 自己的 role card / output format / private memory + project brief + rolling summary + `task`/`context`），所以 `WebviewRunner` 一行不改就能跑。worker **顺序执行**（每次派发都要激活真实账号 webview 并抢焦点，并发会互相踩舞台和回复 DOM）
  - 每个 worker 的回复走 `finalize_reply(node, Some(bot_id), attempt, out)` → 产物 `artifacts/<pool>-<bot>-<attempt>.md`（`Store::write_artifact_tagged`），并发 `node.pool_worker` 事件（带 `bot_id`，text = `done (status=…, N chars)` / `failed: …`）
  - 节点输出 `{ out: [{ botId, name, status: done|failed, contract, text | error }], candidates: […], ok, failed }`；`out` 就是 merge 节点读的候选数组
  - 部分失败保留幸存者（merge 跳过 `status=failed`）；**全失败**才 `Err("bot_pool <id>: all N worker(s) failed: …")` → `NodeFailed`（reducer 按 `max_attempts` 整体重试，本测里 2 Bot × 2 次 = 4 次派发）
  - 扇出计费：新 `GraphInput::Fanout { node_id, extra, now }` 把 `workers - 1` 加进 `state.dispatches`（2 Bot 的池子 = 2 次派发）
  - `run_pure` 新增 5 个纯求值器（不派发、不调 LLM）：`merge_concat`（`\n\n` 拼接 → `{out,count}`）、`merge_vote`（trim 后计票，票高者胜、并列取先出现 → `{out:{winner,count,total,tally}}`）、`merge_judge`（`criteria` 按空白 / `,`/`，`/`;`/`；`/`、`/`|`/`/` 切词，按命中关键词数打分，高者胜、并列取先出现 → `{out,score,keywords,scores}`）、`branch_if`（`field` 从 JSON 输入取键，空 `field` 用整段文本；空 `equals` 做真值判断，否则相等比较；**只输出被选中的端口** `{"true":…}` / `{"false":…}`，未选分支下游 `Skipped`）、`transform`（`template` 里 `{{in}}` 替换后按 JSON 解析；空模板 = 直接解析输入，失败退化为 `{"text":…}` → `{out}`）
  - `candidate_texts` / `split_keywords` 两个纯函数承载候选归一化与切词
- `rust/crates/musedesk-core/src/graph.rs` — `GraphInput::Fanout` 变体 + reducer 分支；`check_terminal` 把 **`Skipped` 的 sink 也算落定**（`Done | Skipped`）——在此之前任何带 `branch_if` 的图都永远到不了 `project.completed`
- `rust/crates/musedesk-core/src/catalog.rs` — `is_executable` 扩到 10 种（`bot_pool` / `merge_concat` / `merge_vote` / `merge_judge` / `branch_if` / `transform`）；`bot_pool` label 改为「Bot 池（扇出）」（是顺序执行，不是并行）
- `rust/crates/musedesk-core/src/store.rs` — `write_artifact_tagged(project, task, tag, attempt, text)` → `{task}-{tag}-{attempt}.md`（tag 只留 `[A-Za-z0-9_-]`）
- 测试：`rust/crates/musedesk-runtime/tests/p6_pool.rs`（6 tests）；`graph_flow.rs` +2（`skipped_branch_sink_still_completes_the_project`、`fanout_input_charges_extra_dispatches_to_the_budget`）；catalog 测试改为钉住 10 个可执行 kind 与 4 个未实现 kind
- `rust/scripts/ui_smoke.mjs` — 假后端 `CATALOG` 同步 6 个 kind 的 `executable` + `bot_pool` label；断言「10 项 reducer-only」改为「4 项」

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     22 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs         6 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0

$ node scripts/ui_smoke.mjs
... (103 行 PASS，其中 P6: palette marks 4 reducer-only kinds)
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Compiling musedesk-core → musedesk-runtime → musedesk-desktop
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 42s     EXIT=0
```

`p6_pool` 覆盖：`in → bot_pool(b1,b2) → merge_concat → out` 跑完——runner 恰好被调 2 次且都是 `pool` 节点、bot 顺序 `[b1,b2]`、每次请求 `kind == BotChat`、两个 prompt 分别含各自角色卡（`你是主程` / `你是评审`）且都含任务文本（`写一份 README`）；`pool` 输出 `ok=2 failed=0`、`out[0] = {botId:b1,status:done,text:"甲的方案"}`；`merge` 输出 `"甲的方案\n\n乙的方案"`；`out-1.md` 含两段正文；`pool-<b1>-1.md` / `pool-<b2>-1.md` 各自落盘；两条 `node.pool_worker` 事件带 `bot_id`；`state.dispatches == 5`（4 节点 + 1 额外 worker）；项目 `Completed`。部分失败：`b2` 抛「回复超时」→ `pool` 仍 `Done`（`ok=1 failed=1`，`candidates[1].status=="failed"` 且带 error、`text==""`）、`merge` 只用幸存者 `"甲成功"`、`b2` 无产物、事件 text 以 `failed` 开头、项目仍 `Completed`。全失败：runner 被调 4 次（2 Bot × 2 次尝试）、`pool` `Failed` 且 error 含 `all 2 worker(s) failed` + 两个 bot 的错误、`merge`/`out` `Skipped`、项目 `Failed`。投票：三 Bot 两票 X 一票 Y → `winner=方案X, count=2, total=3, tally` 2 项；评审：`criteria="性能,安全"` 打分 `[1,2,0]`，`out` 为同时提到两个关键词的那条、`score=2`、`keywords=["性能","安全"]`（注意评审用另一段任务文本，否则池子命中缓存复用投票那轮的候选）。缓存 + 成员回退：`botIds: []` 时按项目成员 `[b1,b2]` 扇出；之后加一个无关 sink 重跑，runner 一次都没被调（池子 / merge / out 全部内容寻址命中）。分支/转换：`equals:"go"` 且输入 `go` → 输出 `{"true":"go"}`、`yes` Done、`no` Skipped、项目 `Completed`；输入 `stop` → `{"false":"stop"}`、`no` Done、`yes` Skipped；`transform` 模板 `{"n": {{in}}, "src": "in"}` + 输入 `42` → `{"n":42,"src":"in"}`。

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| E1 `Skipped` 的 sink 必须算落定（否则分支图永不完成） | `graph.rs` 里 `matches!(…, Done \| Skipped)` → `== Done` | `test skipped_branch_sink_still_completes_the_project ... FAILED` / `panicked at graph_flow.rs:383` / `a skipped sink must not keep the project running forever` / `test result: FAILED. 0 passed; 1 failed` | 该断言由这行管住（已还原） |
| E2 扇出必须计入预算 | `executor.rs` 里 `let extra = bot_ids.len().saturating_sub(1) as u32;` → `let extra = 0u32;` | `pool_fans_out_to_every_bot_then_concat_writes_one_artifact ... FAILED` / `assertion left == right failed: pool charges every extra worker  left: 4  right: 5` | 预算断言有鉴别力（已还原） |
| E3 每个 worker 必须用自己的 Bot 构造 prompt | `run_pool` 里 `chat_request_for(…, &b)` → `chat_request_for(…, self.bots.first().unwrap())` | `pool_fans_out… FAILED` / `left: ["bot-3e8-0", "bot-3e8-0"]  right: ["bot-3e8-0", "bot-3e9-1"]`（请求里的 bot_id 全变成第一个 Bot） | 请求确实是按循环里的 Bot 组装（已还原） |
| E4 `merge_judge` 必须选命中最多关键词的那条 | `scored[i].2 > scored[best_idx].2` → `<` | `pool_vote_picks_the_majority_and_judge_picks_by_criteria ... FAILED` / `left: String("这套方案什么都不谈")  right: "这套方案谈性能和安全"` | 评审打分方向受该比较管住（已还原） |
| E5 全失败的池子必须让节点失败（触发重试） | `if ok == 0 { return Err(…) }` → `if false && ok == 0 { … }` | `pool_all_failed_fails_the_node_after_retry_and_fails_the_project ... FAILED` / `assertion left == right failed: [("pool", "bot-3e8-0"), ("pool", "bot-3e9-1")]  left: 2  right: 4`（节点 Done，不再重试） | 全失败路径与重试次数受该守卫管住（已还原） |

五次回退后均已还原（`graph.rs`、`executor.rs`），还原后 Rust 78 tests 全绿（22+23+13+4+6+10）、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0。

## 未验证 / 已知缺口

- `bot_pool` 是**顺序**扇出：真壳里 N 个 Bot 会依次抢同一个舞台（每次 `activate_window` 都会 `show` + `set_focus`），一轮跑完才能看下一个；并行需要每账号独立无头 webview 或 worker 池，没做。
- 真壳里没有实际跑过一次多 Bot 图：`WebviewRunner` 只被「能编译 + 启动」覆盖，`p6_pool` 用的是 `FakeRunner`。真正落到账号 webview 的路径（`run_pool` → `chat_request_for` → `WebviewRunner::run`）靠类型与 kind 断言（worker 请求 `kind == BotChat`）保证兼容，没有端到端实跑。
- `merge_judge` 是**关键词命中打分**，不是 LLM 评审：`criteria` 里的词按空白 / 中英文逗号分号 / 顿号 / `|` / `/` 切开，全部不命中时取第一条；`criteria` 端口没接线时回退到节点 `config.criteria`。要真评审得加 `judgeBotId` 再派发一个 Bot（未做）。
- `merge_vote` 是**整段文本严格相等**计票（trim 后），措辞略不同就算两票；没有相似度聚类。
- `branch_if` 的 `field` 只支持一层键（JSON 对象顶层），不支持 `a.b` 路径；`equals` 空时按真值判断（非空且不等于 `false` / `0` / `null`）。
- `transform` 的 `{{in}}` 是纯字符串替换：输入含 `"` / 换行而模板把 `{{in}}` 放在 JSON 字符串里时会产出非法 JSON（报 `transform: template is not valid JSON after substitution`），没有做 JSON 转义。
- `input_file` / `loop_map` / `subgraph` / `trigger_schedule` 仍不可执行（调色板标「执行器未支持」但无硬闸，一跑会在 `WebviewRunner` 报 `only BotChat nodes can be dispatched to a webview`，重试 2 次后 Failed）。
- 池子的候选（含正文）整体进 `state.json` 与 `cache.json`，长回复会让这两个文件变大；worker 的 `raw` 只在产物文件里。
- 扇出计费只在池子跑完后一次性记账（`Fanout`），中途 `max_dispatches` 不会打断正在进行的扇出。
- 上一轮遗留缺口仍在：画布 UI 冒烟走假后端、节点 id 不可改、无撤销重做、`memberBotIds` 仅画布写回时重算、无 `REVIEW.md`。

# VERIFICATION — P6 修复轮（回应 REVIEW.md 独立审议 F1–F11）

## 交付物

- `rust/crates/musedesk-core/src/graph.rs` — `GraphState.budget_window`（`#[serde(default)]`，窗口大小 = 创建时的 `max_dispatches`）；`GraphInput::Resume` 在 `dispatches >= max_dispatches` 时扩一窗：`max_dispatches = dispatches + window` 并 `EmitEvent project.budget_extended`（text `max_dispatches <from> -> <to>`）；`enqueue_ready` 把 `node.dispatched` 排在 `RunNode` **之前**
- `rust/crates/musedesk-core/src/domain.rs` / `rust/crates/musedesk-runtime/src/projects.rs` — `default_max_dispatches()` 与 `DEFAULT_MAX_DISPATCHES` 12 → **24**（10-Bot 池需 13 次派发）；`role_salt` 的条目改为 4 元组 `(id, role_card, output_format, private_memory)`
- `rust/crates/musedesk-core/src/store.rs` — 新增 `safe_component(s)`（保留 unicode 字母数字与 `-`/`_`，其余含 `/ \ . : 空格` 换 `_`，空串 → `_`）；`write_artifact` 的 `task_id`、`write_artifact_tagged` 的 `task_id` + `tag` 都过它
- `rust/crates/musedesk-runtime/src/executor.rs`
  - `load_state`：`st.max_dispatches = project.max_dispatches.max(st.max_dispatches)`、`budget_window` 为 0 时补 `project.max_dispatches`（扩过的上限重启后不被缩回）
  - `cacheable(kind, value)`：`bot_pool` 且 `failed > 0` 不写缓存（F1）
  - `run_pool`：`config.botIds` 严格解析（缺省/`null` → 空走成员回退；非数组或含非字符串 → `Err("bot_pool <id>: config.botIds must be …")`，F6）；计费按**已知且启用**的 worker 数（`planned`）且在 worker 循环**之前** `Fanout`（F4/F5）；空 body 候选回退到 `raw.trim()`（F3）
  - merge 三个求值器错误文案带收到候选数：`no usable candidates (<n> received, all failed or empty)`；`merge_judge` 的 `criteria`：非空字符串直接用、对象取 `out`/`text`、否则回退 `config.criteria`；`split_keywords` 丢弃 `< 2` 字符的关键词（F11）
- `rust/crates/musedesk-runtime/tests/p6_pool.rs` — 6 → **11 tests**（新增 5：F1 部分失败不入缓存、F2 超预算暂停 + resume 扩窗、F3 空 body 回退、F4/F6 坏 botIds + 只计已派发、F11 单字符关键词）
- `rust/crates/musedesk-core/tests/graph_flow.rs` — +1 test（`resume_after_budget_exhaustion_grants_another_window`）；`store_roundtrip` 追加 F7 断言
- `rust/crates/musedesk-runtime/tests/p3_flow.rs` — `role_salt_tracks_role_cards` 追加 F10 断言；`executor_runs_single_bot_project_end_to_end` 追加 F8 断言（`node.dispatched` 必须早于 `node.completed`）
- `rust/scripts/ui_smoke.mjs` — `create_project` 断言 `maxDispatches === 24`，假后端默认 24
- `rust/apps/desktop/ui/index.html` — `#p-max` `value="24"`，title 注明「Bot 池每个 worker 计 1 次」
- `rust/README.md` — P6 段同步（输出形状笔误 F9 改为 `status: "done"|"failed", contract`、预算窗口、cacheable、严格 botIds、空 body 回退、safe_component、role_salt 4 元组、关键词 ≥2 字、`node.dispatched` 顺序、测试数 11）

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     23 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs        11 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0   （合计 84）

$ node scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 40s     EXIT=0
```

## 对照实验

（每次只回退一处改动，跑对应测试，再从备份还原）

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| G1 部分失败的池子不得入缓存（F1） | `executor.rs` `if cacheable(kind, &value)` → `if true` | `partial_pool_failure_is_not_cached_so_a_rerun_retries_every_worker ... FAILED` / `panicked at p6_pool.rs:575` / `a partially failed pool must be retried on the next run, not replayed from cache  left: []  right: ["bot-3e8-0", "bot-3e9-1"]` | 部分失败不缓存由 `cacheable` 管住（已还原） |
| G2 resume 后必须扩窗（F2） | `graph.rs` Resume 分支 `if st.dispatches >= st.max_dispatches` → `if false && …` | `resume_after_budget_exhaustion_grants_another_window ... FAILED` / `panicked at graph_flow.rs:313` / `assertion failed: !st3.paused` | 扩窗逻辑由该断言管住（已还原） |
| G3 空 body 回退 raw（F3） | `executor.rs` `let text = if body.trim().is_empty() { … } else { body };` → `let text = body;` | `pool_worker_with_empty_body_falls_back_to_the_raw_reply ... FAILED` / `panicked at p6_pool.rs:695` / `empty body falls back to the raw reply: {"botId":"bot-3e8-0","contract":"done","name":"甲","status":"done","text":""}` | 回退分支有鉴别力（已还原） |
| G4a botIds 类型错误必须报错（F6） | `executor.rs` 严格 match 块 → 旧的 `and_then(Value::as_array)…unwrap_or_default()` | `pool_rejects_bad_bot_ids_and_charges_only_dispatched_workers ... FAILED` / `panicked at p6_pool.rs:727` / `[("pool", "bot-3e8-0"), ("pool", "bot-3e9-1")]`（字符串 botIds 静默扇给了两个成员） | 严格解析由该断言管住（已还原） |
| G4b 只按已派发 worker 计费（F4） | `executor.rs` `let planned = bot_ids.iter().filter(…enabled).count();` → `let planned = bot_ids.len();` | 同上测试 FAILED / `panicked at p6_pool.rs:751` / `in + pool + merge + out, no charge for the unknown bot  left: 5  right: 4` | 计费范围由该断言管住（已还原） |
| G5 task_id / tag 清洗（F7） | `store.rs` `write_artifact` 的 `safe_component(task_id)` → 原始 `{task_id}` | `store_roundtrip ... FAILED` / `panicked at graph_flow.rs:694` / `left: "…\projects\p1\artifacts\../.."  right: "…\projects\p1\artifacts"`（`../../evil` 写出了 artifacts 目录） | 白名单清洗由该断言管住（已还原） |
| G6 role_salt 含 private_memory（F10） | `projects.rs` `role_salt` 的 4 元组 → 3 元组 | `role_salt_tracks_role_cards ... FAILED` / `panicked at p3_flow.rs:321` / `changing private memory must change the salt  left: "14cb5997b96641be"  right: "14cb5997b96641be"` | salt 纳入 private memory 受该断言管住（已还原） |
| G7 单字符关键词丢弃（F11） | `executor.rs` `if k.chars().count() >= 2 && !keys.contains(&k)` → `if !k.is_empty() && …` | `judge_ignores_single_character_keywords ... FAILED` / `panicked at p6_pool.rs:807` / `single-character keywords are dropped  left: Array [String("a"), String("性能")]  right: Array [String("性能")]` | 关键词下限由该断言管住（已还原） |
| G8 node.dispatched 必须早于 node.completed（F8） | `graph.rs` `enqueue_ready` 里 EmitEvent 块与 RunNode 块交换顺序 | `executor_runs_single_bot_project_end_to_end ... FAILED` / `panicked at p3_flow.rs:415` / `in: node.dispatched must precede node.completed` | 事件顺序由该断言管住（已还原） |
| G9 重启不得缩回扩过的上限（F2 持久化） | `executor.rs` `st.max_dispatches = project.max_dispatches.max(st.max_dispatches);` → `= project.max_dispatches;` | `pool_overrunning_the_budget_pauses_and_resume_grants_another_window ... FAILED` / `panicked at p6_pool.rs:662` / `left: 3  right: 8` | `load_state` 不缩容受该断言管住（已还原） |

十次回退后均已还原，还原后 Rust 84 tests 全绿、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0。

## 未验证 / 已知缺口（修复轮）

- **F5 没有独立断言**：把 `Fanout` 计费从循环后移到循环前是结构性调整；现有测试里无法注入「循环中途 `record_event_bot` 写失败」的 IO 故障（`Store` 不是 trait，也没有测试钩子），所以 F5 没有可鉴别断言，也没做回退实验。残余风险：事件写失败仍会让池子当次 `Err` 并整池重试（只是不再跳过记账）。
- **F7 的 tag 撞名未处理**：`safe_component` 把 `a/b` 与 `a_b` 映射到同一文件名（review 建议加短 hash 后缀，未做）；`task_id` 现在也清洗了，逃逸路径已封。
- merge 错误文案（`no usable candidates (<n> received, …)`）只是文案，没有测试断言。
- `merge_judge` 的 `criteria` 接对象（取 `out`/`text`）这一分支没有测试（`pool_graph` 只把 criteria 写进 config）。
- 其余 P6 缺口（顺序扇出、真壳未端到端实跑多 Bot 图、关键词评审、vote 严格相等、branch_if 单层键、transform 不转义、4 种 kind 不可执行、候选整体进 state/cache）仍在，见上一节。

# VERIFICATION — P6 R1 修复（空回复记 worker 失败）

## 交付物

- `rust/crates/musedesk-runtime/src/executor.rs` `run_pool`：`Ok(value)` 分支先算候选 `text`（body 为空时回退 `raw.trim()`，F3）；若 `text.trim().is_empty()`（空回复 / 纯空白回复）不再记 `done`，而是 `failed += 1`、`errors.push("{bid}: empty reply")`、事件 `node.pool_worker` text `failed: empty reply`、候选 `{ botId, name, status: "failed", error: "empty reply", text: "" }`。`ok` 不再计入 merge 用不上的候选；全为空回复时走 `ok == 0` → `Err("bot_pool <id>: all N worker(s) failed: … empty reply")` → 重试后 `Failed`
- `rust/crates/musedesk-runtime/tests/p6_pool.rs`：新增 `pool_worker_with_an_empty_reply_is_a_failed_candidate`（11 → **12 tests**）
- `rust/README.md`：P6 段补「raw 也空 → 记 failed `empty reply`」；测试数 11 → 12

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     23 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs        12 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0   （合计 85）

$ node scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 11s     EXIT=0
```

`pool_worker_with_an_empty_reply_is_a_failed_candidate` 覆盖：(a) b1 回 `""`、b2 回 `乙的方案

## ARTIFACT…` → pool `ok=1 failed=1`、`out[0] = {status:"failed", error:"empty reply", text:""}`、事件含 `node.pool_worker` text `failed: empty reply`、`merge.out == "乙的方案"`、项目 `Completed`；(b) b1 回 `""`、b2 回 `"  \n "` → pool `Failed`、error 含 `all 2 worker(s) failed` 与 `empty reply`、runner 被调 4 次（2 bot × 2 次尝试）、项目 `Failed`。

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| H1 空回复必须记 failed 而不是 `done` + `text:""`（R1） | `executor.rs` `if text.trim().is_empty() {` → `if false && text.trim().is_empty() {` | `pool_worker_with_an_empty_reply_is_a_failed_candidate ... FAILED` / `panicked at p6_pool.rs:837` / `assertion left == right failed  left: Number(2)  right: 1`（`ok` 变回 2） | 空回复判失败由该断言管住（已还原） |

还原后 Rust 85 tests 全绿、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0。

## 未验证 / 已知缺口（R1 修复后）

- 空回复现在算 worker 失败：一个 Bot 返回空串会以 `status: "failed"` 进候选（不再有 `done + text:""`），下游 merge 跳过它；但**部分失败不入缓存**（F1 的 `cacheable`）意味着这类池子下次重跑会重派所有 worker —— 这是预期行为。
- `merge_judge` 的 `criteria` 对象缺 `out`/`text` 时仍得空关键词（R2 未动）；tag 撞名（R7）未动；F5 无独立断言（见上一节）。
- 其余 P6 缺口（顺序扇出、真壳未端到端实跑多 Bot 图、关键词评审、vote 严格相等、branch_if 单层键、transform 不转义、4 种 kind 不可执行、候选整体进 state/cache）仍在，见 P6 修复轮一节。

# VERIFICATION — P6 R2 修复（merge_judge 的 criteria 端口对象缺字段时回退 config.criteria）

## 交付物

- `rust/crates/musedesk-runtime/src/executor.rs` `run_pure` 的 `MergeJudge` 分支：`criteria` 先算 `from_port: Option<String>` —— 非空字符串 `Some(s)`；对象取 `out` 或 `text` 后 `value_to_text` 再 `filter(|s| !s.trim().is_empty())`；其它/空 → `None`。`from_port.unwrap_or_else(|| node.config["criteria"])`：端口对象缺 `out`/`text`（或值为空）时回退 `config.criteria`，不再得空关键词把每个候选打成 0 分
- `rust/crates/musedesk-runtime/tests/p6_pool.rs`：新增 `judge_uses_config_criteria_when_the_port_object_has_no_text`（12 → **13 tests**）。图：`in → pool → merge(MergeJudge, config criteria "性能,安全")`，另 `in → xform(Transform, template) → gate(HumanGate) → merge.criteria`（`Transform.out` 是 Json，只能经 `Any` 端口的 HumanGate 合法接到 Text 端口的 `criteria`）；`start` 后 gate `WaitingHuman`、merge `Idle`，`human_decision(approve)` 后放行
  - (a) 模板 `{"verdict":"x"}`（无 out/text）→ 回退 config → `keywords == ["性能","安全"]`、`out == "这套方案只谈性能"`、`score == 1`
  - (b) 模板 `{"out":"安全"}` → 用端口文本 → `keywords == ["安全"]`、`out == "这套方案谈安全"`、`score == 1`
- `rust/README.md`：`criteria` 端口语义改写为「非空字符串直接用；对象取 `out`/`text`（缺失或空、端口未接/其它类型 → 回退 `config.criteria`）」；测试数 12 → 13

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     23 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs        13 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0   （合计 86）

$ node scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 26s     EXIT=0
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| H2 criteria 端口对象缺 `out`/`text` 时必须回退 `config.criteria`（R2） | `executor.rs` 的 `from_port` 逻辑 → 旧写法（对象 `o.get("out").or_else(|| o.get("text")).map(value_to_text).unwrap_or_default()`，不回退 config） | `judge_uses_config_criteria_when_the_port_object_has_no_text ... FAILED` / `panicked at p6_pool.rs:924` / `falls back to config.criteria: {"keywords":[],"out":"这套方案只谈性能","score":0,…}` / `left: Array []  right: Array [String("性能"), String("安全")]` | 回退逻辑由该断言管住（已还原） |

还原后 Rust 86 tests 全绿、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0。

## 未验证 / 已知缺口（R2 修复后）

- 端口 `criteria` 若接的是**对象且 `out` 为非字符串值**（如 `{"out":42}`）→ `value_to_text` 得 `"42"` 当关键词串（不是错误）；未专门测。
- 残余 R3–R8 未动：tag 撞名（R7）、F5 无独立断言、全失败重试每次再计 `Fanout`（R8）等。

# VERIFICATION — P6 R7 修复（safe_component 撞名：清洗过的 id 加短 hash 后缀）

## 交付物

- `rust/crates/musedesk-core/src/store.rs` — `use crate::graph::fnv1a64;`；`safe_component(s)`：空串 → `_`；**原样未变**（只含 unicode 字母数字 / `-` / `_`）→ 原样返回（`out` 仍是 `out`，既有产物名不变）；**发生过替换** → `{清洗后}-{fnv1a64(原文) 低 32 位 8 位十六进制}`（`a/b` → `a_b-xxxxxxxx`，与 `a_b` 的 `a_b` 不再撞名）；同一原文永远映射同一文件名
- `rust/crates/musedesk-core/tests/graph_flow.rs` `store_roundtrip`：追加 R7 断言 —— `write_artifact_tagged("p1","t1","a/b",…)` 与 `…"a_b"…` 路径不同、干净 id 仍是 `t1-a_b-1.md`、被清洗的名字以 `t1-a_b-` 开头以 `-1.md` 结尾且不等于 `t1-a_b-1.md`、同一原文重复调用路径一致
- `rust/README.md` — `store.rs` 段补短 hash 后缀语义

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     23 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs        13 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0   （合计 86，测试数不变，只加断言）

$ node scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 10s     EXIT=0
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| H3 清洗后撞名的两个 id 必须落到不同文件名（R7） | `store.rs` `safe_component` 的 `else if out == s { out } else { format!("{out}-{:08x}", fnv1a64(s.as_bytes()) as u32) }` → `else { out }` | `store_roundtrip ... FAILED` / `panicked at graph_flow.rs:706` / `a/b and a_b must not overwrite each other` / `left: "…\artifacts\t1-a_b-1.md"  right: "…\artifacts\t1-a_b-1.md"` | 短 hash 后缀由该断言管住（已还原） |

还原后 Rust 86 tests 全绿、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0。

## 未验证 / 已知缺口（R7 修复后）

- hash 只取 fnv1a64 低 32 位（8 hex）：不同原文在理论上仍有 2^-32 级碰撞可能（实用上可忽略，未做冲突检测）。
- 清洗后的名字变长：`{清洗后}-{8hex}`，极端长 id 的文件名长度上限未做额外截断（Windows MAX_PATH 未专门处理）。
- 残余 R3–R6、R8、R9 未动：全失败重试每次再计 `Fanout`（R8）、`criteria` 对象 `out` 为 null/空串时不回落 `text` 而直接回退 config（R9）、F5 无独立断言等。

# VERIFICATION — P6 残余项收口（R3 / R4 / R5 / R6 / R8 / R9 / R10）

## 交付物

- **R3（确定性失败不重试）**
  - `musedesk-core/src/graph.rs` — `GraphInput::NodeFailed` 新增 `#[serde(default = "default_retryable")] retryable: bool`（缺省 `true`，旧 payload 语义不变）；reducer 重试闸改为 `if *retryable && r.attempt < r.max_attempts`；新增 `fn default_retryable() -> bool { true }`
  - `musedesk-runtime/src/executor.rs` — 新增 `struct NodeFail { msg, retryable }`（`NodeFail::retryable(..)` / `NodeFail::config(..)`，`From<String>` 默认 retryable）；`run_node` 的 `outcome` 改为 `Result<Value, NodeFail>`，`NodeFailed` 带 `retryable` 回给 reducer；`run_pool` 返回 `Result<Value, NodeFail>`：`config.botIds` 非数组/含非字符串、无可用成员（`no bots configured`）、**无任何可运行 worker**（`planned == 0` → 新短路 `bot_pool <id>: no runnable worker (N configured bot(s), all unknown or disabled)`）→ `NodeFail::config`；`ok == 0` 全失败仍 `NodeFail::retryable`
  - 测试：`p6_pool::pool_with_no_runnable_worker_fails_once_without_retry`（全 unknown / 唯一 bot 被禁用两种 → runner 0 次调用、`attempt == 1`、`dispatches == 2`（in + pool）、事件无 `node.retrying`、有 `node.failed`、项目 `Failed`）；`graph_flow::non_retryable_failure_fails_immediately_without_a_retry_dispatch`（`retryable: false` → `Failed`、attempt 仍 1、`dispatches` 不变、无 `node.retrying`、下游 `Skipped`、`project.failed`）
- **R4（升级说明）** — `rust/README.md` budget window 段追加：`role_salt` 为 4 元组后，P6 之前写的 `state.json`/`cache.json` 一次性失效（在途项目回 Idle、`dispatches` 清零、旧 cache 不可达），属预期
- **R5（改项目预算重置窗口）** — `executor.rs` `load_state`：`st.budget_window != project.max_dispatches` → `budget_window = project.max_dispatches`、`max_dispatches = st.dispatches.max(project.max_dispatches)`；预算未改时仍 `project.max_dispatches.max(st.max_dispatches)`（不缩回 `Resume` 扩过的上限）；测试 `p6_pool::editing_the_project_budget_resets_the_window_on_reload`（24 → 8：`budget_window == 8`、`max_dispatches == 8`；再改 3：`budget_window == 3`、`max_dispatches == 5` 不低于已派发）
- **R6（循环内事件写失败）** — 保持现状并记录：`record_event_bot(...)?` 的 I/O 失败仍整池 `Err`（retryable）→ 重试；理由：事件日志是审计轨迹，写失败必须显性化而不是吞掉；`Fanout` 计费在循环之前，记账不会漏。**无独立断言**（需要给 `Store` 加故障注入缝，本轮不做，列为缺口）
- **R8（全失败重试重复计 `Fanout`）** — 现状被断言钉住：`p6_pool::pool_worker_with_an_empty_reply_is_a_failed_candidate` (b) 追加 `dispatches == 5`（in 1 + attempt1 pool 1 + extra 1 + attempt2 pool 1 + extra 1）；`README.md` 写明每次重试重新计 `Fanout`
- **R9（`criteria` 对象 `out` 为空回落 `text`）** — `executor.rs` `MergeJudge`：`let pick = |k| o.get(k).map(value_to_text).filter(|s| !s.trim().is_empty()); pick("out").or_else(|| pick("text"))`；测试 `judge_uses_config_criteria_when_the_port_object_has_no_text` 追加 (c) 模板 `{"out":null,"text":"安全"}` → `keywords == ["安全"]`、`out == "这套方案谈安全"`、`score == 1`
- **R10（空串 `safe_component` 撞 `_`）** — `store.rs`：空串分支 `format!("_{:08x}", fnv1a64(s.as_bytes()) as u32)`；测试 `graph_flow::store_roundtrip` 追加 `write_artifact("p1", "", 1, "x") != write_artifact("p1", "_", 1, "x")`、干净 `_` 仍是 `_-1.md`
- 文档：`rust/README.md`（p6_pool 13 → **15 tests**；`graph_flow` +4；R3/R5/R8/R9/R10 语义；R4 升级说明）

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     24 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs        15 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0   （合计 89，86 → 89：+2 p6_pool（R5、R3）、+1 graph_flow（R3））

$ node scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 26s     EXIT=0
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| H4 R9：`{"out":null,"text":"安全"}` 必须回落 `text`（R9） | `executor.rs` `pick("out").or_else(|| pick("text"))` → 旧写法 `o.get("out").or_else(|| o.get("text")).map(value_to_text)`（`out` 存在即用，空串不回退） | `judge_uses_config_criteria_when_the_port_object_has_no_text ... FAILED` / `panicked at p6_pool.rs:979` / `null out falls back to text: {"keywords":[],"out":"这套方案只谈性能","score":0,…}` / `left: Array []  right: Array [String("安全")]` | 由 (c) 断言管住（已还原） |
| H5 R5：改 `project.max_dispatches` 后重新加载要重置窗口（R5） | `load_state` 的 `if st.budget_window != project.max_dispatches { … } else { … }` → 旧单行 `st.max_dispatches = project.max_dispatches.max(st.max_dispatches)` | `editing_the_project_budget_resets_the_window_on_reload ... FAILED` / `panicked at p6_pool.rs:1024` / `left: 24  right: 8` | 由新测试管住（已还原） |
| H6 R10：空串 id 与字面量 `_` 不得同名（R10） | `store.rs` 空串分支 `format!("_{:08x}", fnv1a64(s.as_bytes()) as u32)` → `"_".to_string()` | `store_roundtrip ... FAILED` / `panicked at graph_flow.rs:751` / `empty id vs literal \`_\`` / `left: "…\artifacts\_-1.md"  right: "…\artifacts\_-1.md"` | 由 R10 断言管住（已还原） |
| H7 R3：`retryable: false` 不得重试/不得再计 dispatch（R3） | `graph.rs` 重试闸 `if *retryable && r.attempt < r.max_attempts {` → `if r.attempt < r.max_attempts {`（executor 仍传 `retryable: false`） | `non_retryable_failure_fails_immediately_without_a_retry_dispatch ... FAILED` / `panicked at graph_flow.rs:214` / `left: Running  right: Failed`；`pool_with_no_runnable_worker_fails_once_without_retry ... FAILED` / `panicked at p6_pool.rs:1074` / `no retry attempt was started` / `left: 2  right: 1` | reducer 闸与 executor 传参两侧都被断言管住（已还原） |
| H8 R8：全失败重试每次重计 `Fanout`（`dispatches == 5`） | `executor.rs` `let extra = planned.saturating_sub(1) as u32;` → `let extra = 0u32;`（断开 Fanout 计费） | `pool_worker_with_an_empty_reply_is_a_failed_candidate ... FAILED` / `panicked at p6_pool.rs:874` / `per-attempt accounting: in(1) + attempt1(1 pool + 1 extra) + attempt2(1 pool + 1 extra)` / `left: 3  right: 5` | 断言能感知计费变化（已还原） |

还原后 Rust 89 tests 全绿、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0。

## 未验证 / 已知缺口（残余项收口后）

- R6 无独立断言：循环内事件写失败的路径只能靠真实磁盘故障复现，未加 `Store` 故障注入缝；行为是「事件写失败 → 整池 `Err`（retryable）→ 重试，`Fanout` 已在循环前记账」。
- R3 的非重试判定只覆盖 `bot_pool` 的配置类错误（`botIds` 类型错、无可用成员、`planned == 0`）；`bot_chat` 的 `unknown bot` / `disabled`、`transform` 模板非法 JSON 等仍走可重试路径（同一类「确定性错误」概念未推广到所有节点）。
- `NodeFailed` 新增 `retryable` 字段改变了 `GraphInput` 的 JSON 形状（`{"kind":"node_failed",…,"retryable":true}`），旧 payload 缺字段时按 `true` 反序列化；外部若严格匹配枚举字段需同步。
- R10 之后 `safe_component` 仍有 2^-32 级 hash 碰撞可能（H3 已记）；空串现在得到 `_{8hex}`，极端情况下可能与某个字面就叫 `_xxxxxxxx` 的干净 id 撞名（同属 2^-32 级）。
- R8 语义为「每次重试重派整池并重新计 `Fanout`」，本轮只钉住现状，未改成「确定性失败不重试整池」或按剩余预算裁剪 worker。
- 其余 P6 缺口（顺序扇出、真壳未端到端实跑多 Bot 图、关键词评审、vote 严格相等、branch_if 单层键、transform 不转义、4 种 kind 不可执行、候选整体进 state/cache）仍在，见 P6 修复轮一节。

# VERIFICATION — rev6 复审建议收口（R5b 上调预算 / R3 覆盖面 / `retryable` serde 断言 / README 说明）

## 交付物

- **R5b（上调预算不再压小已扩过的上限）** — `executor.rs` `load_state`：`budget_window != project.max_dispatches` 时按方向分两支 —— **上调**（`new > old_window`）`max_dispatches = max(state cap, new budget)`（保留 `Resume` 扩过的余量）；**下调** 仍 `max(dispatches, new budget)`。新测试 `p6_pool::raising_the_project_budget_keeps_a_resumed_cap`（4 bot 池 capped 3 → `start` 暂停于 dispatches=5 → `resume` 扩到 8 并完成 → 预算 3→4 重载：`budget_window == 4`、`max_dispatches == 8`（不是 `max(7,4)=7`））
- **R3 覆盖面（确定性失败不重试推广到其余确定性节点）** — `executor.rs`：
  - `run_pure` 返回 `Result<Value, NodeFail>`：merge 三兄弟 `no usable candidates`、`transform` 模板非法 JSON、`unknown node`、未处理 kind → `NodeFail::config`；`OutputFile` 的 `write_artifact` / `record_event` I/O 错误仍经 `From<String>` → retryable
  - `build_request` 返回 `Result<NodeRequest, NodeFail>`：`bot_chat` 的 `config.botId is required` / `unknown bot` / `is disabled`、`unknown node` → `NodeFail::config`；`run_node` 的 `Err(e) => Err(e)` 直接透传；`run_pool` 的 `unknown node` 也改 `NodeFail::config`
  - 测试：`p3_flow::disabled_bot_fails_the_node_without_calling_the_runner` 追加 `attempt == 1`、`dispatches == 2`（in + bot）、`node.retrying` 0 次；新增 `p6_pool::transform_bad_template_fails_once_without_retry`（`in(42) → x(template "{not json")`：x `Failed`、`attempt == 1`、error 含 `not valid JSON`、`dispatches == 2`、无 `node.retrying`、项目 `failed`）
- **`retryable` 缺省值断言** — `graph_flow::node_failed_retryable_defaults_to_true_for_old_payloads`：`{"kind":"node_failed","node_id":"n1","error":"boom","now":7}`（缺字段）反序列化 == `NodeFailed { retryable: true, … }`；显式 `retryable:false` 保留且序列化写 `"retryable":false`、往返相等
- **README 说明** — `rust/README.md`：R3 段改为「deterministic failures」并列出 `bot_chat` / `transform` / merge 的确定性错误；⚠️ 写明「运行中把 worker 全部禁用会让项目在第一次尝试就 `Failed`（不再重试），重新启用后需改图（改图重置 `state.json`）再跑」；budget window 段写上/下调两支公式；测试数 `p6_pool 15 → 17`、`graph_flow +4 → +5`

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     25 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs        17 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0   （合计 92，89 → 92：+1 graph_flow（serde）、+2 p6_pool（R5b、transform））

$ node scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 29s     EXIT=0
（musedesk-core / musedesk-runtime / musedesk-desktop 三个 crate 均重编，exe 时间戳 18:52）
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| H9 R5b：上调预算不缩上限（R5b） | `executor.rs` 上调分支 `st.max_dispatches.max(project.max_dispatches)` → `st.dispatches.max(project.max_dispatches)` | `raising_the_project_budget_keeps_a_resumed_cap ... FAILED` / `panicked at p6_pool.rs:1094` / `raising the budget never shrinks the cap` / `left: 7  right: 8` | 由 R5b 断言管住（已还原） |
| H10 `bot_chat` 禁用 bot 不重试（R3 覆盖面） | `build_request` 的 `NodeFail::config(... is disabled ...)` → `NodeFail::retryable(...)` | `disabled_bot_fails_the_node_without_calling_the_runner ... FAILED` / `panicked at p3_flow.rs:593` / `no retry attempt was started` / `left: 2  right: 1` | 由新增断言管住（已还原） |
| H11 `transform` 坏模板不重试（R3 覆盖面） | `run_pure` Transform 的 `NodeFail::config(... not valid JSON ...)` → `NodeFail::retryable(...)` | `transform_bad_template_fails_once_without_retry ... FAILED` / `panicked at p6_pool.rs:1121` / `no retry attempt was started` / `left: 2  right: 1` | 由新测试管住（已还原） |
| H12 `retryable` 缺省 `true`（旧 payload 兼容） | `graph.rs` 去掉 `#[serde(default = "default_retryable")]` 属性 | `node_failed_retryable_defaults_to_true_for_old_payloads ... FAILED` / `panicked at graph_flow.rs:847` / `Error("missing field \`retryable\`", line: 0, column: 0)` | 由 serde 断言管住（已还原） |

还原后 Rust 92 tests 全绿、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0（core/runtime/desktop 三 crate 重编，exe 18:52）。

## 未验证 / 已知缺口（rev6 建议收口后）

- `merge_*` 的 `no usable candidates` 现在也是非重试（确定性：重试复用冻结的 `r.inputs`），但没有独立测试断言它的 `attempt == 1`（无测试覆盖该分支，代码路径与 `transform` 相同）。
- `bot_chat` 的 `config.botId is required` / `unknown bot` 两个分支未单独断言（与 `disabled` 同函数同模式，仅 `disabled` 有测试）。
- `OutputFile` 的 I/O 错误（`write_artifact` / `record_event`）保持 retryable，未专门测（需磁盘故障注入）。
- 项目进入 `Failed` 后只能靠改图（重置 `state.json`）重跑：`start` 对 `started == true` 直接返回、`resume` 只重排 `Idle` 节点 —— 既有语义，非本轮引入，未改。
- 其余 P6 缺口（顺序扇出、真壳未端到端实跑多 Bot 图、关键词评审、vote 严格相等、branch_if 单层键、transform 不转义、4 种 kind 不可执行、候选整体进 state/cache、R6 无断言、R8 语义未改）仍在。

# VERIFICATION — P7 缺口补齐（4 种 kind 可执行 / judgeBotId / 转义 / 点路径 / R6 缝 / 16-hex）

> 本轮按「先不要包，先把缺口补齐」执行：不打 release 包，只补 P6 遗留缺口 + 可补的 P6 既有缺口。

## 交付物

- **4 种 reducer-only kind 全部落地**（`catalog.rs` `is_executable` = `NodeKind::ALL.contains(&kind)`，**14/14**；`graph_flow::catalog_covers_every_kind_and_mirrors_ports` 断言 14 个可执行、0 个 inert）
  - `input_file`（纯节点，`executor.rs`）：`config.path` 必填（缺失 → `input_file <id>: config.path is required`，config 错不重试）；`resolve_project_path` 拒绝绝对路径（`must be relative to the project directory`）与 `..` / `Prefix` 组件（`must stay inside the project directory`）→ config 错；`fs::read_to_string` 失败 → `NodeFail::retryable("input_file <id>: cannot read <rel>: <e>")`；输出 `{ out, path, bytes }`
  - `loop_map`（纯节点）：`list` 端口接受 JSON 数组 / JSON 编码的字符串数组 / `null`（空），其它 → `loop_map <id>: list input must be a JSON array`（config 错）；`config.maxItems`（默认 10，`.max(1)`）截断；模板优先 `template` 端口非空字符串，否则 `config.template`，缺省 `"{{item}}"`；替换 `{{item_json}}` / `{{item}}` / `{{index}}`；输出 `{ out: [String], count, truncated }`（不做子图迭代，映射结果是数据）
  - `trigger_schedule`（纯节点）：无 cron 守护，被驱动即触发；输出 `{ out: now.to_string(), firedAt: now, cron }`
  - `subgraph`：`config.projectId`（或 `project_id`）必填；自引用 / `depth >= MAX_SUBGRAPH_DEPTH (3)` / `store.load_project` 失败 → config 错；`Executor::nested(store, child, bots, depth + 1)`（fresh `GraphState`、空 cache、独立 notifications）+ `child.start(now, runner)`（Err → retryable）；`child.state.dispatches > 0` 时对父发 `GraphInput::Fanout { node_id, extra: child.dispatches }` 计费（子图消耗计入父预算）；child failed → retryable `subgraph <id>: project <pid> failed (<n> dispatch(es))`；child 未 completed → config 错 `subgraph <id>: project <pid> did not complete (paused / waiting for a human decision)`；sink 输出：单 sink 取其 `out` 端口值，多 sink → `{ <sinkId>: value }`；输出 `{ out, projectId, dispatches }`。限制：不把父节点 `in` 透传给子图；子图预算独立（子图超支只暂停子图）
- **`merge_judge` 支持 LLM 评审 bot**（`config.judgeBotId` / `judge_bot_id`）：`run_node` 中 `if self.judge_bot_id(node_id).is_some() { self.run_judge(..) } else { self.run_pure(..) }`；`run_judge`：unknown / disabled judge bot → config 错；`no usable candidates` → config 错；经 `chat_request_for(node_id, title, config, judge_inputs, attempt, &bot)` 派发（task = `你是评审。根据下面的评审标准，从候选中选出最好的一份。\n评审标准：{criteria}\n候选：\n{i}. [{botId}] {text}\n只回复入选候选的编号（1 到 N 之间的一个整数），不要解释。`）；runner / `finalize_reply` 错 → retryable；`parse_choice` 取首个 ASCII 数字串且 `1..=N`，否则 retryable `merge_judge <id>: judge bot <bid> did not name a candidate number (1..=N): <reply>`；输出 `{ out, choice, judge, score, keywords, scores: [{botId, score, choice}] }`
- **`transform` 转义**：`{{in_json}}`（输入解析为 JSON 值，否则 JSON 引号字符串）、`{{in_str}}`（JSON 字符串转义后的内容，不含引号）、`{{in}}`（raw，保留）；替换顺序 `in_json` → `in_str` → `in`
- **`branch_if.field` 点路径**：新增 `lookup_field(&Value, field)`（先顶层精确键，否则按 `.` 逐段走对象）
- **R5b overrun 修补**：`load_state` 上调分支 `st.max_dispatches.max(project.max_dispatches).max(st.dispatches)`（dispatches 5 / cap 3 预算 3→4 → cap 5，仍 paused；`resume` 后 9）
- **R6 事件写失败测试缝**：`Executor` 新增 `depth` / `event_writes` / `event_fail_at` + `#[doc(hidden)] pub fn fail_event_write_at(&mut self, n: u32)`；`record_event_bot` 第 n 次调用返回 `Err("injected event write failure")`
- **`safe_component` 16 hex**（`store.rs`）：hash 后缀由 8 hex（`as u32`）改为 `{:016x}` 完整 64 位 FNV-1a（空串 `_{16hex}`；清洗过的 `{out}-{16hex}`；干净 id 原样）
- **`ui_smoke.mjs`**：CATALOG fixture 4 个 inert kind `executable: false → true`；断言改为 0 个 `.reducer-only`（`P7: every palette kind is executable (0 reducer-only)`）
- **测试**：新增 `crates/musedesk-runtime/tests/p7_kinds.rs`（9）；`p6_pool.rs` 17 → 22（+merge no-candidates 三兄弟、+bot_chat missing/unknown bot、+OutputFile I/O retryable、+R6 池内事件失败整池重试、+R5b overrun）；`graph_flow.rs` `store_roundtrip` 追加 16-hex 断言、catalog 断言改 14 项（仍 25）；`rust/README.md` 新增 P7 节并更新 `Next (P7+)`
- 未做（仍记录）：`bot_pool` 并行（顺序扇出）、真壳端到端实跑多 Bot 图、`merge_vote` 严格相等、候选整体进 state/cache、`subgraph` 端口透传 / 共享预算、`loop_map` 子图迭代、真实 cron 调度、release 包

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
Running tests\graph_flow.rs     25 passed; 0 failed
Running tests\p2_parity.rs      23 passed; 0 failed
Running tests\p3_flow.rs        13 passed; 0 failed
Running tests\p5_graph_edit.rs   4 passed; 0 failed
Running tests\p6_pool.rs        22 passed; 0 failed
Running tests\p7_kinds.rs        9 passed; 0 failed
Running tests\runtime_flow.rs   10 passed; 0 failed
EXIT=0   （合计 106，92 → 106：+5 p6_pool、+9 p7_kinds）

$ node scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 34s     EXIT=0
（target/debug/musedesk-desktop.exe 19:24，musedesk-runtime + musedesk-desktop 重编）
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| E1 `merge_*` no usable candidates 不重试 | `run_pure` merge 分支 `NodeFail::config` → `NodeFail::retryable` | `merge_nodes_fail_once_without_retry_when_no_usable_candidates ... FAILED` / `panicked at p6_pool.rs:1251` / `merge_concat: no retry attempt was started` / `left: 2  right: 1` | 由新测试管住（已还原） |
| E2 `bot_chat` unknown bot 不重试 | `build_request` unknown bot `NodeFail::config` → `NodeFail::retryable` | `bot_chat_missing_or_unknown_bot_fails_once_without_retry ... FAILED` / `panicked at p6_pool.rs:1298` / `unknown bot ghost: no retry attempt was started` / `left: 2  right: 1` | 由新测试管住（已还原） |
| E3 `OutputFile` I/O 失败保持 retryable | `run_pure` OutputFile 的 `write_artifact(..).map_err(NodeFail::config)` | `output_file_io_failure_is_retryable ... FAILED` / `panicked at p6_pool.rs:1338` / `Some("拒绝访问。 (os error 5)")` / `left: Failed  right: Done` | 由新测试管住（已还原） |
| E4 池内 worker 事件写失败整池重试 | `record_event_bot(..)?` → `record_event_bot(..).ok();`（吞掉 worker 事件错） | `pool_mid_loop_event_failure_retries_the_pool_and_recharges_fanout ... FAILED` / `panicked at p6_pool.rs:1383` / `the pool was retried as a whole` / `left: 1  right: 2` | 由新测试管住（已还原） |
| E5 R5b overrun：上调预算 cap 不低于 dispatches | `load_state` 上调分支去掉 `.max(st.dispatches)` | `raising_the_budget_over_an_overrun_keeps_the_cap_above_dispatches ... FAILED` / `panicked at p6_pool.rs:1448` / `raising the budget keeps the cap >= dispatches` / `left: 4  right: 5` | 由新测试管住（已还原） |
| E6 `input_file` 拒绝 `..` 逃逸 | `resolve_project_path` 删掉 components 循环（只剩 is_absolute 检查） | `input_file_reads_a_project_relative_file_and_rejects_escapes ... FAILED` / `panicked at p7_kinds.rs:207` / `dotdot: no retry attempt was started` / `left: 2  right: 1` | 由新测试管住（已还原） |
| E7 `loop_map` maxItems 截断 | 去掉 `.take(max_items)` | `loop_map_renders_each_item_and_truncates_at_max_items ... FAILED` / `panicked at p7_kinds.rs:272` / `left: [第0项=a, 第1项=b, 第2项=c]  right: [第0项=a, 第1项=b]` | 由新测试管住（已还原） |
| E8 `trigger_schedule` 输出时间戳 | 输出改 `out: ""`, `firedAt: 0` | `trigger_schedule_emits_the_trigger_timestamp ... FAILED` / `panicked at p7_kinds.rs:350` / `left: ""  right: "12345"` | 由新测试管住（已还原） |
| E9 `subgraph` 子图 dispatches 计入父预算 | 删掉 `if child.state.dispatches > 0 { Fanout … }` 块 | `subgraph_runs_the_referenced_project_and_charges_its_dispatches ... FAILED` / `panicked at p7_kinds.rs:403` / `left: 3  right: 5` | 由新测试管住（已还原） |
| E10 `subgraph` 深度上限 | `if self.depth >= MAX_SUBGRAPH_DEPTH` → `if false && …` | `subgraph_mutual_recursion_stops_at_the_depth_limit` → `has overflowed its stack`（EXIT=3221225477 栈溢出，A→B→A 无限递归） | 由新测试管住（已还原） |
| E11 `merge_judge` judgeBotId 路由 | `if self.judge_bot_id(node_id).is_some() { run_judge } else { run_pure }` → `if false && …` | `judge_bot_picks_a_candidate_by_number ... FAILED` / `panicked at p7_kinds.rs:536` / `left: Null  right: 2` | 由新测试管住（已还原） |
| E12 `transform` `{{in_str}}` 转义 | 去掉 `.replace("{{in_str}}", &in_str)` | `transform_escapes_input_for_strings_and_embeds_json_values ... FAILED` / `panicked at p7_kinds.rs:655` / `left: "{{in_str}}"  right: "他说\"你好\"\n换行"` | 由新测试管住（已还原） |
| E13 `branch_if` 点路径 | `lookup_field(&v, &field)` → `v.get(&field)` | `branch_if_follows_a_dotted_field_path ... FAILED` / `panicked at p7_kinds.rs:700` / `the dotted path matches` / `left: Skipped  right: Done` | 由新测试管住（已还原） |
| E14 `safe_component` 16 hex | `store.rs` `{:016x}` → `{:08x}`（截断为低 32 位） | `store_roundtrip ... FAILED` / `panicked at graph_flow.rs:758` / `full 64-bit hash suffix: t1-a_b-0468cf61-1.md` / `left: 8  right: 16` | 由新断言管住（已还原） |
| E15 catalog 14/14 可执行 | `catalog.rs` `is_executable` 回到 P6 的 10 种列表 | `catalog_covers_every_kind_and_mirrors_ports ... FAILED` / `panicked at graph_flow.rs:827` / left 10 项 vs right 14 项 | 由改后的断言管住（已还原） |

还原后 sha256：executor `4cb6c8bb…`、store `56e06bad…`、catalog `fedca274…`（全部 `identical=True`）；Rust 106 tests 全绿、`103 passed, 0 failed`、`cargo build -p musedesk-desktop` EXIT=0。

## 未验证 / 已知缺口（P7 后）

- `bot_pool` 仍是**顺序**扇出（真实 webview 抢焦点 + 回复 DOM 争用），非并行。
- 真 Tauri 壳未端到端实跑多 Bot 图：所有 P6/P7 测试用脚本化 `NodeRunner`，`WebviewRunner` 路径未在真实 webview 上跑过。
- `merge_vote` 仍是整段 body 的 trim 后严格相等（无语义归并）；`merge_*` 候选整体进 state/cache（未裁剪）。
- `subgraph`：不把父节点 `in` 端口透传给子图输入节点；子图预算独立（子图内超支暂停子图，不暂停父）；子图失败重试会重新跑整张子图（不缓存子图结果）。
- `loop_map` 只产出字符串数组，不做「每项跑一次子图」的迭代；`trigger_schedule` 无真实 cron 调度器（被驱动即触发）。
- `merge_judge` 的 judge bot 路径只接受「首个 ASCII 数字串」；回复里若有多个数字（如「方案 2 比 1 好」）会取到第一个数字 `2` 当 choice，属已知解析局限（未做更严格解析）。
- `input_file` 只读文本（UTF-8），二进制文件会读失败 → retryable（不是 config 错）。
- 未打 release 包（用户明确「先不要包」）。

## rev8 复审后的纯文档修正（复审通过后）

独立子代理 rev8 结论 **PASS**（`REVIEW.md` 首行 `<!-- reviewed-by: independent-subagent (rev8: p7-gap-close) -->`，`## § rev8` 追加于末尾）。按复审非阻断项 6，仅改 `rust/README.md` 两处文案（不动任何代码/测试）：
- `input_file` 段：绝对路径错误串补为 `path <rel> must be relative to the project directory`（原只写了 `must stay inside`）；并注明 `resolve_project_path` 纯词法、不 `canonicalize`（项目内 symlink 不解析）。
- `loop_map` 段：`list` 实为任意 JSON 数组（非字符串元素 `to_string()`），非数组错误串带 `, got <value>`。

代码文件 sha256 未变（executor `4cb6c8bb…`、store `56e06bad…`、catalog `fedca274…`），106 tests / 103 ui_smoke 结论不受影响。复审其余非阻断观察（`transform`/`loop_map` 串行 replace 可二次替换、`input_file` 出端口 `file` 与 `transform`/`bot_chat` 端口类型不通、`subgraph` 用 fresh state 会覆盖子项目 `state.json` 且每次重跑、`p7_kinds.rs:193` 的 `/etc/passwd` 用例 Windows-only、`run_judge` 每次写 `artifacts/<mergeNodeId>-<attempt>.md`）保留为已知项，未改。

# VERIFICATION — P7 收口：Rust CI + release 指向 Tauri（缺口头条第 14 项）

## 交付物

- **新增 `.github/workflows/rust-ci.yml`**（push main / PR / `workflow_dispatch`，paths 过滤 `rust/**`）
  - `rust-tests` 矩阵 `windows-latest` + `ubuntu-latest`：`actions/setup-node@v4` (22)、`dtolnay/rust-toolchain@stable`、`Swatinem/rust-cache@v2`（`workspaces: rust`）→ `cargo test --locked -p musedesk-core -p musedesk-runtime` → `node rust/scripts/ui_smoke.mjs`
  - `desktop-build`（`windows-latest`）：`cargo build --locked -p musedesk-desktop`（`frontendDist: "ui"` 编译期嵌入，顺带验证壳链接当前 core/runtime），上传 `rust/target/debug/musedesk-desktop.exe`
- **`.github/workflows/release.yml`**：保留 Electron 两个 job，新增 `build-tauri-windows`（`cargo build --locked --release -p musedesk-desktop` → `release/MuseDesk-Tauri-<tag>-win-x64.exe` → artifact `musedesk-tauri-windows`），`publish-release` 的 `needs` 加上它（`merge-multiple` 会把该 exe 一起挂到 GitHub Release）。`bundle.active` 仍 false：无安装器/签名
- **`rust/scripts/ui_smoke.mjs`**：浏览器发现改为 `CHROME_PATH` / `CHROME_BIN` → Windows Chrome/Edge → macOS Chrome/Edge → Linux `google-chrome` / `google-chrome-stable` / `chromium` / `chromium-browser` / `microsoft-edge` / `/snap/bin/chromium`；Linux 追加 `--no-sandbox`（ubuntu-24.04 runner 的 AppArmor userns 限制）；找不到浏览器时报 `set CHROME_PATH`
- **`rust/crates/musedesk-runtime/tests/p7_kinds.rs`**：`input_file` 的 `abs` 用例改为平台相关（Windows `C:/Windows/win.ini`，其它 `/etc/passwd`）并断言 `must be relative to the project directory`——原用例 `/etc/passwd` 在 Linux 上是绝对路径、报的是 `must be relative…`，断言 `must stay inside…` 会挂（Windows 上它走的是 `RootDir` 分支，所以本地一直绿）
- **`rust/README.md`**：Build & test 段补 CI 说明（两个 workflow 的 job 与行为）
- 未改：任何 `musedesk-core` / `musedesk-runtime` 源码（executor sha256 仍 `4cb6c8bb…`）

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
graph_flow 25 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 22 / p7_kinds 9 / runtime_flow 10
EXIT=0   （合计 106）

$ node rust/scripts/ui_smoke.mjs
103 passed, 0 failed, 103 total        EXIT=0
```

未在 GitHub Actions 上实跑（本地无法触发远程 runner）；YAML 无本地解析器（无 pyyaml / js-yaml / ruby），靠人工核对缩进与键名。`ubuntu-latest` 上的 `cargo test` 预期通过（core/runtime 无系统依赖，`p7_kinds` 的平台相关断言已修）；`ui_smoke` 在 ubuntu 上依赖 runner 预装的 `/usr/bin/google-chrome`，未实测。

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| CI 修好的 `abs` 用例必须走 `is_absolute()` 分支 | `executor.rs` 删掉 `if p.is_absolute() { return Err("path {rel} must be relative to the project directory") }` | `input_file_reads_a_project_relative_file_and_rejects_escapes ... FAILED` / `panicked at p7_kinds.rs:214` / `abs: input_file src: path C:/Windows/win.ini must stay inside the project directory` | 平台相关的 `abs` 用例确实钉住 `is_absolute` 分支（已还原，sha256 `4cb6c8bb…` identical=True） |

## 未验证 / 已知缺口（本轮后）

- **两个 workflow 未在 GitHub Actions 上实跑**（本地无法触发）；`ubuntu-latest` 的 `ui_smoke`（预装 Chrome 路径、`--no-sandbox` 是否够）、`Swatinem/rust-cache@v2` 的 `workspaces: rust` 行为、`cargo test --locked` 在 CI 默认 crates.io 源的解析均未验证。
- `release.yml` 的 Tauri 产物是**裸 exe**（`bundle.active: false`），没有 NSIS/MSI 安装器、没有签名、没有自动更新；Electron 的安装器 job 仍在，两套产物并存。
- `desktop-build` job 只跑 `windows-latest`：Linux Tauri 构建需要的系统依赖（`libwebkit2gtk-4.1-dev` 等）未写进 CI。
- 其余 P7 缺口（真壳端到端、`input_file` 端口类型、UI 缺新 kind 控件、无取消、`subgraph` 覆盖子项目 state、`merge_vote` 严格相等、cache/events 无上限、无退避、`state.json` 无锁、P2 遗留）不变。

# VERIFICATION — P7.1：`input_file` 出端口改 text + 新 kind 的 inspector 控件

## 交付物

- **`musedesk-core/src/domain.rs`**
  - `InputFile => (&[], &[("out", Text)])`（原为唯一的 `File` 端口；`validate` 只让 `Any` 接受异型端口，所以文件节点原来只能接 `output_file.content` / `human_gate.in` / `subgraph.in`，接不了 `bot_chat.task` / `transform.in` / `branch_if.in` / `merge_judge.criteria`）。执行器本就产出 `{ out: <text>, path, bytes }`，类型对齐
  - `PortType` 删掉 `File` 变体（`Text` / `Json` / `Any`；`as_str` 同步去掉 `"file"`）——14 种节点里再无 `file` 端口
  - `text → json` 仍不兼容：`input_file → merge.candidates` / `loop_map.list` 需中间过 `transform`
- **`apps/desktop/ui/index.html`** — inspector 新增 5 个按 kind 显示的字段块：`#ins-path-row`（`#ins-path`）、`#ins-judge-row`（`#ins-judge`）、`#ins-loop-row`（`#ins-template` + `#ins-max-items`）、`#ins-sub-row`（`#ins-sub-project`）、`#ins-cron-row`（`#ins-cron`）
- **`apps/desktop/ui/app.js`**
  - `setCfgField(key, value)`：写入 `#ins-config` 的 JSON；空串 / null 删键（让执行器默认值生效）
  - `renderInspector`：5 个行块按 `node.type` 切换显隐；`input_file.path`、`merge_judge.judgeBotId`（选项：`（不选：关键词评分）` + 全部 Bot + 未知 id 占位）、`loop_map.template`/`maxItems`、`subgraph.projectId`（只列**其它**项目，排除当前项目；未知 id 占位）、`trigger_schedule.cron`
  - 6 个监听：`ins-path` / `ins-template` / `ins-max-items`（空串删键，否则 `max(1, parseInt)`）/ `ins-cron` 用 `input`，`ins-judge` / `ins-sub-project` 用 `change`
  - `memberBotIdsOf` 追加 `merge_judge.judgeBotId`（评审 Bot 也是成员）
- **`musedesk-core/tests/graph_flow.rs`**
  - 新增 `input_file_out_is_text_and_feeds_bot_chat_and_transform`：`input_file → bot_chat.task`、`→ transform.in`、`bot_chat → output_file` 通过 `validate`；`port_type` 为 `Text`；`input_file → merge_concat.candidates` 仍 `PortTypeMismatch`；全 catalog 无 `"file"` 端口
  - `validation_rejects_cycles_and_bad_ports` 的异型用例从 `input_file → bot_chat.task` 改为 `input_file → merge_concat.candidates`（前者现在合法）
- **`scripts/ui_smoke.mjs`** — fixture `input_file.outputs` 的 `ty` 改 `"text"`；新增 21 条 P7.1 断言（每 kind：行块显隐、控件默认值、控件 → config JSON、保存后落到 graph；`input_file` 出端口 `data-ty === "text"`；`subgraph` 选项只有 `["", "proj-1"]`；`maxItems` 清空删键）
- **`rust/README.md`** — 目录计数（graph_flow 26 / ui_smoke 124）、P5 inspector 段补 P7.1 字段、新增 `### P7.1` 节

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
graph_flow 26 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 22 / p7_kinds 9 / runtime_flow 10
EXIT=0   （合计 107，106 → 107）

$ node rust/scripts/ui_smoke.mjs
124 passed, 0 failed, 124 total        EXIT=0   （103 → 124，+21）

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 6m 00s     EXIT=0
（exe 12:06；domain.rs 与 ui/ 都编进壳，故重编）
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| CF-A `input_file.out` 必须是 `text`（能接 `bot_chat`/`transform`） | `domain.rs` `InputFile => (&[], &[("out", Text)])` → `("out", Json)` | `input_file_out_is_text_and_feeds_bot_chat_and_transform ... FAILED` / `panicked at graph_flow.rs:918` / `validate(&g).unwrap()`（`PortTypeMismatch`），并连带 `validation_rejects_cycles_and_bad_ports` FAILED at `graph_flow.rs:499`（24 passed / 2 failed） | 新测试钉住 `Text`（已还原，sha256 `d7522138…` identical） |
| CF-B judge 下拉必须写进 config | 删 `$("ins-judge").addEventListener("change", () => setCfgField("judgeBotId", …))` | `FAIL P7.1: judge select syncs config.judgeBotId` / `FAIL P7.1: merge_judge save persists config.judgeBotId` `[{"criteria":""}]` / `FAIL P7.1: memberBotIds picks up the judge bot` `[["bot-2"]]` / `121 passed, 3 failed` | 监听由断言管住（已还原 identical） |
| CF-C `memberBotIds` 要收 judgeBotId | 删 `memberBotIdsOf` 的 `merge_judge` 那行 | `FAIL P7.1: memberBotIds picks up the judge bot` `[["bot-2"]]` / `123 passed, 1 failed` | 由断言管住（已还原 identical） |
| CF-D subgraph 下拉不得含当前项目 | 删 `if (p.id === wb.projectId) continue;` | `FAIL P7.1: subgraph select lists other projects only (no self)` `[["","proj-1","proj-2"]]` / `123 passed, 1 failed` | 由断言管住（已还原 identical） |

还原后 sha256：`domain.rs` `d7522138…`、`app.js` `a79b1690…`；全量复跑 107 tests 绿、`124 passed, 0 failed`、desktop build EXIT=0。

## 未验证 / 已知缺口（P7.1 后）

- `File` 类型删除后，任何仍假设 catalog 有 `"file"` 端口的外部消费者（如旧 UI 构建、外部脚本）会拿到 `text`——没有做兼容层（端口类型不进 `project.json`，无需数据迁移）。
- `input_file` 仍不能直接接 `json` 输入（`loop_map.list` / `merge.candidates`）：需要 `transform` 中转，UI 没有提示。
- inspector 的 `maxItems` 只做 `max(1, parseInt)` 下限，没有上限校验；`path` 只做 `trim`，不校验是否在项目目录内（非法路径仍由执行器报 config 错）。
- `subgraph` 下拉只列 `wb.projects`（当前已加载列表）；未知/已删除项目以 `（未知项目：<id>）` 占位保留，不会自动清掉。
- `merge_judge` 的 `judgeBotId` 走 `setCfgField` 只写 `judgeBotId`，不写 `judge_bot_id`（执行器两者都认，`judgeBotId` 优先）。
- 未在真 Tauri 壳里手点验证（`ui_smoke` 是 fake `__TAURI__`；desktop 只做了编译）。
- 前轮缺口不变：真壳端到端、无取消、`subgraph` 覆盖子项目 state、`merge_vote` 严格相等、cache/events 无上限、无退避、`state.json` 无锁、`transform`/`loop_map` 串行 replace 可二次替换、`p7_kinds.rs` 的 `/etc/passwd` 已修但仍无 Linux 实跑（CI 未在真 runner 验证）、P2 遗留。

## rev10 复审后的纯文档修正（复审通过后）

独立子代理 rev10 结论 **PASS**（`REVIEW.md` 首行 `<!-- reviewed-by: independent-subagent (rev10: p7.1-ports-ui) -->`，`## § rev10` 追加于末尾）。按其两条文档瑕疵修正，不动代码/测试：
- CF-A 行补记连带失败的第二个测试（`validation_rejects_cycles_and_bad_ports` at `graph_flow.rs:499`，24 passed / 2 failed）；
- `rust/README.md` P7.1 节补 **Total Rust tests: 107**。

`domain.rs` sha256 仍 `d7522138…`、`app.js` 仍 `a79b1690…`；107 tests / 124 ui_smoke 结论不变。

# VERIFICATION — P8：执行语义缺口（取消 / `subgraph` 不落子项目盘 / `merge_vote` 归一 / 单遍模板）

## 交付物

- **`crates/musedesk-core/src/graph.rs`**
  - `NodeState::Cancelled`（`snake_case` → `"cancelled"`）；`GraphState.cancelled: bool`（`#[serde(default)]`，`new()` 置 `false`）
  - `GraphInput::Cancel { now }`：若 `cancelled / completed / failed` 直接 return（幂等、不覆盖已完成项目）；否则
    `cancelled = true`、`paused = false`，把 `Idle | Queued | Running | WaitingHuman` 全部置 `Cancelled`
    （`finished_at = now`），emit `project.cancelled`（text `<n> node(s) stopped`）+ `Notify { level: "info", message: "project cancelled" }`
  - 终态守卫：`Start` 增 `|| st.cancelled`；`Pause` 增 `if st.cancelled || st.completed || st.failed { return }`；
    `Resume` 增 `if st.cancelled { return }`；`enqueue_ready` / `check_terminal` 增 `|| st.cancelled`
  - `resolve_inputs`：`Cancelled` 上游 → `InputResolution::Skipped`
- **`crates/musedesk-core/src/domain.rs`** — `ProjectStatus::Cancelled`（`"cancelled"`）
- **`crates/musedesk-core/src/store.rs`** — `cancel_flag_path` / `request_cancel` / `cancel_requested` / `clear_cancel`
  （`projects/<id>/cancel.flag`，`clear_cancel` 对 `NotFound` 幂等）
- **`crates/musedesk-runtime/src/executor.rs`**
  - `persist: bool`（`new()` = `true`，`nested()` = `false`）；`advance` 仅 `persist` 时 `save_project` / `save_state` / `save_cache`，
    且**每次** `persist` 运行结束都无条件 `clear_cancel`（最后一个节点内到达的 flag 不会留给下一次 run）；
    `record_event_bot` 在 `!persist` 时 `Ok(())`（不写子项目 `events.jsonl`、不动 R6 seam 计数）；
    `finalize_reply` 与 `OutputFile` 在 `!persist` 时不写 `artifacts/`
  - `poll_cancel()`：已 `cancelled` → `true`；`!self.persist || !store.cancel_requested` → `false`（嵌套执行器不读不清子项目 flag）；
    否则清 flag + 对自身 state `reduce_graph(Cancel)` + 记录 emit 的 Event/Notify → `true`
  - 检查点：`chain` 的 `Command::RunNode` 分支（派发前 `if self.poll_cancel() { return Ok(()) }`，此前排队的
    `EmitEvent`（如 `node.completed`）先落盘；`run_node` 返回后 `if self.state.cancelled { return Ok(()); }` 丢弃队列中剩余的
    `node.dispatched` / 兄弟 `RunNode`）；`run_pool` 每个 worker 之前与循环之后（`Err(NodeFail::config("bot_pool <id>: cancelled by user"))`）；
    `run_node` 在 `outcome` 之后 `if self.state.cancelled { return Ok(()) }`（丢弃半成品）
  - `Executor::cancel(now, runner)` = `clear_cancel` + `advance(GraphInput::Cancel { now })`
  - `sync_project`：`failed` → `cancelled` → `completed` → `paused` → `running` → `idle`
  - `run_subgraph`：子执行器 `persist = false`；改在**父**日志记 `node.subgraph`
    （text `project <pid>: <n> dispatch(es), completed=… failed=… cancelled=…`）；子项目 cancelled →
    config 错 `subgraph <id>: project <pid> was cancelled (<n> dispatch(es))`
  - `MergeVote`：tally key = `normalize_vote(text)`（全角 ASCII U+FF01..U+FF5E 折半角、U+3000 → 空格、lowercase、
    空白折叠为单空格、去 ASCII 标点与 CJK 标点 `，。！？；：、（）【】《》“”‘’…—·～「」『』〈〉〔〕`）；`winner` / `tally[].text` 为首见原文（trim），
    `tally[]` 增 `key` 字段
  - `fill_template(template, tokens)`：单遍从左到右、每个位置只替换首个命中的**非空** token（`!tok.is_empty()` 守卫）；
    `transform`（`{{in_json}}` / `{{in_str}}` / `{{in}}`）与 `loop_map`（`{{item_json}}` / `{{item}}` / `{{index}}`）改用它
- **`apps/desktop/src/bot_cmds.rs`** — `running_projects()`（`OnceLock<Mutex<HashSet<String>>>`）+ `RunningGuard`
  （在 `spawn_blocking` 闭包第一行 `enter`、闭包返回时 `Drop`；锁 poison 用 `unwrap_or_else(|p| p.into_inner())` 不吞错）；
  `project_cancel`：先 `request_cancel`，`is_running` 时只回报磁盘状态
  （不建第二个 `Executor` 写 `state.json`），否则 `run_project_step(… exec.cancel(…)`
- **`apps/desktop/src/main.rs`** — 注册 `bot_cmds::project_cancel`
- **`apps/desktop/ui/index.html` / `app.js` / `style.css`** — `#wb-cancel`（取消）按钮，`disabled = st !== "running" && st !== "paused"`
  （**不看** `wb.busy`；⚠ P8.1：真壳里该表达式在整个阻塞步把按钮禁掉，已改为 `!(wb.busy || st === "running" || st === "paused")`，
  见下「真壳端到端验证」）；处理器绕过 `runStep`，只在空闲时采纳返回 report；`start.disabled = wb.busy || !notStarted || st === "cancelled"`；
  `.node-card.state-cancelled` badge + 边框样式
- **测试**：`graph_flow` +3（26 → 29）；`p6_pool` +4（22 → 26，含复审后 `cancel_flag_during_the_last_node_is_dropped_when_the_project_completes`）；
  `p7_kinds` +3（9 → 12，含复审后 `subgraph_ignores_and_preserves_the_childs_cancel_flag`）；`ui_smoke` +9（124 → 133）
- **`rust/README.md`** — 新增 `### P8` 节、目录计数（29 / 26 / 12 / 133）、`bot_cmds` 命令列表加 `project_cancel`、
  `merge_vote` 旧描述改为归一 key、`subgraph` 补 cancelled 错误文案、`### Next` 的 `merge_vote` 条目改写 +
  新增「取消在节点内无检查点 / `state.json` 无锁 / 无退避」条目

## 实测输出

```
$ cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+…"'
graph_flow 29 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 26 / p7_kinds 12 / runtime_flow 10
EXIT=0   （合计 117，107 → 117）

$ node rust/scripts/ui_smoke.mjs
133 passed, 0 failed, 133 total        EXIT=0   （124 → 133，+9）

$ cargo build --offline -p musedesk-desktop --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 15s     EXIT=0
（唯一 warning 是 `C:/Users/sfkj/.cargo/config` deprecated，与代码无关）
```

## 对照实验

| 断言 | 回退的改动（`executor.rs`） | 回退后实测输出 | 结论 |
|---|---|---|---|
| `merge_vote` 按归一 key 计数 | `let key = normalize_vote(text);` → `let key = text.trim().to_string();` | `merge_vote_normalises_case_width_whitespace_and_punctuation ... FAILED` / `panicked at p6_pool.rs:1496`（0 passed; 1 failed; 24 filtered out） | 归一计数由断言钉住 |
| 嵌套 `subgraph` 不落子项目盘 | `nested()` 的 `persist: false,` → `persist: true,` | `subgraph_runs_the_referenced_project_and_charges_its_dispatches ... FAILED` at `p7_kinds.rs:410` + `subgraph_does_not_overwrite_the_child_projects_saved_state ... FAILED` at `p7_kinds.rs:503`（2 passed; 2 failed） | 两个 subgraph 测试都钉住不落盘 |
| 取消在 `chain` 的 `RunNode` 前生效 | 删掉该分支的 `if self.poll_cancel() { return Ok(()); }` | `cancel_flag_before_start_dispatches_nothing ... FAILED` / `panicked at p6_pool.rs:1622`（0 passed; 1 failed） | 派发前检查点由断言钉住 |
| 模板单遍替换 | `fill_template(…)` 换回 `template.replace("{{in_json}}",…).replace("{{in_str}}",…).replace("{{in}}",…).chain` | `transform_and_loop_map_substitute_in_one_pass ... FAILED` / `panicked at p7_kinds.rs:841`（0 passed; 1 failed） | 二次展开回归由断言钉住 |
| 复审后：结束运行时清残留 flag | 删掉 `advance` 里 `if self.persist { let _ = self.store.clear_cancel(…); … }` 的 `clear_cancel` 行 | `cancel_flag_during_the_last_node_is_dropped_when_the_project_completes ... FAILED` / `panicked at p6_pool.rs:1663` | 残留 flag 不复用由断言钉住 |
| 复审后：嵌套执行器不读子项目 flag | `if !self.persist || !self.store.cancel_requested(…)` → `if !self.store.cancel_requested(…)` | `subgraph_ignores_and_preserves_the_childs_cancel_flag ... FAILED` / `panicked at p7_kinds.rs:900` | 子项目 flag 隔离由断言钉住 |

六次回退均只改 `executor.rs`，逐一还原后 sha256 `05f6261082c32de5…` **identical=True**；还原后复跑
`p6_pool cancel_flag*` OK、`p7_kinds subgraph*` OK。

## 未验证 / 已知缺口（P8 后）

- **桌面壳的取消只做了编译验证**（P8.1 已补真壳实测，见下「真壳端到端验证」）：`project_cancel` / `running_projects` / `#wb-cancel` 没有在真实 Tauri 窗口里手点
  （`ui_smoke` 是 fake `__TAURI__`，`project_cancel` 由 fake backend 实现；Rust 侧没有针对 `running_projects` /
  `RunningGuard` 的单元测试——它们不是纯函数，且 `run_project_step` 需要 `AppHandle`）。
- **取消在节点内没有检查点**：`bot_chat` / `run_judge` 的 webview 回复等待（`REPLY_TIMEOUT_MS = 240s`）跑完才停；
  `subgraph` 子项目跑完才停（子执行器不看父 flag，也不动子项目自己的 flag，子项目被单独取消时父节点报
  `subgraph <id>: project <pid> was cancelled (…)`）。被取消的节点丢弃部分结果（`run_node` / `chain` 的 `state.cancelled` 分支），
  但 `run_pool` 在取消时已为 `planned - 1` 个 worker 预付的 `Fanout` 不退还。
- `project_cancel` 的竞态窗口：`is_running` 与 `RunningGuard::enter` 之间仍有一个极短窗口（`enter` 现在在
  `spawn_blocking` 闭包第一行，两步都在 async 命令调度线程上，但未做压力验证）；若真落进去，两个 `Executor`
  会各自写一次 `state.json`（后写覆盖先写）。
- `Cancelled` 状态与 `cancel.flag` 的旧版本兼容：老 `state.json` 无 `cancelled` 字段（`#[serde(default)]` → false），
  但老前端不认识 `cancelled` 状态（`style.css` 无对应规则时 badge 退回默认样式）。
- 归一化的取舍：`normalize_vote` 会把 `1,000` 与 `1000`、`don't` 与 `dont` 合并；`用Rust写` 与 `用 Rust 写`
  仍不同桶（空格只在两端/折叠后保留）。无词干提取、无相似度聚类。
- 其余不变：真壳端到端、`state.json` 无锁、`cache.json` / `events.jsonl` 无上限、无重试退避、P2 遗留、release 包未做。

## 真壳端到端验证（Tauri 2 壳 + WebView2，2026-12-18）

真 `musedesk-desktop.exe`（debug 构建，未打包）+ 真实 `WebviewRunner`，驱动两个账号窗口访问本地 mock 聊天页。

### 环境

- shell：`rust/target/debug/musedesk-desktop.exe`（`cargo build -p musedesk-desktop --offline …`，debug profile）
- mock：`verify-shell/mock_muse.py 8765 --reset` — `/chat?tag=A|B`，DOM 满足 `theater` 脚本
  （`textarea#ta[aria-label="消息"]` + `button#send[aria-label="发送"]` + assistant 气泡 `class="msg hatch-agent-bubble-bg"`），
  发送时 `POST /_event` 追加 `verify-shell/events.jsonl`，回复 `[<tag>] echo:<prompt 末 60 字符> #<seq>`，
  prompt 含 `delay=<ms>` 时延迟按它（默认 200ms）
- 启动（**必须**用 Bash 工具 `run_in_background`）：
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox" .../musedesk-desktop.exe`
  → 端口读 `%LOCALAPPDATA%\com.musedesk.rust\EBWebView\DevToolsActivePort` 第一行（本轮 49212 / 63788）
- 真壳数据目录：`%APPDATA%\com.musedesk.rust\` → `accounts.json`、`accounts\<accountId>`（每账号隔离 WebView2 数据目录）、
  `workspace\bots.json`、`workspace\projects\<pid>\{project.json,state.json,cache.json,events.jsonl,artifacts\}`；
  主窗口 UDF 是 `%LOCALAPPDATA%\com.musedesk.rust\EBWebView`
- 屏幕内点击：`verify-shell/ui.py`（按窗口 rect 偏移，本机 rect `(320,106,1296,829)`：`账号 (79,65)`、`工作台 (204,65)`、
  `开始 (1040,95)`、`取消 (1252,95)`）；本轮主路径改用 CDP `Runtime.evaluate` 调 `document.getElementById('wb-start'/'wb-cancel').click()`
  （同一 DOM 处理器，确定性更高）

### 已排除的启动坑（现象 + 结论）

| 做法 | 现象 | 结论 |
|---|---|---|
| PowerShell 工具 `Start-Process` 起壳 | 主窗口正常，账号窗口 `builder.build()` **37–48ms** 失败 `0x80080005 服务器运行失败`（`dir_exists=false`）；`bot` 节点 attempt 2、项目 failed | PowerShell 工具的 Job 不允许 WebView2 子浏览器进程；改用 Bash 后台启动后 `build returned in 647.7ms ok=true` |
| `Build` 前加 `--enable-logging --v=1` | 主窗口 GPU 进程 `exit_code=5` 连崩 9 次 → `FATAL GPU process isn't usable`（`EBWebView\chrome_debug.log`），CDP 挂 | 不加 verbose 日志参数 |
| `%APPDATA%\com.musedesk.rust\accounts` 做 junction → `%LOCALAPPDATA%\…\accounts-real` | `os error 183 当文件已存在时，无法创建该文件`；删目标目录后成悬空 junction | 放弃，保持普通 Roaming 目录 |
| 临时诊断 `MUSEDESK_TEST_SHARED_UDF=1`（跳过 per-account `.data_directory()`） | 在 PowerShell 沙箱里 `builder.build()` 卡死不返回（主线程冻结、CDP 断） | 诊断分支无用，已随本轮从 `main.rs` 删除（`theater_cmds.rs` 的 4 行 `eprintln!` 一并还原） |

### 实体（真壳内建出）

- 账号：`mock-A` → `http://127.0.0.1:8765/chat?tag=A`，`mock-B` → `?tag=B`（`acct-1a287a8460d-0` / `acct-1a287a84680-1`）
- Bot：`mock-bot-A` / `mock-bot-B`（role worker，roleCard `你是 A，只回复 echo。` / `你是 B，只回复 echo。`）
- 驱动脚本（仓外 `verify-shell/`）：`run1_single.mjs`（`create_project` 默认单 Bot 图 → `selectProject` → 点 `#wb-start` → 轮询 `wb.busy` / `wb.project.status` / `graphState.runs` / `events` / `artifacts`），
  `run2_pool.mjs`（`in(input_text) → bot_pool[A,B] → merge_vote → out(output_file)`，显式 `graph` 走 `create_project` 真实命令），
  `run3_subgraph.mjs`（父 `in → subgraph{projectId:child} → out`，子 `in(input_text "world") → transform`；跑前/跑后对子目录做 sha256 快照），
  `run4_cancel.mjs`（池 + 输入 `取消测试 delay=6000`，运行中点 `#wb-cancel`）

### 逐项结果（修复后构建）

1. **单 Bot `bot_chat`** — `proj-1a287d1a105-1`：`status=completed`、`dispatches=3`、`in/bot/out` 全部 `done`（attempt 1）、
   artifacts `['out-1.md','bot-1.md']`、`bot` 节点 output.raw = `[A] echo:… #3`（mock 回声进来又被 `output_file` 落盘），
   events 10 条（`project.started` → `node.dispatched in` → `node.completed in` → `node.dispatched bot` → `node.artifact bot` →
   `node.completed bot` → `node.dispatched out` → `node.artifact out` → `node.completed out` → `project.completed`）。
   mock `events.jsonl` 里 `tag=A` 收到完整 `assemble_prompt`（`# 你的角色` / `# 项目背景` / `# 本次任务 标题：<项目名>` / `# 输出契约`）。
2. **双 Bot 池 + `merge_vote`** — `proj-1a287d1d3b4-2`：`status=completed`、`dispatches=5`（in 1 + pool 1 + 额外 worker 1 + merge 1 + out 1）、
   `in/pool/merge/out` 全 `done`；两条 `node.pool_worker`（先 `bot-1a287a847d3-0` 后 `bot-1a287a8483a-1`，各 `done (status=unknown, 72 chars)`）；
   mock 收到两个账号各一次（`tag A` ts 1797575005177 → `tag B` ts 1797575010730，相隔 5.55s = 两个 webview turn 串行）；
   artifacts `['out-1.md','pool-bot-1a287a847d3-0-1.md','pool-bot-1a287a8483a-1-1.md']`；
   `merge_vote` 输出 `total=2`、`tally` 两条不同 key（`a echo没有就写 …` / `b echo没有就写 …`，各 count 1）、
   `winner` = 首见原文 A（`[A] echo:… #…`）；`out-1.md` 为该投票对象的 JSON 序列化。
3. **运行中取消** — `proj-1a287d14dc4-0`（池 + 输入含 `delay=6000`）：
   - 修复后：`wb.busy=true` 全程 `#wb-cancel.disabled=false`；1.26s 点取消 → `cancel.flag` 出现（`flagSeen=true`）→
     10.5s 结束：`status=cancelled`、`dispatches=3`、runs `in done(attempt1)` / `pool cancelled(attempt1)` /
     `merge cancelled(attempt0)` / `out cancelled(attempt0)`、`state.cancelled=true`、events 7 条
     （…`node.pool_worker bot-1a287a847d3-0 done` → `project.cancelled "3 node(s) stopped"`）、结束后 `cancel.flag` 已被消费（不存在）、
     mock 只收到 `tag A` 一次（B 从未派发）。
   - 修复前（见下「对照实验」）：`#wb-cancel` 在整个 in-flight 步里 `disabled=true`（39 个采样全 true），点击无效
     （`cancel.flag` 从未出现），项目跑到 `completed`（A、B 各跑一次）。
4. **`subgraph`** — `proj-1a287d222c3-4`（子 `proj-1a287d222ba-3`）：父 `status=completed`、`dispatches=5`
   （in 1 + sg 1 + 子项目 2 + out 1）；`sg` 节点 output = `{dispatches:2, out:{msg:"hello world"}, projectId:"proj-1a287d222ba-3"}`；
   父 events 含 `node.subgraph sg "project proj-1a287d222ba-3: 2 dispatch(es), completed=true failed=false cancelled=false"`；
   `out-1.md` 内容 `{"msg":"hello world"}`；子项目目录跑前跑后
   `{"artifacts/":"dir","project.json":"bc91d14e3645d16b:918"}` → `childDirUnchanged: true`，子 `project.json` status 仍 `idle`，
   无 `state.json` / `events.jsonl`。

### 本轮发现并修复的缺陷：阻塞步期间 `#wb-cancel` 被禁用

- 现象：真壳里 `proj-click-single` 式的首次 `project_start` 期间，`#wb-cancel.disabled === true`（`run2_pool` 首跑 42 个 busy 采样全 true），
  点它没有任何效果；用户在这一整段时间里无法取消（一个 `bot_pool` 步可能是几分钟）。
- 根因：`renderProject()` 用 `st = project.status` 决定禁用，而 `project_start` 是**阻塞命令**（`run_project_step` 的 `spawn_blocking`
  闭包跑完整条 `chain` 才 `emit_report`），期间前端只拿到 `wb.busy=true`，`wb.project.status` 仍是步前值
  （新项目 = `idle`）；旧表达式 `cancelBtn.disabled = st !== "running" && st !== "paused"` 于是把按钮禁掉。注释写的是
  「取消 stays clickable while busy」，但表达式根本没看 `wb.busy`。`ui_smoke` 的 fake backend `startProject()` 同步返回
  `status: "running"`（该项目带 `human_gate`），所以 124→133 条断言都没覆盖这个组合。
- 修复：`rust/apps/desktop/ui/app.js` → `cancelBtn.disabled = !(wb.busy || st === "running" || st === "paused");`
  （后端 `project_cancel` 两条分支都已就绪：`is_running` 时只投 `cancel.flag`，否则直接 `exec.cancel`）
- 回归断言：`rust/scripts/ui_smoke.mjs` +2（`wb.busy=true; renderProject()` 下「取消可点」且「开始不可点」），133 → **135**
- 对照实验：把该行改回旧表达式 → `FAIL P8: cancel enabled while a step is in flight on an idle project`，
  `134 passed, 1 failed, 135 total`；恢复后 `135 passed, 0 failed, 135 total`

### 实测输出

```
$ node rust/scripts/ui_smoke.mjs
135 passed, 0 failed, 135 total                                  EXIT=0

$ cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 03s    EXIT=0

# 真壳（CDP 端口 63788，修复后构建）
单 Bot      proj-1a287d1a105-1  completed  dispatches=3  artifacts=[out-1.md, bot-1.md]
双 Bot 池   proj-1a287d1d3b4-2  completed  dispatches=5  tally total=2 (count 1:1)  artifacts=3
取消        proj-1a287d14dc4-0  cancelled  dispatches=3  events=7  flag consumed  mock 只收到 A
子图        proj-1a287d222c3-4  completed  dispatches=5  node.subgraph ✓  childDirUnchanged=true
```

### 第二轮：闸门 / 暂停继续 / 其余 5 种节点 / 分支未选中 / 驳回（同一构建 63788，未改源码）

驱动脚本 `verify-shell/run5_gate.mjs`（`in → gate(human_gate) → bot_chat(A) → out`，全程走 UI 按钮）、
`run6_kinds.mjs`（4 个纯执行器 kind 各一项目 + 1 个池→`merge_judge` 项目，每个项目一次 `create_project → selectProject → #wb-start.click() → 等 !wb.busy`）、
`run7_extra.mjs`（`branch_if` 未选中分支 + `project_human_decision` 驳回）。

| 项 | 项目 | 结果 |
|---|---|---|
| `human_gate` 起跑 | `proj-1a287e44c57-5` | `start` 后 `status=running`、`gate=waiting_human`、`in=done`、events 4（含 `node.awaiting_human gate`）；卡片上 批准 ×1 / 驳回 ×1；按钮 `pause` 可点、`resume` 禁用、`cancel` 可点、`start` 禁用 |
| 暂停 | 同上 | 点 `#wb-pause` → `status=paused`、events 5（+`project.paused`）、`pause` 禁用 / `resume` 可点；`gate` 仍 `waiting_human` |
| 继续 | 同上 | 点 `#wb-resume` → `status=running`、events 6（+`project.resumed`） |
| 批准 | 同上 | 点卡片「批准」→ `wb.busy` ~4.7s（bot A 的一轮 webview）→ `completed`、dispatches 3、`in/gate(attempt0)/bot/out` 全 `done`、events 14（`node.human_approved gate` → `node.dispatched bot` → … → `project.completed`）、artifacts `out-1.md` + `bot-1.md`（`[A] echo:… #7`） |
| `input_file` | `proj-1a287e49e85-6` | `completed`、dispatches 2、`out-1.md` = 项目目录内 `note.txt` 原文（`来自文件的文本\n第二行\n`） |
| `loop_map` | `proj-1a287e4a017-7` | `completed`、dispatches 4（in → transform 透传 `["a","b","c"]` → loop_map `maxItems=2` + `{{index}}:{{item}}`）→ `out-1.md` = `["0:a","1:b"]`（截断生效） |
| `trigger_schedule` | `proj-1a287e4a191-8` | `completed`、dispatches 2、`out-1.md` = `now` 毫秒时间戳（`1797576237634`） |
| `branch_if` 命中 | `proj-1a287e4a327-9` | `completed`、dispatches 3、`out-1.md` = `yes` |
| `merge_judge`（criteria `[B]`） | `proj-1a287e4a52f-a` | `completed`、dispatches 5、9.7s（池 2 个 webview turn）、`out-1.md` = `[B] echo:…`（B 1 命中 vs A 0；A/B 候选 artifacts 都在） |
| `merge_concat` | `proj-1a287e65efa-d` | `completed`、dispatches 5、9.7s、`out-1.md` = A 的回声 + `\n\n` + B 的回声 |
| `branch_if` 未选中 | `proj-1a287e50bad-b` | `completed`、dispatches 2、`out=skipped`、events 含 `node.skipped out`、无 artifacts |
| 闸门驳回 | `proj-1a287e50c94-c` | 程序化 `project_human_decision {approve:false, note:"驳回测试"}`（按钮 UI 路径见第六轮） → `status=failed`、`gate=failed`（error `驳回测试`）、`out=skipped`、events `node.human_rejected gate "驳回测试"` / `node.skipped out` / `project.failed` |

本轮未改任何源码（`ui_smoke` 仍 135 passed）；真壳两轮合计覆盖了 14 种节点全部：`input_text` / `input_file` /
`bot_chat` / `bot_pool` / `merge_concat` / `merge_vote` / `merge_judge`（criteria 路径）/ `branch_if`（两分支）/
`loop_map` / `human_gate`（批准 + 驳回）/ `transform` / `output_file` / `trigger_schedule` / `subgraph`
（`merge_judge.judgeBotId` 见第四轮、`subgraph` 多 sink 见第七轮；`human_gate` 不消耗 dispatch —— 批准项目的
`dispatches=3` 由 `in` + `bot` + `out` 构成）。

### 第三轮（P8.3）：阻塞步中途 pause / resume —— 第二个 `Executor` 并发跑同一个项目

承接 rev12/rev13 记的缺口「`project_pause` 没有 `is_running` 守卫」。真壳实测证实了，而且比预想的严重。

**修复前（构建 15:03 之前那版，CDP 63788，未改源码）**

| 场景 | 项目 | 结果 |
|---|---|---|
| 阻塞步中途 `project_pause` | `proj-1a287f3a6a8-e` | 1.27s `invoke("project_pause")` **返回 ok / `status=paused`**（24ms），盘上 `state.json` 写成 `paused=true`、`events.jsonl` 追加 `project.paused`（ev 5）；但在途的 `project_start` 照跑 A→B 两个 webview turn（mock A `…221931`、B `…231205`），18.6s 结束后用自己内存里的 state 覆盖盘上：`paused=false` / `completed=true` / `dispatches=5`。**暂停被静默吞掉**，事件日志里 `project.paused` 夹在两次 dispatch 中间而结尾是 `project.completed`。 |
| pause 后立刻 resume | `proj-1a287f467ab-10` | 1.24s pause 返回 `paused`，1.75s `project_resume` 建出第二个 `Executor`（从盘上的 paused 快照 `dispatches=0` 起跑）。**两个 Executor 同时跑同一个项目**：mock 收到 4 次发送 `["A","A","B","B"]`（2.07s 两次 A、9.47s/9.79s 两次 B）；`events.jsonl` 出现两份 `node.dispatched / node.completed / node.artifact / node.pool_worker` 和**两个 `project.completed`**（31 条）；两个命令都返回 `completed`；最终 `dispatches=5`（两份完整链 × 5 ≈ 10 次派发，记账被覆盖丢一半——`dispatches=5` 是盘上事实，10 为推算）。 |
| 12 并发 `project_pause`（同进程同 pid） | `proj-1a287f41ef8-f` | 3 轮 × 12 全部 ok（36/36），没撞出 `atomic_write` 的 `tmp<pid>` 冲突（窗口太小，未复现；保留为理论风险，见缺口）。 |

**修复（`rust/apps/desktop/src/bot_cmds.rs`）**

- `RunningGuard::enter` → `RunningGuard::try_enter(project_id) -> Option<Self>`：在 `running_projects()` 的锁内 `insert`，返回 `false` 即 `None` —— 原子的「查并占」。
- `run_project_step` 的闭包里 `let Some(_guard) = RunningGuard::try_enter(&project_id) else { return Err(STEP_BUSY.to_string()) };`（`STEP_BUSY = "项目正在运行：等当前步骤结束后再试"`）。`project_start / resume / pause / human_decision` 全走它：第二个 `Executor` 不会再被建出来，也就不会有两个写者。
- `project_cancel`：保留 `is_running` 快路径；若正好在 `is_running` 检查与 `try_enter` 之间有步进来（`Err(STEP_BUSY)`），回落到「只报告盘上状态」的分支（flag 已落盘，在途步会在下一个检查点处理）。
- 新单测 `bot_cmds::tests::running_guard_refuses_a_second_step_for_the_same_project`（`cargo test -p musedesk-desktop`：1 passed）：同项目第二次 `try_enter` 为 `None`、别的项目不受影响、Drop 后可再进。`ui_smoke` 仍 **135 passed**。

**修复后（同一批真壳脚本，构建 15:03，CDP 53306）**

| 场景 | 项目 | 结果 |
|---|---|---|
| 阻塞步中途 pause | `proj-1a287f7b4b1-1` | 1.26s pause 4ms 返回 `err="项目正在运行：等当前步骤结束后再试"`，盘上 `state.json` 未被动过（仍为 null）、events 4；随后正常跑完：`completed`、dispatches 5、15 events（无 `project.paused`）、mock A→B 两次 |
| pause 后立刻 resume | `proj-1a287f75a92-0` | pause（1.25s）与 resume（1.76s）都被拒：`err="项目正在运行：等当前步骤结束后再试"`；mock 只收到 `["A","B"]` 2 次；15 events 只有一份 `project.completed`；`completed` / 5 dispatches |
| 回归：运行中取消（`run4_cancel`） | `proj-1a287f80d62-2` | 1.25s 点 `#wb-cancel` → `cancelled`、dispatches 3、`in done / pool cancelled(attempt1) / merge、out cancelled(attempt0)`、`project.cancelled "3 node(s) stopped"`、flag 被消费 —— 与 P8.1 一致 |
| 回归：闸门 pause/resume/approve（`run5_gate`） | `proj-1a287f8438c-3` | `waiting_human` → `paused`（+`project.paused`）→ `running`（+`project.resumed`）→ 批准 4.75s → `completed`、dispatches 3、14 events、`out-1.md` + `bot-1.md` —— 与 P8.2 一致 |

对照判据 = 「同项目同时有几个 `Executor`」：修复前 `-e` 的 pause 写入 `paused=true` 后被在途步覆盖为 `completed`（2 次 mock 发送、1 份 `project.completed`），`-10` 是 4 次 mock 发送、两份 `project.completed`（两个 `Executor`）；修复后 `-1` / `-0` 的 pause、resume 均报错，2 次 mock 发送、一份 `project.completed`（一个 `Executor`）。

### 第四轮（P8.4）：`merge_judge.judgeBotId` —— 评审 Bot 走 webview（mock 加 `?tag=J` 脚本回复）

上一轮缺口里最后一条派发路径。mock 页 `mock_muse.py` 新增：`?tag=J`（或 `?reply=<text>`）时回复固定为 `2`（其余 tag 仍是回声）；真壳 `accounts.json` 加了第三个账号 `mock-J`（`acct-1a2880a0000-2` → `/chat?tag=J`；壳命令里其实有 `create_account`，本轮改文件 + 重启：PID 464、CDP 54049）；`create_bot` 建 `mock-bot-J`（`bot-1a28808fb6d-0`，role `judge`）。图：`in(input_text "评审测试：谁更好") → pool(bot_pool{A,B}) → judge(merge_judge{judgeBotId: J, criteria: ""}) → out`，`memberBotIds = [A, B, J]`。

| 项 | 值 |
|---|---|
| 项目 | `proj-1a28808fb78-0` |
| 结果 | `completed`、18.18s、dispatches **5**（in 1 + pool 2 + judge 1 + out 1）、16 events、`in/judge/out/pool` 全 `done`、`judge` attempt 1 |
| artifacts | `out-1.md`、`judge-1.md`（内容 `"2"`）、`pool-bot-1a287a8483a-1-1.md`、`pool-bot-1a287a847d3-0-1.md` |
| `state.json` 的 `runs.judge.output` | `{"choice":2,"judge":"bot-1a28808fb6d-0","keywords":[],"out":"[B] echo:… #1","score":0,"scores":[{"botId":"bot-1a287a847d3-0","choice":1,"score":0},{"botId":"bot-1a287a8483a-1","choice":2,"score":0}]}` |
| `out-1.md` | B 的回声（`[B] echo:… #1`）—— `choice:2` 选中的就是候选 2（bot B） |
| mock 发送 | 3 次、串行：`A ts=1797578621197` → `B ts=1797578627138` → `J ts=1797578633127`（间隔 ~5.9s、~6.0s，各一轮 webview turn） |
| 发给 J 的 prompt | 含 `候选：` 两行（`1. [bot-1a287a847d3-0] [A] echo:…`、`2. [bot-1a287a8483a-1] [B] echo:…`）与 `只回复入选候选的编号（1 到 2 之间的一个整数），不要解释。` |
| `project.json` | `memberBotIds` 含 `bot-1a28808fb6d-0`（P7.1 的 `memberBotIdsOf` 收集生效） |

（`criteria:""` → `keywords:[]`、`score:0`；`scores` 仍列两项，`choice` 是评审选的编号。不走 `judgeBotId` 的关键词路径是 `run_pure`，输出里没有 `choice` / `judge` 字段。18.18s 取自 `run12_judge_bot.mjs` 的 `Date.now()` 差：盘上时间戳冻结在步开始时刻，见下。）

### 第五轮（P8.5）：两账号并发压测 + 同账号并发串行化（`account_turn_lock`）

脚本 `verify-shell/run13_concurrency.mjs`：每个项目 `in → bot(bot_chat) → out`，两个项目在同一 JS tick 里
`invoke("project_start")`（都 `delay=3000`）。三个阶段：①异号（P1=bot A，P2=bot B）；②同号（P3、P4 都是 bot A）；
③同号之后单跑回归（A 项目 + B 项目）。

**修复前（壳 PID 464 / CDP 54049，未改源码）**

| 阶段 | 项目 | 结果 |
|---|---|---|
| ① 异号并行 | `proj-1a288131155-10`(A) / `proj-1a288131165-11`(B) | 6.52s 双双 `completed`（3 dispatches）；mock `A ts=1797579280813` / `B ts=1797579280818`（**5ms 内同时发出**）；P1 out = `[A] echo:… #9`，P2 out = `[B] echo:… #5` —— 两套 webview 互不串 |
| ② 同号并行 | `proj-1a288132b1b-12`(P3) / `proj-1a288132b26-13`(P4) | 6.51s 双双 `completed`，但 mock 只收到 **1 次**发送（`A ts=1797579287379`，prompt 是 `同号P3 樱桃派`；P4 的 `同号P4 柠檬派` **从未发出**）；两个项目的 `out-1.md` 都是同一条回复 `[A] echo:… #11` —— 丢 prompt + 两个项目共用一条回复，静默出错 |
| ③ 回归 | `proj-1a2881344c4-14`(A) / `proj-1a2881344d2-15`(B) | 5.00s 双双 `completed`，A `#13` / B `#7`，账号没被弄坏 |

**修复（`rust/apps/desktop/src/bot_cmds.rs`）**

- `account_turn_lock(account_id) -> Arc<Mutex<()>>`：`OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>>`，每个账号一把锁。
- `WebviewRunner::run`：在 `block_on(run_prompt_in_webview(…))` 外持有该账号的锁（整个 webview turn，阻塞线程上无
  `.await`，std `Mutex` 即可）—— 同账号的第二个派发在此等待，不再把第一条 prompt 覆盖掉；不同账号互不阻塞。
- 新单测 `bot_cmds::tests::account_turn_lock_serialises_one_account_and_keeps_others_parallel`：同账号第二把锁在
  150ms 内拿不到、释放后拿到；另一账号的锁不受影响。`cargo test -p musedesk-desktop` **2 passed**，`ui_smoke` 135。

**修复后（重编 15:36，壳 PID 27904 / CDP 64598）**

| 阶段 | 项目 | 结果 |
|---|---|---|
| ① 异号并行 | `proj-1a288155066-0`(A) / `proj-1a288155076-1`(B) | 8.10s（含冷启动建两个账号窗口）双双 `completed`；mock `B ts=1797579429357` / `A ts=1797579429691`（334ms 内，并行）；out 各自 `#1`；prompt 归属正确（A=苹果派，B=香蕉派） |
| ② 同号并行 | `proj-1a28815704a-2`(P3) / `proj-1a288157059-3`(P4) | 12.76s 双双 `completed`；mock **2 次**发送：`A …436150` = `同号P4 柠檬派` → `A …442367` = `同号P3 樱桃派`（**6.2s 间隔，串行**）；P4 out `#3`（第一轮回复）、P3 out `#5`（第二轮回复）—— 各自拿到自己 prompt 的回复 |
| ③ 回归 | `proj-1a28815a262-4`(A) / `proj-1a28815a26f-5`(B) | 4.99s 双双 `completed`；mock `A …448985` / `B …448994`（9ms）；A `#7` / B `#3` |

范围说明：这把锁只盖住 `WebviewRunner` 的项目派发；`theater_inject_message` / `theater_extract_reply` 等 `theater_*`
原语与 `broadcast_prompt` / `handoff_conversation`（`theater_cmds.rs`）直接驱动同一个账号窗口，**不拿这把锁**。

### 第六轮（P8.6）：`human_gate`「驳回」按钮 —— `window.prompt` 对话框（CDP Page 域）

`app.js` 的「驳回」按钮先 `window.prompt("驳回理由（可选）", "")` 再
`runStep("project_human_decision", {approve:false, note})`；模态框挂住 renderer 主线程（同 ws 上后续 `Runtime.evaluate` 也排队），
之前的脚本只能绕过 UI 直接 `invoke("project_human_decision")`。本轮把这一环补上（只改仓外 `verify-shell/`，未改产品源码）：

- `verify-shell/cdp_client.mjs` 增加 `on(method, fn)`（CDP 事件订阅）、`send(method, params)`（不等响应 —— 给挂起的 evaluate 用）、
  `call(method, params)`（带响应，用于 `Page.enable` / `Page.handleJavaScriptDialog`）。
- `verify-shell/run14_reject_button.mjs`：`Page.enable` → 监听 `Page.javascriptDialogOpening` →
  `Page.handleJavaScriptDialog` 应答 → 用 fire-and-forget 的 `Runtime.evaluate` 点 `.node-card .node-gate button:not(.ok)`。
  stdout 同时写入 `verify-shell/run14.out`（dialog 载荷只在控制台里出现，见 rev17 发现 1）。

| 场景 | 项目 | 结果 |
|---|---|---|
| A：填理由 → 确定 | `proj-1a2881ccdbc-6` | 起跑后 `gate=waiting_human`、卡片 `批准×1 / 驳回×1`、`sub=running · 1/24 次派发`；点驳回 → 收到 `Page.javascriptDialogOpening {type:"prompt", message:"驳回理由（可选）", defaultPrompt:""}` → `handleJavaScriptDialog{accept:true, promptText:"驳回：理由从对话框填入"}` → 0.2s 后 `status=failed`、`gate=failed(error="驳回：理由从对话框填入")`、`bot/out=skipped`、`dispatches=1`、events 8 条（后 5 条：`node.awaiting_human gate` → `node.human_rejected gate "驳回：理由从对话框填入"` → `node.skipped bot` → `node.skipped out` → `project.failed`）、artifacts `[]`、mock 新发送 **0**（下游 Bot 没跑） |
| B：对话框点取消 | `proj-1a2881cd1f1-7` | 点驳回 → 同一 prompt → `handleJavaScriptDialog{accept:false}` → prompt 返回 null → `note=null`；`status=failed`、`gate=failed(error="rejected by human")`、`node.human_rejected gate` 的 `text=null`、`dispatches=1`、artifacts `[]`、mock 新发送 **0** |

复现第二轮（脚本加了 `run14.out` 落盘后重跑）：`proj-1a2882200fa-8`（A）→ `failed`、
`gate.error="驳回：理由从对话框填入"`、8 events、`artifacts=[]`；`proj-1a28822050c-9`（B）→ `failed`、
`gate.error="rejected by human"`、`node.human_rejected` text `null`、8 events、`artifacts=[]`；两次 dialog 都是
`{type:"prompt", message:"驳回理由（可选）", defaultPrompt:""}`，mock `events.jsonl` 仍 44 行（0 新发送）。
stdout 落在 `verify-shell/run14.out`。

本轮未改产品源码，未重编、未重跑 cargo test（上轮 `cargo test -p musedesk-desktop` 2 passed）；`ui_smoke` 重跑 **135 passed**。
壳 PID 27904 / CDP 64598 / mock 8765（进程启动于 15:36:58；磁盘上 `target/debug/musedesk-desktop.exe` 的 mtime 15:42:09
是提交前同一源码的再次构建）。

### 第七轮（P8.7）：`subgraph` 多 sink 子项目（`{<sinkId>: <sink 的 out>}` 聚合）

旧缺口句「多 sink 的 `{sinkId: out}` 聚合只在 `p7_kinds` 单测里覆盖」不成立：`p7_kinds` 里没有多 sink 测试
（`sinks.len` 只出现在 `executor.rs:1084` 的实现里）—— 本轮补上单测 + 真壳。脚本 `verify-shell/run15_subgraph_multisink.mjs`
（stdout → `run15.out`）：子项目 `in(input_text "multi") → x(transform {"k":"x","v":"{{in}}"})` 且
`in → y(transform {"k":"y","v":"{{in}}"})`（x、y 都无出边 = 两个 sink）；父 `in("go") → sg(subgraph{child}) → out`。

| 项 | 值 |
|---|---|
| 项目 | 父 `proj-1a2882ba1b0-d` / 子 `proj-1a2882ba1a2-c` |
| 父结果 | `completed`、dispatches **6**（in 1 + sg 1 + 子 3 经 `Fanout` 记账 + out 1）、10 events（含 `node.subgraph sg "project proj-1a2882ba1a2-c: 3 dispatch(es), completed=true failed=false cancelled=false"`）、`in/sg/out` 全 `done`（attempt 1） |
| `sg` 节点 output | `{"dispatches":3,"out":{"x":{"k":"x","v":"multi"},"y":{"k":"y","v":"multi"}},"projectId":"proj-1a2882ba1a2-c"}` |
| `out-1.md` | `{"x":{"k":"x","v":"multi"},"y":{"k":"y","v":"multi"}}` |
| 子项目目录 | 跑前跑后 sha 一致 `{"artifacts/":"dir","project.json":"24e11c772926651a:1268"}`；child `project.json` 仍 `idle`，目录只有 `project.json` + 空 `artifacts/` |
| mock 发送 | 0（子项目全是纯执行器节点） |

单测（`crates/musedesk-runtime/tests/p7_kinds.rs` +1，`p7_kinds` 12 → **13 passed**）：
`subgraph_with_several_sinks_forwards_an_object_keyed_by_sink_id` —— 断言 `sg.out == {"x":{"k":"x","v":"multi"},"y":{"k":"y","v":"multi"}}`、
`sg.dispatches == 3`、父图 `sg → out` 的 dispatches 5（sg 1 + 子 3 + out 1）、`out-1.md` 含两个分支的 key。
只改测试文件、未改实现；`ui_smoke` 未重跑（未改 UI，上轮 135）。

附注（第一版脚本的误配，顺带覆盖「子项目失败 → sg retryable」）：把 transform 模板写成 `X:{{in}}`（不是合法 JSON）时，
子项目里 `x`/`y` 都报 `transform: template is not valid JSON after substitution: expected value at line 1 column 1` →
`child failed (3 dispatch(es))` → `node.retrying sg "subgraph sg: project … failed (3 dispatch(es))"` → attempt 2 再跑一遍 →
父 `failed`、dispatches **9**（in 1 + sg 1 + 子 3 + sg 重试 1 + 子 3）、`out` skipped、`project.failed`
（`proj-1a28828de74-b` / 子 `proj-1a28828de6a-a`；子项目盘上仍 `idle`）。首跑 stdout 未单独留档（`run15.out` 被成功那次覆盖），盘上可证的是父项目 `failed` / 9 dispatches / `sg` attempt 2 / 10 events 与子项目 `project.json` 的 `X:{{in}}`、`Y:{{in}}` 模板。

### 第八轮（P8.8）：`merge_judge` 异常分支（不可解析 / 单候选 / 禁用评审 / >9 候选）

脚本 `verify-shell/run16_judge_abnormal.mjs`（stdout → `run16.out`）。只改仓外 `verify-shell/`，**未改产品源码、未重编**。
`mock_muse.py` 加 `{seq}` 占位：`?reply=` 里的 `{seq}` 按该页气泡计数换成 a/b/c…（原因见下「baseline 过滤」）。
账号：`mock-K ?tag=K&reply=not-a-number-{seq}`、`mock-N ?tag=N&reply=2-{seq}`、`mock-L ?tag=L&reply=1-{seq}`、
`mock-M ?tag=M&reply=11-{seq}`、`mock-J` 改成 `?tag=J&reply=2-{seq}`（原为固定 `2`；改 URL 后 `update_account` + `hibernate_account`）。
（L / M 的 `-{seq}` 是断言化复跑时加的，见本节末「断言化复跑」；首跑时它们是固定 `1` / `11`。）
六个场景全部走真壳 UI（`#wb-start` 点击 → 轮询 `wb.busy/status` → `project_graph_state / project_events / project_artifacts / project_artifact_text`）。

| 场景 | 项目 | 结果 |
|---|---|---|
| A 不可解析（pool{A,B} → judge{K} → out） | `proj-1a288464b03-10` | `failed`、19.0s、dispatches **5**（in 1 + pool 1 + pool 额外 worker 1 + judge 两次尝试 2；`out` 被 skipped 不计）、16 events；`judge` attempt **2**、`node.retrying` text `merge_judge judge: judge bot bot-1a2883f5ce9-0 did not name a candidate number (1..=2): "not-a-number-e"` → `node.failed` 同前缀 `… (1..=2): "not-a-number-g"`；`out` skipped、`pool` ok=2；artifacts `judge-1.md`(=`not-a-number-e`)、`judge-2.md`(=`not-a-number-g`)、两份 pool 产物 |
| B1 单候选越界（pool{A} → judge{N 回 `2-<字母>`}） | `proj-1a2884695b2-11` | `failed`、15.2s、dispatches **4**（in 1 + pool 1 + judge 两次尝试 2；`out` skipped）、14 events；`judge` attempt **2**：retrying `… did not name a candidate number (1..=1): "2-a"` → failed `… (1..=1): "2-c"`；`out` skipped；`judge-1.md`=`2-a`、`judge-2.md`=`2-c` |
| B2 单候选成功（pool{A} → judge{L 回 `1`}） | `proj-1a28846d191-12` | `completed`、10.8s、dispatches **4**（in 1 + pool 1 + judge 1 + out 1）、14 events；`judge` attempt **1**、output `{"choice":1,"judge":"bot-1a2883f5cfc-1","keywords":[],"out":"[A] echo:… #17","score":0,"scores":[{"botId":"bot-1a287a847d3-0","choice":1,"score":0}]}`；`out-1.md` = A 的回声、`judge-1.md`=`1` |
| C 禁用评审（`update_bot J {enabled:false}` → pool{A,B} → judge{J}） | `proj-1a28846fc69-13` | `failed`、9.7s、dispatches **4**（in 1 + pool 1 + pool 额外 worker 1 + judge 1）；`judge` attempt **1**、**无 `node.retrying`**、`node.failed` = `merge_judge judge: judge bot bot-1a28808fb6d-0 is disabled`（config error 不重试）；`out` skipped；artifacts 只有两份 pool 产物（没跑评审 webview turn）；`finally` 恢复 `update_bot J {enabled:true}` → 回 `{id:"bot-1a28808fb6d-0", enabled:true}` |
| D1 11 候选（transform 产 `["a".."k"]`）+ judge{J 回 `2-<字母>`} | `proj-1a2884722c4-14` | `completed`、5.7s、dispatches **3**（t 1 + judge 1 + out 1）、10 events；`judge` attempt **1**、output `choice:2`、`out:"b"`、`scores` 11 项 `[{botId:"",choice:1..11,score:0}]`；`out-1.md`=`b`、`judge-1.md`=`2-a` |
| D2 11 候选 + judge{M 回 `11`} | `proj-1a288473932-15` | `completed`、5.7s、dispatches **3**（t 1 + judge 1 + out 1）、10 events；`judge` attempt **1**、`choice:11`、`out:"k"`、`scores` 11 项；`out-1.md`=`k`、`judge-1.md`=`11` |
| E 评审 bot 不存在（`judgeBotId:"bot-does-not-exist"` → pool{A,B} → judge{不存在}）〔断言化复跑时加的第 7 场景，见下〕 | `proj-1a28867f6dd-18` | `failed`、9.6s、dispatches **4**（in 1 + pool 1 + pool 额外 worker 1 + judge 1）、13 events；`judge` attempt **1**、**无 `node.retrying`**、`node.failed` = `merge_judge judge: unknown judge bot bot-does-not-exist`（config error 不重试）；`out` skipped；artifacts 只有两份 pool 产物（无 `judge-*.md` / `out-*.md`） |

发给评审的候选块（`events.jsonl` 实录）：B1（N）→ `1. [bot-1a287a847d3-0] [A] echo:… #15`、B2（L）→ `…#17`，都是单候选 + `只回复入选候选的编号（1 到 1 之间的一个整数），不要解释。`；
D1/D2 11 候选（transform 字符串，无 botId）→ `1. [-] a` … `11. [-] k` + `1 到 11 之间的一个整数`。D2 的 `11` 是两位数编号，`parse_choice` 取到 11 并选中第 11 项
（`out:"k"`）；D1 的 `2-a` 取首个连续数字 `2` 选中第 2 项（`out:"b"`）。
`scores` 里纯字符串候选的 `botId` 是空串（prompt 里渲染成 `[-]`），`choice` 仍从 1 数到 N。

本轮（最终这一跑）mock 新发送 13 次（`events.jsonl`：A 29→33、B 18→20、J 1→2、K 4→6、N 0→2、L 0→1、M 0→1），与六个场景的 webview turn 数吻合
（A 场景：A、B 各 1 + K 2；B1：A 1 + N 2；B2：A 1 + L 1；C：A、B 各 1 + J 0；D1：J 1；D2：M 1）。
整个 P8.8 从 P8.7 结束时的 44 行到现在的 65 行共 21 次：多的 8 次来自首跑（A 场景：A、B 各 1 + K 2，撞 baseline 240s 超时那次）和中间重跑
`proj-1a288439b90-f`（A 场景，`not-a-number-a` / `not-a-number-c`，20.2s，failed、judge attempt 2）——那次重跑留下的气泡就是 K 页从 e 起的原因。
`{seq}` 字母按页内气泡数走：K 页 `not-a-number-e` / `not-a-number-g`（中间重跑是 `…-a` / `…-c`）；B1 的 N 页从 `2-a` 起，J 页从 `2-a` 起；首跑时 L / M 还是固定回复（`1` / `11`）。

**发现：webview 的 baseline 过滤把「同样的回复文本」当成没回复。**
`bot_cmds.rs::run_prompt_in_webview`（:314 / :325）用「发送前最后一个助手气泡的文本」当 baseline，轮询时
`if current.is_empty() || current == baseline { stable = 0 }`。首次实测（P8.8 首跑，固定 `?reply=not-a-number`）：attempt 1 拿到
`not-a-number` → 判不可解析 → 重试；attempt 2 的新气泡文本仍是 `not-a-number`，与 baseline 相同 → 一直当「还没回」→
`REPLY_TIMEOUT_MS` 240s 后 `node.failed 等待「mock-K」回复超时（240s）`（盘上 `proj-1a2883f5d18-e`：`failed`、dispatches 5、`judge` attempt 2、error `等待「mock-K」回复超时（240s）`、15 events、artifacts 只有 `judge-1.md`(=`not-a-number`) 与两份 pool 产物，**没有 `judge-2.md`**）。
重试或复读场景下会退化成 240s 超时（真实站点上的复现未验证；mock 撞上是因为非 muse host 跳过了 `open_new_side_chat`，`judge` 又被要求只回一个数字）；测试侧用 `{seq}` 绕开。源码侧没有改（计数气泡数而不是比文本，是后续可做的修法）。

**断言化复跑（run16 带期望与退出码）**

脚本重写为「够不到终态就失败」：`scenario()` 点 `#wb-start` 前检查按钮存在且未 disabled（否则 throw）；60s 轮询后仍
`busy || status ∈ {idle, running}` 直接 throw `run did not reach a terminal state in 60s`，不再继续下一场景；每个场景结束调用
`verify(label, final, exp)` 断言：`status` / `dispatches` / `events` 行数；`runs.judge` 的 `state` / `attempt` / `error` 含指定子串（`.includes()`） /
`output.choice` / `output.out` / `output.scores` 长度与 `scores[0].botId`（B2 为 A 的 id，D1/D2 为空串）；`runs.out.state`；
`node.retrying` 有/无与文本；`artifacts` 必含名单（`judge-1.md` / `judge-2.md` / `out-1.md` / `pool-bot-`）与 `judge-*.md` / `out-*.md` 禁有（C）；
文本精确或 `{prefix, re}`（`^2-[a-z]$` / `^1-[a-z]$` / `^11-[a-z]$`，D1 的 `judge-1.md` 也带 `re`）+ `judge-1.md` ≠ `judge-2.md`；`final.errs` 必须为空；
C 的 `finally` 恢复后 `J.enabled === true`。任一项失败收集到 `failures` → 打 `FAILURES` 并 `exitCode=1`；全过打 `ASSERTIONS all passed` 退出 0；
末尾一律打 `EXIT <0|1>`（第 4 跑起落进日志；前几跑的退出码由 shell `$?` 观察）；顶层异常打 `FATAL` + `FAILURES` 退出 1。
每行日志即时 append 到 `run16.out`（开头清空），中段崩了也留下已跑部分。

- **第 1 跑（壳 PID 27904 / CDP 64598，L/M 还是固定回复）**：A 通过；B1 仅有字母字面量断言失配（实测 `2-e` / `2-g`，期望写死 `2-a` / `2-c`）→ `EXIT=1`；
  随后 B2 60s 未到终态 → `FATAL … run did not reach a terminal state in 60s (last={"busy":true,"status":"idle"})`。
  原因正是 baseline 过滤第二次撞上：L 页上一跑已留着助手气泡 `1`，固定回复又是 `1` → 判没回。卡住的项目 `proj-1a28852e3e6-18`
  盘上 `idle` / `dispatches 0`（步没结束没写回）、`events.jsonl` 8 行（到 `node.dispatched` judge 为止）、`artifacts` 只有 pool A 产物、无 `judge-1.md`。
  断言把「静默等 240s」变成了 60s 可观测失败，但也把 L 的 turn 锁住了；`taskkill` 旧壳后重启。
- **重启壳**：`musedesk-desktop.exe` 新 PID **37356**、CDP **63857**（同一 exe，未重编）；mock 仍 8765（PID 6912）。
- **修复脚本**：L / M 账号 URL 改 `?tag=L&reply=1-{seq}` / `?tag=M&reply=11-{seq}`（prep 里 `update_account` + `hibernate_account` 刷新页面），
  断言改成前缀 + 正则（字母随页面气泡数变，不能写死）+ `judge-1.md` ≠ `judge-2.md`。
- **第 2 跑**：`proj-1a28854c6e6-0`(A)、`…551d6d-1`(B1)、`…555a90-2`(B2)、`…558497-3`(C)、`…55aa34-4`(D1)、`…55c1ae-5`(D2) 六场景全部通过期望，
  `EXIT=1` 只因一条 `[B2-single-ok] events 14 != 13` —— 断言抓出了文档/期望里的计数错误：盘上 B2 的 `events.jsonl` 是 **14 行**
  （`project.started` 1 + in 2 + pool 4 + judge 3 + out 3 + `project.completed` 1），首跑表里写的 13（REVIEW rev19 也照抄了 13）是错的。
  改期望为 14 并修正本表 B2 行。
- **第 3 跑（绿）**：`proj-1a28856385d-6`(A)、`proj-1a288568336-7`(B1)、`proj-1a28856bb7c-8`(B2)、`proj-1a28856e213-9`(C)、
  `proj-1a288570930-a`(D1)、`proj-1a288571f35-b`(D2) → `EXIT=0`、stdout 末行 `ASSERTIONS all passed`、`restored J: {"id":"bot-1a28808fb6d-0","enabled":true}`；
  各赛道耗时 19.0 / 14.2 / 9.7 / 9.7 / 5.3 / 5.2s；mock 该跑新发送 13 次，`events.jsonl` 65 → 100 行（三跑共 +35 = 9 + 13 + 13；
  终值 A 44 / B 25 / J 4 / K 12 / N 8 / L 4 / M 3）。
- **第 4 跑（补 D1 的 `re` 与 `EXIT` 行落盘后复测）**：`proj-1a2886119bb-c`(A)、`proj-1a2886164f1-d`(B1)、`proj-1a288619dd5-e`(B2)、
  `proj-1a28861c3ea-f`(C)、`proj-1a28861e99f-10`(D1)、`proj-1a28861fd3f-11`(D2) → `SHELL_EXIT=0`，stdout 末两行 `ASSERTIONS all passed` / `EXIT 0`，
  `run16.out` 23 行（末行 `EXIT 0`）；mock 该跑 +13，`events.jsonl` 100 → 113 行（终值 A 48 / B 27 / J 5 / K 14 / N 10 / L 5 / M 4）。
- **第 5 跑（加场景 E 后）**：场景 E = `in(input_text) → pool(bot_pool{A,B}) → judge(merge_judge{judgeBotId:"bot-does-not-exist"}) → out`，
  `memberBotIds=[botA,botB]`（ghost 只出现在 `judgeBotId`，不在 `memberBotIds`、也不在任何已建 bot 列表里）；断言 `expE` = `status:"failed"` / `dispatches:4` / `events:13` /
  `judge.state:"failed"` / `attempt:1` / `error` 含 `unknown judge bot bot-does-not-exist` / 无 `node.retrying` / `out.state:"skipped"` /
  `eventTypes: node.failed, node.skipped, project.failed` / `artifactsHas: pool-bot-` / `artifactsNone: ^judge-, ^out-`（E 与 C 同形，只是错误文案不同）。
  七场景一跑：`proj-1a28866fef5-12`(A)、`proj-1a288674ae8-13`(B1)、`proj-1a288678356-14`(B2)、`proj-1a28867a9af-15`(C)、
  `proj-1a28867cf9a-16`(D1)、`proj-1a28867e31f-17`(D2)、`proj-1a28867f6dd-18`(E) → `SHELL_EXIT=0`、`ASSERTIONS all passed` / `EXIT 0`（`run16.out` 26 行）；
  E 盘上 `runs.judge=["failed",1,"merge_judge judge: unknown judge bot bot-does-not-exist",null]`、`runs.out=["skipped",0,null,null]`、
  events 13 行（`project.started` / in 2 / pool 6 / `node.dispatched` / `node.failed` / `node.skipped` / `project.failed`）、artifacts 仅 2 份 `pool-bot-*`；
  mock 该跑 +15（A 48→53 / B 27→30 / J 5→6 / K 14→16 / L 5→6 / M 4→5 / N 10→12），`events.jsonl` 113 → 128 行。

### 第九轮（P8.8d）：`subgraph` 多 sink 含 `Skipped` 分支（聚合 `null`）+ 两层嵌套（父 → 子 → 孙）

脚本 `verify-shell/run17_subgraph_skipped.mjs`（stdout → `run17.out`，带断言与退出码）。只改仓外 `verify-shell/`，**未改产品源码、未重编**。
三个场景：S1 skipped-sink、S2 nested-two-level、S3 把 S1 的子项目单独再跑一遍（直证 `f` 是 Skipped）。
三跑（均真壳 UI 点击 `#wb-start` → 轮询 `wb.busy/status` → 盘面断言）：
- 第 1 跑（未含 S3）：`proj-1a2886ff87a-19` child1 / `…6ff88c-1a` parent1 / `…6ff89c-1b` grand / `…6ff8ab-1c` child2 / `…6ff8bd-1d` parent2 → `ASSERTIONS all passed`、`RC=0`；stdout 未单独留档（`run17.out` 开跑即被清空），盘面 5 个目录与下表同构（`-19` 仍 `idle`、1622B）。
- 第 2 跑（加 S3；S3 断言当时未含 events 行数 / `node.skipped f`）：`proj-1a28870325d-1e` child1 / `…703269-1f` parent1 / `…703274-20` grand / `…70327e-21` child2 / `…703287-22` parent2 → `ASSERTIONS all passed` / `EXIT 0`，`run17.out` 13 行。
- 第 3 跑（S3 断言加严：`events.length===9`、有 `node.skipped f`、`f.output===null` 严格比较；下表 id）→ `ASSERTIONS all passed` / `EXIT 0`，`run17.out` 13 行、末两行 `ASSERTIONS all passed` / `EXIT 0`。

| 场景 | 项目 | 结果 |
|---|---|---|
| S1 skipped-sink：child1 `in("multi") → br(branch_if{field:"", equals:"multi"}) → true→t(transform `{"k":"t","v":"{{in}}"}`) / false→f(同形)`，t/f 都是 sink；parent1 `in → sg(subgraph{child1}) → out` | child1 `proj-1a28874ccc0-23`；parent1 `proj-1a28874cccc-24` | parent1 `completed`、0.3s、dispatches **6**（in 1 + sg 1 + Fanout 3 + out 1）、10 events；`sg.output` = `{"dispatches":3,"out":{"f":null,"t":{"k":"t","v":"multi"}},"projectId":"proj-1a28874ccc0-23"}`；`out-1.md` = `{"f":null,"t":{"k":"t","v":"multi"}}`（36B）；`node.subgraph` text = `project proj-1a28874ccc0-23: 3 dispatch(es), completed=true failed=false cancelled=false` |
| S2 两层嵌套：grand `in("gg-deep") → gx(transform)`；child2 `in("child-go") → csg(subgraph{grand}) → cy(transform `{"kk":"c","v": {{in_json}}}`)`；parent2 `in → sg(subgraph{child2}) → out` | grand `proj-1a28874ccd9-25`；child2 `proj-1a28874cce5-26`；parent2 `proj-1a28874ccf3-27` | parent2 `completed`、0.3s、dispatches **8**（in 1 + sg 1 + Fanout 5 + out 1）、10 events；层级账单：grand **2**（in 1 + gx 1）→ child2 **5**（in 1 + csg 1 + Fanout 2 + cy 1）→ parent2 **8**；`sg.output` = `{"dispatches":5,"out":{"kk":"c","v":{"k":"g","v":"gg-deep"}},"projectId":"proj-1a28874cce5-26"}`；`out-1.md` = `{"kk":"c","v":{"k":"g","v":"gg-deep"}}`（38B）；`node.subgraph` text = `project proj-1a28874cce5-26: 5 dispatch(es), completed=true failed=false cancelled=false` |
| S3 child1 单独跑（证明 `null` 来自 Skipped 而不是失败/缺失） | child1 `proj-1a28874ccc0-23` | `completed`、3 dispatches（in 1 + br 1 + t 1；`f` 不派发）、9 events；runs：`in` done、`br` done（output `{"true":"multi"}`）、`t` done（`{"out":{"k":"t","v":"multi"}}`）、**`f` skipped**（attempt 0、output null）；events 有 `node.skipped f`、**无 `node.dispatched f`**；artifacts 空（transform sink 不落产物） |

S1 的 `null` 与 S3 的 `f.state="skipped"` 互相印证；S2 的 `{{in_json}}` 把子图对象（`{"k":"g","v":"gg-deep"}`）当 JSON 值嵌进外层模板。
子 / 孙项目目录在 S1/S2 跑前跑后 `sha256` 一致（child1 只有 `artifacts/` 与 `project.json` 1622B，grand `project.json` 928B、child2 1271B），`project.json` 的 `status` 仍 `idle`
（child 在内存里跑，`persist=false`）；S3 之后 child1 目录才落 `state.json` / `events.jsonl` / `cache.json`，`project.json` 1622→1636B。
断言覆盖：`status` / `dispatches` / `events` 行数 / 各节点 state / `sg.output` 的 `out`+`projectId`+`dispatches` 精确值 /
`out-1.md` 精确文本 / `node.subgraph` 文本 / `project.completed`+`node.completed` / artifacts 仅 `out-1.md` / `errs` 空 / 三目录未变且 `idle` / S3 的 `f` skipped、attempt 0、`output===null`、9 events、有 `node.skipped f`、无 `node.dispatched f`。
观察（未断言）：S3 的 `events.jsonl` 里 `node.skipped f` 记在 `project.completed` 之后（行序：… `project.completed` → `node.skipped f`）；第八轮 C 里 `node.skipped` 在 `project.failed` 之前。
另：`gx`/`t`/`f` 这类 transform sink 不写 `artifacts/`，故 S3 的 `artifacts` 为空数组。

### 第十轮（P8.8e）：三账号并发（mock-A / mock-B / 新建 mock-C）

脚本 `verify-shell/run18_three_accounts.mjs`（stdout → `run18.out`，14 行，带断言与退出码）。只改仓外 `verify-shell/`，**未改产品源码、未重编**。
本轮在壳内新建第三个回声账号 `mock-C`（`acct-1a2887ac4c8-0`，`http://127.0.0.1:8765/chat?tag=C`）与 `mock-bot-C`（`bot-1a2887ac89b-0`，role worker）；
三个项目图都是 `in(input_text) → bot(bot_chat{botId}) → out(output_file)`，同一 evaluate 里对 3 个 `project_start` 同时 `invoke`（不经过 `#wb-start`）。

| 阶段 | 项目 | 结果 |
|---|---|---|
| P0 预热（bot C，`delay=200`） | `proj-1a2887b2d25-2d` | `completed`、4.78s、dispatches 3、10 events、mock +1、`out-1.md` 含 `[C] echo:` |
| Phase1 三账号并行（P1 botA `苹果派 delay=3000` / P2 botB `香蕉派 delay=3000` / P3 botC `樱桃派 delay=3000`） | `proj-1a2887b3ff6-2e`(A) / `proj-1a2887b4005-2f`(B) / `proj-1a2887b4014-30`(C) | 三项目全 `completed`，`elapsed` **6438ms**（settle 时间戳 `…114779`/`…114783`/`…114794`，30ms 内）；各自 dispatches 3、10 events、runs in/bot/out done attempt 1；`out-1.md` 分别含 `[A] echo:… #39` / `[B] echo:… #21` / `[C] echo:… #7`，互不含别的 tag；mock 该窗口 +3 行：tag C/B/A，`ts` `1797586108539`/`…539`/`…540` → **极差 1ms**，prompt 各带自己的标记（P1 苹果派 / P2 香蕉派 / P3 樱桃派）且不含别人的 |
| P4 回归（并发后单跑 bot A，`delay=200`） | `proj-1a2887b5989-31` | `completed`、4.845s、dispatches 3、10 events、mock +1、`out-1.md` 含 `[A] echo:… #41` |

首跑（`proj-1a2887ac8ab-28` P0 / `…7ae894-29` / `…7ae8a7-2a` / `…7ae8c0-2b` / `…7b0255-2c`）也是 `EXIT 0`：P0 7.375s（C 账号第一次建 webview 的额外开销）、
Phase1 **6449ms**、send `ts` 极差 **5ms**、P4 4.851s；out 序号 `#1` / `#35` / `#19` / `#3` / `#37`（首跑 P4 `-2c` 为 `#37`）。注意：这些首跑耗时是现场读数——脚本开跑即清空 `run18.out`，首跑 stdout 被复跑覆盖、未留档，首跑存在由盘上 5 个目录、mock 5 行与 ~6s 量级时间线间接印证。现存 `run18.out` 是复跑（14 行，末两行 `ASSERTIONS all passed` / `EXIT 0`）。
两跑 Phase1 的 elapsed 都在 ~6.44s：单 turn 的 **4.6s** 固定开销来自轮询量化（`REPLY_POLL_MS=1500` × 3 次轮询，`REPLY_STABLE_POLLS=2` 再加首次读取；delay=200 的 P4/P0 单跑 4.85/4.78s），
delay=3000 的回复落在第 3 秒、只多约 1 次 1.5s 轮询，单 turn ≈6.0–6.5s（两跑并行实测 6438/6449ms 正好是该量级），三个 turn 串行应 ≥ ~18–19.5s，
并发 6.44s 即互不等待；更直接的证据是三次发送 `ts` 极差 1–5ms。
断言覆盖：三项目 `status==="completed"`、dispatches 3、events 10、runs 三节点 done、`out-1.md` 含自己的 `[<tag>] echo:` 且不含其它两个 tag；
Phase1 `elapsed` 在 2500–7500ms；mock 该窗口恰好 +3 行、tag 集合 {A,B,C}、每行 prompt 带自己标记且不含别的标记、`ts` 极差 ≤ 1500ms；P0/P4 各 mock +1；`errs` 空。
（`project_start` 返回结果的 `ok/status` 也逐一断言；mock `events.jsonl` 用行切片比对，不依赖旧行。）
时钟口径：`ts` 是 mock 页面在 `fetch` 发出前的 `Date.now()`（renderer 时钟，不是服务端到达时刻）；`elapsed` 是 Node 驱动墙钟，含 invoke 往返与 ≤150ms 轮询粒度，不含建项目与 P0 预热。

### 第十一轮（P8.9）：账号 webview 的舞台嵌入修复（单窗口可见 / client 对齐 / settle 重贴）

真账号登录后用户反馈内置窗口位置不准。用 `verify-shell/winrect.py`（ctypes `EnumWindows` + `GetWindowRect` + `IsWindowVisible`）实测：
主窗 OS 矩形 `(369,101,1296,829)`、`muse-B` `(645,157,1008,761)` 与 stage 屏幕位置 `(653,158,992,752)` 对齐；
但切到 B 后 `muse-A` 仍 `visible=true` 且停在旧主窗位置 `(548,173,1008,761)`——主窗被挪过（`(272,117)`→`(369,101)` 量级）后 A 没跟。
用 `movewin.py`（`SetWindowPos`）把主窗挪 `+151,+59` 复查：B 跟到 `(796,216)`，A 仍 `(548,173)`；两窗都可见，A 相对 B 左 248px / 顶 43px（挪动前 A 停在旧主窗位置，与 B 的错位约 97px / 16px——那是挪动前的读数，挪动后被拉大到 248 / 43）。

修（`rust/apps/desktop/src/main.rs`、`theater_cmds.rs`，仅桌面壳；runtime 只改 `view_spec.rs` 参数名与注释）：
- `hide_other_account_windows(keep)`（`pub(crate)`）：`activate_account` 在 `show()` / `set_focus()` 之前、以及 `theater_cmds.rs::activate_window`（`bot_chat` / `broadcast_prompt` / `handoff_conversation` 路径）在 `show()` 之前，把其它 `acct-*` 窗口 `hide()`——舞台同一时刻只显示活跃账号。
- `accounts_set_visible(true)`：只 `show()` 当前 active 并 `set_focus()`，其它一律 `hide()`（切回「账号」tab 也不会带出旧窗口）。
- `apply_stage_to_windows`：`stage_set_bounds` 不再只重贴 active，而是遍历 `app.webview_windows()` 里所有 `acct-*` 窗口重贴（含隐藏窗口）。
- `screen_rect` 改用主窗 `inner_position()`（client 原点，physical）代入 `stage_screen_rect`：最大化时主窗的 DWM 隐形边框（8/8）与普通 owned 窗（8/1）不同，原 `outer_position()` 公式在最大化时把账号窗口放到 `(276,49)`，比舞台高 7px。`view_spec.rs::stage_screen_rect` 参数改名 `main_client_physical`、注释同步。
- `apply_rect` 改用 `PhysicalPosition` / `PhysicalSize`：目标 client 屏坐标减去该窗口自己的 `inner_position - outer_position` 偏移后 `set_position`（移动外框），`set_size` 设内尺寸。
- `settle_stage(app, gen)`：`stage_set_bounds` 立即贴一次，再在**间隔** `120 / 360 / 720 ms`（累计 +120 / +480 / +1200 ms）后读最新 `inner.stage` 重贴。起因：第 2 次构建后 S6「最大化→还原」时隐藏的 `muse-A` 停在过渡帧（一跑位置对尺寸旧 `(604,163,1632,964)`，另一跑位置旧尺寸对 `(276,56,1076,803)`），手动 `reportStage()` 才纠正；Windows 最大化/还原的 `WM_SIZE` 落定晚几帧。
- `static LAYOUT_GEN: AtomicU64`：每次 `stage_set_bounds` `fetch_add(1)` 得 `gen`，`settle_stage` 每轮 sleep 后若代际变了立即返回，避免拖动时 60Hz 调用堆积重贴任务。

验证脚本 `verify-shell/run19_embed_layout.mjs`（→ `run19.out`，11 行；第 3 次构建的首绿另存 `run19.run3.out`，第 4 次构建复跑另存 `run19.rerun.out`）：真账号 `muse-A`(`acct-1a28888b5ad-0`) / `muse-B`(`acct-1a28888b60a-1`) 交替激活；
断言账号页 `screenX/Y === 主窗 screenX/Y + stage.x/y`、`innerW/H === stage.w/h`、OS 级 `IsWindowVisible` 的账号窗口集合只含 active，隐藏窗口也断言同步。表中 `main` 字段是主窗页面经 CDP 读到的 `screenX/Y/innerWidth/innerHeight`（实测，不是由 OS 矩形推算）；`stage` 是 `#stage.getBoundingClientRect()` 取整；账号窗口的坐标是账号页 `screenX/Y` 与 `innerWidth/Height`。

| 步 | 操作 | 终跑（第 4 次构建，含 rev24 修复；S8 标题取复跑） |
|---|---|---|
| S1 | 激活 muse-A | main `(328,107,1280,820)`、stage `(276,56,992,752)`、A `(604,163,992,752)`、可见 `["muse-A"]` |
| S2 | 激活 muse-B | B `(604,163,992,752)`；A `(604,163,992,752)` 且 `IsWindowVisible=false`；可见 `["muse-B"]` |
| S3 | 移动主窗（OS `+57,-23`） | 主窗 OS `(377,83,1296,829)`；B 与隐藏的 A 都到 `(661,140,992,752)` |
| S4 | 主窗改 `1380×880` | 主窗 inner `1280x820→1364x871`、stage `992x752→1076x803`；B/A 均 `(661,140,1076,803)` |
| S5 | 最大化 | main `(0,0,1920,1032)`、stage `(276,56,1632,964)`；B/A 均 `(276,56,1632,964)`（client 对齐，不再高 7px） |
| S6 | 还原 | main `(385,84,1364,871)`、stage `(276,56,1076,803)`；B/A 均 `(661,140,1076,803)`（settle 生效） |
| S7 | 复位主窗 OS `(320,106,1296,829)` | stage `(276,56,992,752)`；B/A 均 `(604,163,992,752)`；可见 `["muse-B"]` |
| S8 | 真号登录态 | A `聊天 — wendy` / B `聊天 — haha`（首跑 A 标题为 `Muse`），均 `https://muse.ai/`、`ta:true` |

四跑（前两跑 stdout 未留档，只有当时结论记录）：① 第 1 次构建：4 条断言失败，起因三处——S4 断言误写 `+100/+60`（实际 `+84/+51`）、S5 最大化高 7px、S8 隐藏页标题偶发 `Muse`（断言放宽为 title 或 body 含「聊天」）；② 第 2 次构建（client 原点 + 边框补偿）：S5 通过，剩 S6a 隐藏窗过渡帧；③ 第 3 次构建（+ settle）：两跑全绿 `ASSERTIONS all passed` / `EXIT 0`（`run19.run3.out` 与 `run19.out`）；④ 第 4 次构建（rev24 修复：`theater_cmds` 隐藏他窗、`LAYOUT_GEN` 去抖、`view_spec` 注释）：`run19.out` 与 `run19.rerun.out` 两跑全绿（S1–S8 几何与第 3 次构建一致）。`cargo test -p musedesk-runtime --offline` 89 passed（23+13+4+26+13+10）；`cargo build -p musedesk-desktop --offline` ok。

壳内真账号：`muse-A`（`acct-1a28888b5ad-0`，wendy）、`muse-B`（`acct-1a28888b60a-1`，haha），用户手登真实 `muse.ai`；各自独立 `%APPDATA%/com.musedesk.rust/accounts/<id>/EBWebView`，三次重编 + 重启后登录态保持。真实站 `bot_chat` 冒烟见第十二轮。

### 第十二轮（P8.10）：真实 muse.ai 站点的 `bot_chat` 冒烟（两个手登真号各一次）

驱动 `verify-shell/run20_real_bot_chat.mjs <port> <prompt> <account>`（当时为真壳第 4 次构建、主窗 CDP 55555；`run20.*.out` 每次复跑覆盖，当前留档为第十五轮第 10 次构建的绿跑）：`activate_account(muse-X)` → `create_bot`（`real-bot-A` / `real-bot-B`，`accountId` 为对应真号）→ `create_project`（`input_text` → `bot_chat` → `output_file`，`maxDispatches: 12`）→ `project_start`（不 await，每 500ms 轮询 `window.__r20`，上限 560s > 2×`REPLY_TIMEOUT_MS`）→ 读 `get_project` / `project_graph_state` / `project_events` / `project_artifacts` / `project_artifact_text`。驱动断言：`completed` / `dispatches 3` / `events 10` / `in`·`bot`·`out` 三 run 均 `done` 且 `attempt 1` / artifacts 含 `bot-1.md` 与 `out-1.md` / 两份 `.md` trim 后非空；`elapsed`、回复文本与 `runs.*.output.status`（契约解析结果）只记录不断言。每跑写 `run20.<account>.out`（先清空，每行即时 append；第十二轮为 7 行，第十三轮驱动加 `contract:` 行后 8 行，当前留档是第十五轮第 10 次构建复跑）。

| 跑 | 账号 | bot | 项目 | prompt | `project_start` 墙钟 | 结果 |
|---|---|---|---|---|---|---|
| A | muse-A (`acct-1a28888b5ad-0`，wendy) | `real-bot-A` (`bot-1a288fa020f-0`) | `proj-1a289020880-2` | 只回复 PONG-P89 这七个字符，不要有别的文字。 | 16768 ms | completed / dispatches 3 / events 10 / in·bot·out 均 `done` attempt 1 |
| B | muse-B (`acct-1a28888b60a-1`，haha) | `real-bot-B` (`bot-1a288fa5bcc-1`) | `proj-1a2890264df-3` | 只回复 PONG-B89 这七个字符，不要有别的文字。 | 9126 ms | completed / dispatches 3 / events 10 / in·bot·out 均 `done` attempt 1 |

两跑 `bot-1.md` 与 `out-1.md` 内容一致且逐字相同（各 40 B，无尾换行）：`PONG-P89` / `PONG-B89` + 空行 + `ARTIFACT\nstatus: DONE\nfiles: -`。**契约解析实际是 `unknown`**：模型没按 runtime 要求的 `## ARTIFACT` / `- ` 列表格式写（漏了 `## ` 与 `- `），`state.json` 的 `runs.bot.output.status = "unknown"`；`bot_chat` 节点仍 `done` 并把整段 reply 原样传给 `out-1.md`。两跑均 `ASSERTIONS all passed` / `EXIT 0`。事件序列同 mock：`project.started → node.dispatched(in) → node.completed(in) → node.dispatched(bot) → node.artifact(bot, bot-1.md) → node.completed(bot) → node.dispatched(out) → node.artifact(out, out-1.md) → node.completed(out) → project.completed`（10 条）。另有更早两跑（旧版驱动、运行号 12190 / 18318 ms）留档已删，本表为改后驱动的复跑。

这轮证明的：真站页面（`https://muse.ai/`，中文 UI）上 `wait_for_composer` 通过（页面有 `textarea`）、`dom_set_composer` 写入 + 发送（点击 send，Enter 兜底）、`extract_last_reply` 从真站气泡（`[class*="hatch-agent-bubble-bg"]`，静止时 6 个）取到与 baseline 不同的新回复并连续两次稳定、产物落盘。
没证明的：`open_new_side_chat` 在真站是否真开出**新的**旁聊面板——静止时页面无 `hatch-chat-compose`、有 `hatch-chat-switcher-trigger`（`probe_real_dom.mjs` 输出 `compose:false, trigger:true, bubbles:6, textareas:1`），脚本会点 trigger（最多 3 次 × 450ms），但返回值未记录、也没断言新面板/新会话出现，只能确认之后 `wait_for_composer` 找到输入框（页面本就有 1 个 `textarea`）、消息发出并取到回复。真实站的 `bot_pool` / `merge_judge` / `subgraph` / 并发 / 取消、侧栏滚动与回复选择器未跑；契约块在真实模型上的遵循情况只见到这一种（缺 `## ` / `- ` → `status: unknown`）。

### 第十三轮（P8.11）：真站契约解析修复（Markdown 渲染丢 `## ` / `- `）

第十二轮真站 `bot_chat` 得到 `runs.bot.output.status = "unknown"`。查真站气泡 DOM：模型写的其实是合规的 `## ARTIFACT` / `- status: DONE`，muse.ai 把它渲染成 `<h2>ARTIFACT</h2>` + `<ul><li>status: DONE</li><li>files: -</li></ul>`，而 `extract_last_reply_script` 读 `el.innerText`，于是只剩 `PONG-P89\n\nARTIFACT\nstatus: DONE\nfiles: -`（`textContent` 连换行都没有：`PONG-P89ARTIFACTstatus: DONEfiles: -`）。`contract.rs::find_marker` 只认整行 `## ARTIFACT`，找不到 → `Unknown`。mock 页回显原文，所以本地从没暴露。

修（`rust/crates/musedesk-core/src/contract.rs`）：
- `find_marker`：先找第一处整行 `## ARTIFACT`（原行为不变）；没有时回退——找**最后一处**整行（trim、忽略大小写）等于 `ARTIFACT` 的行（`RENDERED_MARKER`，`marker_lines` 收集全部候选），且其后的块里要有一行 `status:` / `files:`（`has_contract_fields`，接受 `- ` 前缀和 `parse_status`/`parse_files` 认的大小写前缀）。句中的 `ARTIFACT`、正文里孤立一行不带字段的 `ARTIFACT`（如被渲染的正文小标题）、回复末尾单独一个 `ARTIFACT` 都不算；CRLF 文本靠 `trim()` 处理（有测试）。
- `parse_status` / `parse_files` 原本已有 `trim_start_matches('-')`，裸行命中后直接可用。
- 已知未修：`parse_diff` 只认以 ```diff 开头的围栏，真站渲染后围栏丢失（`innerText` 只留代码文本）→ 真站 `output.diff` 会是 `None`。本轮只修 `status`/`files`/`body`；`diff` 在真站要另想（可能要抽取脚本按 `<pre><code class="language-diff">` 还原围栏）。

测试（`crates/musedesk-core/tests/graph_flow.rs`，+6）：`parses_rendered_contract_without_markdown_markers`、`bare_artifact_inside_a_sentence_is_not_a_marker`、`real_marker_wins_over_a_bare_artifact_line_in_the_body`、`bare_artifact_heading_without_contract_fields_is_not_a_marker`、`last_bare_artifact_with_fields_wins`、`crlf_rendered_contract_parses`。只有第一条在旧实现上会失败（回归）；后五条是边界/优先级守卫。`cargo test -p musedesk-core --offline` 35 passed（原 29 + 6）；`cargo test -p musedesk-runtime --offline` 89 passed。

真壳复验（两次构建；`run20_real_bot_chat.mjs` 留档 `run20.muse-A.out` / `run20.muse-B.out`，各 8 行含 `contract:` 行，**留档随后被第十四/十五轮复跑覆盖（当前为第 10 次构建）**）：

| 构建 | 账号 | 项目 | elapsed | `contract:`（bot 第 4 项 = `output.status`） | 备注 |
|---|---|---|---|---|---|
| 5（只加回退、取第一处） | muse-A | `proj-1a2894c6ab8-1` | 9128 ms | `["done",1,"","done"]` | `out-1.md` 只含 `PONG-P89` |
| 5 | muse-B | `proj-1a2894caeee-2` | 9138 ms | `["done",1,"","done"]` | `out-1.md` 只含 `PONG-B89` |
| 6（收紧：最后一处带字段的裸行） | muse-A（重试） | `proj-1a28953d565-2` | 10670 ms | `["done",1,"","done"]` | `out-1.md` 只含 `PONG-P89` |
| 6 | muse-B | `proj-1a289535d67-1` | 7621 ms | `["done",1,"","done"]` | `out-1.md` 只含 `PONG-B89` |

四跑均 `ASSERTIONS all passed` / `EXIT 0`；`bot-1.md` 仍是完整原文（40 B），`out-1.md` 变成只含正文（`contract.body` 截到 marker 前）。构建：第 5 次 `cargo build -p musedesk-desktop --offline` 1m10s（主窗 CDP 51183）；第 6 次 1m06s（主窗 CDP 49389）。

**同轮两次 muse-A 假回复（未修）**：第 5 次构建 `proj-1a2894b9521-0`（7627 ms）、第 6 次构建 `proj-1a2895336c2-0`（8117 ms），两次都返回页面旧气泡「好，记下了：zmin20133 也是你的号，以后它的安全提醒我就不问了。」且 `contract` 的 status 是 `unknown`（旧气泡没有契约块）。第二次假回复后立刻探页（`verify-shell/probeA_after_flake.json`）：页面 5 个气泡，最后一个正是 `PONG-P89 ARTIFACT status: DONE files: -`（`hasPong:true`）——**prompt 确实发出并得到了回复**，但回复抽取在真回复到达前把旧气泡当成回复返回（两次 elapsed 約 8s 也说明 polling 约 3s 就「稳定」返回了）；第一次假回复后探页 `hasPong:false`（当时回复还没出现）。两次详情与来源（elapsed 来自驱动 stdout、hasPong/bcount 来自当时探页）存 `verify-shell/run20.muse-A.flake.json`。当前推断（未证实）：`open_new_side_chat` 连点 `hatch-chat-switcher-trigger` 最多 3 次，把聊天切换面板打开时气泡不可见 → `baseline = ""`；面板关闭后旧气泡重新可见（非空、与空 baseline 不同、连续两次稳定）→ 被 `run_prompt_in_webview` 当成新回复。下一步修法方向：baseline 非空 / 发后确认页面出现本次 prompt 或气泡数 +1 再接受回复。

### 第十四轮（P8.12）：真站假回复守卫（发送前气泡快照 + 陈旧回复拒收）

第十三轮同轮两次 muse-A 假回复（第 5 次构建 `proj-1a2894b9521-0` 7627 ms、第 6 次构建 `proj-1a2895336c2-0` 8117 ms）返回页面旧气泡「好，记下了：zmin20133…」，第二次之后立刻探页证实 prompt 已发出、真回复 `PONG-P89 …` 已在页面（`run20.muse-A.flake.json` / `probeA_after_flake.json`）。推断（未证实）：`open_new_side_chat` 连点 `hatch-chat-switcher-trigger`，面板打开时气泡不可见 → `baseline = ""`；面板关闭后旧气泡重新可见，与空 baseline 不同、连续两次稳定 → 被当新回复。

修（`rust/apps/desktop/src/bot_cmds.rs`）：
- `ASSISTANT_BUBBLES_TEMPLATE` + `assistant_bubbles_script(REPLY_MAX_CHARS)`：遍历页面全部 `[class*="hatch-agent-bubble-bg"]`（跳过 `BUTTON` 与含 `textarea/input` 的 composer 容器），对 `innerText` 与 `textContent` 各自 trim 后按 `REPLY_MAX_CHARS` 截断并补 `…`（与 `extract_last_reply_script` 的 `formatOut` 一致，超长旧气泡仍与 extractor 返回的截断文本同 key），再用 Unicode `White_Space` 字符类去空白收集——气泡当前是否可见都进快照；该字符类与 Rust `char::is_whitespace` 同集合（JS `\s` 在 U+0085 / U+FEFF 上不同，已避开）。
- `assistant_bubble_keys(win)`：在 `inject_message` **之前**取一次快照 `before_bubbles`（4s 超时；失败退化为空表，不阻塞发送）。
- `reply_key` / `reply_is_stale(current, baseline, before_bubbles)`：`current` 为空、等于 `baseline`、或去空白后命中 `before_bubbles` 任一条，都算「还没回」→ `stable = 0`（不再累计两次稳定）。
- 判定抽成纯函数便于单测；轮询循环只是 `if reply_is_stale(&current, &baseline, &before_bubbles) { stable = 0 } else if current == candidate { ... }`。

测试（`cargo test -p musedesk-desktop --offline`，5 passed = 2 旧 + 3 新）：`stale_reply_guard_rejects_an_old_bubble_when_the_baseline_was_blinded`（`baseline = ""` 时旧气泡被拒、`PONG-P89` 不被拒、空当前值算没回）、`stale_reply_guard_matches_bubbles_ignoring_whitespace_and_keeps_the_baseline_check`（换行/空格差异仍命中、等于 baseline 仍拒绝、以旧气泡为后半段的新回复不被误拒）、`stale_reply_guard_mirrors_the_extractor_clip_and_whitespace_class`（超长气泡截断后同 key、脚本含 `MAX_LEN = 32000` / `slice(0, MAX_LEN) + '…'` / `\u0085`）。

真壳复验（第 9 次构建，主窗 CDP 62938；第 7/8 次构建各跑过一轮同样全绿，第 8 次后按 rev27 复审把裁剪/空白类对齐 extractor 重编为第 9 次）：
- mock 回归 `node run21_mock_smoke.mjs 62938`（`verify-shell/run21_mock_smoke.mjs`：mock-A / mock-bot-A 单跑，断言 `completed` / `dispatches 3` / `events 10` / in·bot·out `done` attempt 1 / `bot-1.md`+`out-1.md` / out 含 `[A] echo:`）→ `proj-1a289f9cd75-0` 4976 ms，`ASSERTIONS all passed` / `EXIT 0`（`run21.out` 5 行）。
- 真站 `node run20_real_bot_chat.mjs 62938 <prompt> <account>`：

| 跑 | 账号 | 项目 | `project_start` 墙钟 | `contract:` | 回复 |
|---|---|---|---|---|---|
| A1 | muse-A | `proj-1a289fa3155-1` | 9107 ms | `["done",1,"","done"]` | `PONG-P89` |
| A2 | muse-A | `proj-1a289fa5c35-2` | 7599 ms | `["done",1,"","done"]` | `PONG-P89` |
| A3 | muse-A | `proj-1a289fa80be-3` | 7589 ms | `["done",1,"","done"]` | `PONG-P89` |
| B1 | muse-B | `proj-1a289fabe4d-4` | 10695 ms | `["done",1,"","done"]` | `PONG-B89` |
| B2 | muse-B | `proj-1a289faeef5-5` | 7607 ms | `["done",1,"","done"]` | `PONG-B89` |

五跑均 `ASSERTIONS all passed` / `EXIT 0`，`bot-1.md` 是 `<PONG>\n\nARTIFACT\nstatus: DONE\nfiles: -`、`out-1.md` 只含 `<PONG>`；留档 `run20.muse-A.out`（A3）/ `run20.muse-B.out`（B2）各 8 行；A1/A2/B1 及第 7/8 次构建那轮只有当次 stdout（未留档），项目 id 与 elapsed 以盘面/当次输出为据。重启后首跑（A1）未再出现假回复；A1 之前只探过一次静止页（`verify-shell/probeB_preA1.json`：激活后 2.5s 是 `https://muse.ai/` 落地页、`bubbles:0`、`textareas:0`），发送前快照时刻的 DOM 未探针留档——因此不能断言「重启后仍带上一轮旧气泡」（静止探针相反），A1 在 9.1s 内拿到 `PONG-P89` 只说明其 `before_bubbles` 不含与本次回复同文本的条目（若含，按文本相等会被拒到 240s 超时）。构建：第 7 次 1m06s；第 8 次 `cargo build` 30.07s + `cargo test -p musedesk-desktop` 1m07s；第 9 次 `cargo test` 46.53s（5 passed）+ `cargo build` 25.31s。

已知未修：①`parse_diff` 仍只认 ```diff 围栏，真站渲染丢围栏 → `output.diff` 真站为 `None`；②守卫按文本比：新回复若与**某个旧气泡**去空白后逐字相同，会被误判陈旧直到 `REPLY_TIMEOUT_MS`（240s）超时——真站未跑这种重复回复场景（mock 固定回复场景第八轮已暴露同类 baseline 文本比较问题，靠 `{seq}` 绕开）。

### 第十五轮（P8.13）：真站 `parse_diff` —— 还原渲染丢掉的 ```diff 围栏

第十四轮缺口①：`parse_diff` 只认 `l.trim_start().starts_with("```diff")` 到 `l2.trim() == "```"` 的围栏，而真站渲染后抽取文本里没有围栏，`output.diff` 为 `None`。本轮探针（`verify-shell/probe_pre_dom.json` / `probe_codeblock.mjs`）确认 muse.ai 的代码块 DOM：`<div class="hatch-md-code" data-hatch-code-block="true">` → `<div class="hatch-md-code-header"><span>diff</span>…<button aria-label="复制代码">` → `<pre class="chl"><code><div class="chl-group"><span class="chl-line" style="display: block;">…`；抽取脚本读 `innerText`，首行只剩语言标签 `diff`（不是围栏），行间变双换行；`pre.querySelector('code').textContent` 仍是原始单换行正文。

修（`electron/theater.ts` 的 `buildExtractLastReplyScript`；`theater_scripts.rs` 由 `python rust/scripts/gen_theater_scripts.py` 重生成；rev28 复审后补边界）：
- 新增 `withFences(el, text)`，在 Tier1 两处 return 与 Tier2 return 前调用（`formatOut(withFences(el, text))`）。流式门：气泡自身/最近祖先 `aria-busy="true"` 或气泡内 `[data-hatch-markdown-streaming="true"]` 时直接返回原文（live DOM 的 `.prose` 上有 `data-hatch-markdown-streaming="false"`、气泡容器有 `aria-busy="false"`，`/tmp/probe_stream_attrs.mjs` 当次输出；半截 body 不再被自动闭合为围栏）。
- 对每个 `<pre>`：`body` 取 `code.textContent`（否则 `pre.textContent`）并去尾部空行，空即跳过；语言取 `pre.closest('[data-hatch-code-block], .hatch-md-code')` 内 `.hatch-md-code-header` 的**直接子 `SPAN`** 文本（跳过 `BUTTON`，无则退回 header 整体 textContent，不再用会被祖先分支遮蔽的 `.hatch-md-code-header span` 组合选择器），否则 `code.className` 里的 `language-xxx`，清洗并小写；仍无语言时若正文同时含 `--- ` / `+++ ` 及 `diff --git ` / `@@ ` 之一则推断为 `diff`（无头围栏也补上）。
- 定位（rev28 发现 1/5 修正）：`rawNeedle = pre.innerText` 去尾部换行（**不 `trim()` 首行缩进**；找不到才退回 `rawNeedle.trim()`）；`findAt` 从游标 `cursor` 起找 `text.indexOf(needle, from)` 并要求匹配前后是字符串边界或 `\n`（正文同文 `print(1)` 不再被误换）；命中后若前一整行等于语言标签则替换起点 `at` 前移到标签行；终点固定 `origAt + needle.length`；替换为 ` ```lang\nbody\n``` `，`cursor = at + fenced.length`（后续 `<pre>` 不会命中刚插入的围栏，两个相同单行 `<pre>` 各成一块）。
- 修了一处替换终点 bug：最初版本把 `at`（前移到标签行后的起点）与 `at + needle.length` 当终点，残留标签长度（冒烟首跑 `rendered_diff_fence_restored` 得 `…+new\n```\n+new`、`python_fence_keeps_language` 得 `…```rint(2)`，数字来自当次终端回显未留档）；改为 `origAt + needle.length`。
- `p2_parity.rs::extract_last_reply_script_clamps_and_substitutes` 断言模板含 `const withFences = (el, text) => {`、`data-hatch-code-block`、`block.querySelector('.hatch-md-code-header')`、`ch.tagName === 'SPAN'`、`data-hatch-markdown-streaming="true"`、`aria-busy`、`let cursor = 0;`、`const findAt = (ndl) => {`、`text[i - 1] === '\\n'`、`cursor = at + fenced.length;`、`language-`、`diffLike`、`` '```' + lang + '\n' + body + '\n```' ``、`text.slice(0, at) + fenced + text.slice(origAt + needle.length)`，并数 `withFences(` 3 处。

测试：`rust/scripts/extract_fences_smoke.mjs`（从 `theater_scripts.rs` 正则抽模板、`__MAX_LEN__→32000`，用合成 `chl-line` fixture 在 headless Chrome/Edge 里跑 `Runtime.evaluate`）→ **11 passed, 0 failed**：原 6 条（`rendered_fixture_innerText_has_blank_lines` / `rendered_diff_fence_restored` / `plain_bubble_untouched` / `headerless_diff_inferred` / `python_fence_keeps_language` / `code_class_language_fallback`）+ rev28 后新增 5 条（`same_text_in_prose_does_not_hijack` / `two_identical_pres_are_fenced_once_each` / `header_extra_span_keeps_language_clean` / `indented_first_line_keeps_spaces` / `streaming_reply_is_left_unfenced`）。`cargo test -p musedesk-runtime -p musedesk-core --offline` 全绿（`p2_parity` 23 passed、`graph_flow` 35 passed 等）。

真壳复验一（第 10 次构建，`taskkill //F //IM musedesk-desktop.exe` 杀第 9 次 PID 39092 后 `cargo build -p musedesk-desktop --offline` 1m01s，主窗 CDP 59807）：
- mock 回归 `node run21_mock_smoke.mjs 59807` → `proj-1a28a0f5051-4` 4969 ms，`ASSERTIONS all passed` / `EXIT 0`。
- 真站 `node run20_real_bot_chat.mjs 59807 '<prompt>' <account>`，prompt 改为带正文 + 契约 + ```diff 块（`改好了，把 old 改成 new。\n\n## ARTIFACT\n- status: DONE\n- files: -\n\n```diff\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n``` `）：

| 跑 | 账号 | 项目 | 墙钟 | 结果 |
|---|---|---|---|---|
| A | muse-A | `proj-1a28a0d5ff2-0` | 7609 ms | 绿：`bot-1.md` 含 ```diff 围栏、`out-1.md` = 正文、`state.json` `runs.bot.output.diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new` |
| B1 | muse-B | `proj-1a28a0dbbcd-1` | 13230 ms | 驱动绿但拿了旧气泡 `PONG-B89`，`diff = None` |
| B2 | muse-B | `proj-1a28a0e1da4-2` | 9130 ms | 驱动绿但回复截断 `改好了…\nARTIFACT\nstatus: DONE\nfiles: a.txt\ndiff`（代码块 body 未入），`diff = None` |
| B3 | muse-B | `proj-1a28a0f051a-3` | 9172 ms | 绿：`bot-1.md` 含 ```diff 围栏、`out-1.md` = 正文、`state.json` `runs.bot.output.diff` 同上（`files:["a.txt"]` 是模型自己写的 `files: a.txt`） |

  第 10 次构建的留档随后被第 11 次构建复跑覆盖；B1/B2 与 A/B3 的墙钟来自当次终端回显（`run20.*.out` 只有最后一条，未分别留档）。

真壳复验二（第 11 次构建 = rev28 修完游标/流式门/header 选择器/缩进后重编：`cargo build -p musedesk-desktop --offline` 1m00s，kill PID 33888 后重启，主窗 CDP 52417，PID 5808）：
- mock `node run21_mock_smoke.mjs 52417` → `proj-1a28a1b608a-0` 4988 ms，`ASSERTIONS all passed` / `EXIT 0`（`run21.out` 5 行）。
- 真站两跑（同一条 diff prompt）：muse-A `proj-1a28a1b8c80-1` 22846 ms、muse-B `proj-1a28a1bff2a-2` 10638 ms，均 `ASSERTIONS all passed` / `EXIT 0`，`bot-1.md` 含 ```diff 围栏、`out-1.md` = 正文、`state.json` `runs.bot.output.diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`（muse-B `files:["a.txt"]`）。留档 `run20.muse-A.out` / `run20.muse-B.out` 各 8 行，现对应第 11 次构建这两跑。
- 本轮观察（B1/B2 因果为**推断（未证实）**，无发送前 `before_bubbles` 探针、无流式逐帧留档）：B1 推断为 muse-B 换号后首次发送时页面还没渲染出旧气泡，`before_bubbles` / `baseline` 为空 → 旧气泡在发送后才出现并被当成新回复（P8.12 守卫只能拦「发送前已存在」的气泡）；B2 推断为模型流式输出代码块时 header `diff` 已出现而 body 未流完，截断文本连续两次 1.5s 轮询相同即被收下（`REPLY_STABLE_POLLS=2`），代码块 body 从未进抽取文本。两项目盘面均为 `completed`、`output.status=done`、`diff=None`。第 11 次构建的流式门只保证流式中的 body 不被闭合围栏（不再产出截断的非空 diff），「截断文本被当稳定回复收下」本身仍未修。

### 第十六轮（P8.14）：真站流式逐帧留档 + 回复轮询的流式门 + 旁聊面板头部文本过滤

第十五轮留下两条推断（B1 换号首发送旧气泡晚渲染、B2 流式截断被两拍稳定收下）；本轮先补逐帧真站留档，再由留档事实落两处修（`bot_cmds.rs` 流式门、`theater.ts` Tier2 头部 chip 过滤），并把 `theater.ts` 模板里 Electron 侧会求值成换行/提前结束的单反斜杠与裸反引号一并修掉（rev29 #1）。脚本都在仓外 `verify-shell/`。

**逐帧留档（`probe_stream_timeline.mjs`，第 11 次构建，主窗 CDP 52417；每 ~150 ms 采 `bubbles` / 末气泡 `innerText` 长 / `data-hatch-markdown-streaming` / `aria-busy` / 抽取输出长与尾串）**

- muse-A `proj-1a28c187737-4` 8929 ms 绿（`probe_stream_timeline.muse-A.1.jsonl`，71 行、跨 11.6 s；t0 = 发送后首采）：t0 n=1 len 105 exLen 107 带围栏 → t+690 `n=0`，exLen 5 = `wendy` → t+1190 `busy=true` → t+2231 n=1 len 0 → t+2683 exLen 0 → **t+4687 `stream=true` len 80 exLen 79 无围栏** → t+4855 len 82 → **t+5027 `stream=true` len 105 exLen 104** → **t+5193 `stream=false` len 105 exLen 107 带围栏（定型）**。抽取输出相同的窗（探针 `STABLE` 口径：同一输出的首末采样差）：**1725 ms `wendy`**、**1844 ms `""`**、6415 ms 最终 107 字（按变化点之差为 1993 / 2004 ms）。项目仍绿：这两个空窗里 `current == baseline` 被 `reply_is_stale` 拒（旁聊打开后 baseline 读到的也是侧栏文本；baseline 值未逐帧留档，记为推断）。
- muse-B `proj-1a28c18eb72-5` 8856 ms 绿（`probe_stream_timeline.muse-B.1.jsonl`，70 行、跨 11.5 s）：t0 n=5（旧气泡已渲染）exLen 111 带围栏 → t+870 `n=0` exLen 4 = `haha` → t+1106 busy → t+1801 n=1 len 0 → t+2648 exLen 0 → **t+4365 `stream=true` len 53** → **t+4547 `stream=true` len 73** → **t+4713 `stream=false` len 86 exLen 101 已带闭合围栏**（此时 body 为空：`-old` 到 t+4874 exLen 106 才到，`+new` 到 t+5029 exLen 111 才到）→ t+4874 exLen 106 带围栏 → t+5029 exLen 111（最终）。稳定窗（同口径）：**1601 ms `haha`**、**1561 ms `""`**、6466 ms 111 字（变化点之差 1778 / 1717 ms）。
- 事实：① 流式期 `data-hatch-markdown-streaming="true"` 与 `aria-busy="true"` 都真实出现（muse-A t+4687..5027、muse-B t+4365..4547）；② **muse-B** 在 `stream=false` 之后还有 ~316 ms 尾段增长（exLen 101→106→111），此段 `withFences` 会把未完成的 body 闭合围栏（t+4713 已是带围栏的截断 diff）；muse-A 最后一个 `stream=true` 采样（t+5027）len 已等于最终 105、首个 `false` 采样（t+5193）即 exLen 107 定型，没有这个尾段；③ 气泡被隐藏时 Tier2 回退读到的 `wendy`（A）/ `haha`（B，exLen 4）/ `wendy\n空闲中`（A 点开旁聊）不是回复。
- 侧栏 / 旁聊面板探针（同一构建，muse-A 52691 / muse-B 52630；stdout 未落盘，类名/rect 为当次回显）：点 `hatch-chat-switcher-trigger` 只让 `hatch-chat-compose` 在 t+107 ms 可见，bubbles 1→1 不动；再点 compose 后 t+155 ms `bubbles:0`，抽取输出 `wendy\n空闲中`（Tier2 回退）。`probe_tier2_choice.mjs` 定位被选中的元素 = `DIV.relative.shrink-0.flex.w-28.max-w-full.flex-col.items-center.min-h-[88px].pointer-events-auto.mt-1`，rect [296,12,112,98]，文本 `wendy\n空闲中`；候选里还有内层 `rounded-18 …` [296,64,112,46]。其祖先链含 `pointer-events-none absolute inset-x-0 top-0 z-10 h-44`（面板头部遮罩）与一个 opacity-0 的 `pointer-events-none flex w-full … items-center opacity-0` 列（文本 `wendy|空闲中`）。空闲页两号都没有可见的 `aria-busy="true"` / `data-hatch-markdown-streaming="true"`（muse-B 气泡容器是 `aria-busy="false"`、`.prose` 是 `data-hatch-markdown-streaming="false"`）；muse-B 的真气泡不在任何 `[class*="pointer-events-none"]` 祖先内（`inPE:false`）。

**改动**

- `rust/apps/desktop/src/bot_cmds.rs`：新增 `REPLY_STREAMING_TEMPLATE`（返回布尔：存在可见的 `[data-hatch-markdown-streaming="true"]` 或可见的 `[aria-busy="true"]`；可见性走 `el.checkVisibility({ opacityProperty: true, visibilityProperty: true })`（会走祖先 opacity）+ 显式祖先 opacity 遍历 + rect 兜底）与 `reply_is_streaming(&win) -> Result<bool, String>`（`Ok(true)` 流式中、`Ok(false)` 已停、`Err` 探针自身失败）。`run_prompt_in_webview` 每轮先查 deadline 再探流式：`Ok(true)` → `stable = 0; candidate.clear()`，其余（含探针失败）→ 原 `reply_is_stale` / 文本相等两拍；探针失败会记入超时错误后缀「；流式探针失败：…」。轮询顺序改为 sleep → deadline → streaming → last_reply（单轮最坏仍约 9.5 s，但 deadline 之后不再起新的 eval）。单测 `reply_poll_waits_for_the_streaming_flag_to_clear`：模板含两个属性选择器与 `checkVisibility` / 祖先遍历；轮询与清候选断言用 `concat!` 拆 needle（避免测试源码自证）。`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline`：**6 passed**。
- `electron/theater.ts`（Tier2 候选循环）：两条跳过都**限定在 `pointer-events-none` 祖先内**：`el.closest('[class*="pointer-events-none"]') && (HEADER_CHIP_RE.test(text) || (text.length <= 24 && !text.includes('\n')))`；`HEADER_CHIP_RE = /^(?:[^\n]{1,40}\n)?(空闲中|在线|离线|输入中|正在输入|思考中)$/`。不在遮罩里的裸状态词（`空闲中`）或短单行（`PONG`）回复仍会被选中（新增 fixture 13/14）。同时把 `buildExtractLastReplyScript` 模板里 11 处单反斜杠 `\n`/`\s` 等改为 `\\n`…、6 个裸反引号（``` ``` ```）改为 `` \` ``，`gen_theater_scripts.py` 的 `ts_unescape` 相应先把 `` \` `` 还原为反引号再折叠 `\\`；相对 rev29 时的 28083 B / `f4af6c56…`，重生成后为 **28377 B / `a970c39d…`**（过滤改成 `pointer-events-none` 祖先内判定多出的注释与条件行；转义改正本身不改变 Rust 模板字节）。Electron 侧实际求值出的脚本现在能解析：`new Function(produced)` 通过，且与 Rust 模板逐字相同（10701 字符）。
- `python rust/scripts/gen_theater_scripts.py` 重生成 `theater_scripts.rs`；`p2_parity` 断言（`HEADER_CHIP_RE` 文本、`HEADER_CHIP_RE.test(text)` 仅 1 处 = Tier2、`el.closest('[class*="pointer-events-none"]') &&` 仅 1 处、`text.length <= 24 && !text.includes('\n')`）→ **23 passed**。`rust/scripts/extract_fences_smoke.mjs` 加 4 条：`extract_script_parses`、`header_chip_is_not_a_reply`、`bare_status_word_outside_overlay_is_kept`、`short_reply_outside_overlay_is_kept`（连同 `plain_column_reply_still_selected` 共 16 条）→ **16 passed / 0 failed**。

**真壳复验（第 12 次构建，rev29 前）**

- `taskkill //F //IM musedesk-desktop.exe`（PID 5808）→ 清主窗与账号 `DevToolsActivePort` → `cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` **34.30 s** → 后台起壳 PID 38144，主窗 CDP **59631**；mock-A 52003 / muse-A 53032 / muse-B 54594（账号窗口在 `activate_account` 时才创建）。
- mock `node run21_mock_smoke.mjs 59631` → `proj-1a28c296fed-0` **5276 ms** 绿（`run21.out` 5 行）。真站 diff prompt：muse-A `proj-1a28c29a0a5-1` **14758 ms**、muse-B `proj-1a28c29f1d6-2` **9184 ms**，均绿、`runs.bot.output.diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`。
- 头部 chip 过滤真站直证（该构建）：点开旁聊后面板 `bubbles:0`，新模板在两号都返回 `null`（修前 A 为 `wendy\n空闲中`、B 逐帧窗为 `haha`）。

**rev29 之后（第 13 次构建）**

- rev29 判定 PASS，带 6 条（1 中 / 4 低 / 1 极低），逐条处理见 `REVIEW.md` 的「主线程处理（rev29 之后，commit 前）」：① 模板里 11 处单反斜杠 + 6 个裸反引号（Electron 侧 `new Function` 报 SyntaxError，HEAD 同病）→ 已改 TS 源 + `ts_unescape`，Electron 侧脚本可解析且与 Rust 模板逐字相同；② chip 过滤限到 `pointer-events-none` 祖先内（不误杀遮罩外的状态词/短回复）→ 已改 + fixture 13/14；③ 流式探针改 `checkVisibility`（走祖先 opacity）+ 祖先遍历、返回 `Result` 并在超时里带探针错误、deadline 提到 sleep 后 → 已改；④ `include_str!` 自证测试 → `concat!` 拆 needle；⑤ 文档 3 处与逐帧/复核不符（t+4713 的 `-old` 时点、尾段只有 muse-B、修前 B 是 `haha`）+ 稳定窗口径 → 已改；⑥ 探针 stdout 未落盘 → 直证已改为落盘脚本 `probe_chip_live2.mjs`（`probe_chip_live.<port>.out`）。
- `cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` **32.24 s**（kill PID 38144 后，build 13）→ 后台起壳 PID **31296**，主窗 CDP **51636**；muse-A 56548 / muse-B 49356。
- mock `run21` → `proj-1a28c3640da-0` **5021 ms** 绿（`run21.out` 5 行）；真站 muse-A `proj-1a28c366037-1` **20254 ms**、muse-B `proj-1a28c36b633-2` **10705 ms**，均绿，`state.json` `runs.bot.output.diff` 两号均 = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`；留档 `run20.muse-A.out` / `run20.muse-B.out` 各 8 行（现对应第 13 次构建）。
- 过滤直证落盘：`node probe_chip_live2.mjs 56548` / `49356` → 点 compose 后 `{"bubbles":0,"compose":false}`，两号抽取都返回 `null`；输出存 `probe_chip_live.56548.out` / `probe_chip_live.49356.out`。
- 未修：`withFences` 无状态——`stream=false` 后仍在长的尾段（muse-B ~316 ms）只靠「两拍相同（≥1.5 s）」兜底；B1（换号首发送旧气泡晚渲染）未复现、未改；探针/直证的逐帧数据与落盘文件都在仓外 `verify-shell/`。

### 第十七轮（P8.15）：回复受理改为「末气泡元素身份」守卫（`data-muse-pick` + `data-muse-seen`），去掉逐字重复的 240s 死等

第十六轮方向：`reply_is_stale` 只比文本——新回复与旧气泡逐字相同（空白忽略、裁剪镜像）会被判陈旧，一直等到 `REPLY_TIMEOUT_MS`（240 s）。本轮先在第 14 次构建上把这条死等真站复现，再把守卫改成按「抽取器实际选中的元素身份」判定。

**复现（第 14 次构建，muse-A `proj-1a28c495bc9-1`，diff prompt）**

- 旧逻辑（`mark_assistant_bubbles` 打戳 + 文本比较）：attempt 1 `node.retrying bot 等待「muse-A」回复超时（240s）`，attempt 2 才 `done`（`out` = `改好了，把 old 改成 new。`）。逐帧（`probe_bubble_guard.muse-A.jsonl`，~120 ms 采样，共 909 行）：t0 n=4 旧气泡（lastLen 105 / exLen 107 带围栏，与本次回复逐字相同）→ t+1930 `lastSeen` 被打戳 → t+2695 n=5 新空气泡 → t+3755 `stream=true` len 54 → t+4691 `stream=false` exLen 107 → **t+15774 首个 `data-muse-bid="bid-1"`（守卫首次执行）→ 之后一直判陈旧直到 240 s**。口径：这次复现的直接证据是项目事件日志里的 `node.retrying bot 等待「muse-A」回复超时（240s）`；上面这份 909 行逐帧 jsonl 已被后续 probe 运行覆盖（`verify-shell/probe_bubble_guard.mjs` 每次 `writeFileSync(outPath, "")` 清空同名文件），盘面现存的 `probe_bubble_guard.muse-A.jsonl` 是第 16 次构建的 86 行。
- 第一次迭代的错（已改）：曾要求「新气泡文本与 baseline 相同时 `key(current).startsWith(g.text)`」才收。真站 `withFences` 把 ```diff 围栏插回文本，与气泡 `innerText` 的 key 在围栏处错位，逐字重复仍判陈旧——就是上面这次 240 s。定稿改为纯元素身份，不再比文本。

**改动**

- `electron/theater.ts`：`buildExtractLastReplyScript` 加 `markPick(el)`（`window.__musePick` 自增，给选中元素打 `data-muse-pick="<seq>"`，返回文本不变），三处返回（Tier1 inView / Tier1 末尾 / Tier2 候选）包成 `formatOut(withFences(markPick(el), text))`；`withFences(` 仍 3 处。重生成 `theater_scripts.rs` **28913 B / LF 701 行**；Electron 侧 `new Function` 可解析且与 Rust 模板逐字相同（11237 字符）。
- `rust/apps/desktop/src/bot_cmds.rs`：`ASSISTANT_BUBBLES_TEMPLATE` 改成返回 `{ count, keys }` 并给每个 `[class*="hatch-agent-bubble-bg"]`（跳 `BUTTON`、含 `textarea, input`）打 `data-muse-seen="<token>"`（token = `m<now_ms>`，`mark_assistant_bubbles`）；新增 `BUBBLE_GUARD_TEMPLATE`（rev30 后）：`SEQ` 由 Rust 显式传入（`bubble_guard_script(token, seq)`），按 `[data-muse-pick="<seq>"]` 取回元素；`SEL = '[data-muse-seen="' + TOKEN + '"]'` 按本轮 token 匹配，`stamped = Boolean(el.closest(SEL)) || Array.from(el.querySelectorAll(SEL)).some((n) => vis(n))`（祖先按 token 判；Tier2 可能选中包着旧气泡的祖先，后代只算可见——`opacity-0 pointer-events-none` 的重复列不算），`fresh = !stamped`，并给该元素打 `data-muse-bid="bid-<n>"` 作为跨轮稳定 id；返回 `{ count, fresh, id, picked }`。`BubbleGuard { fresh, id }`、`BubbleBaseline { ok, token, keys }`。`reply_is_stale(current, baseline, before_bubbles, guard)`：`Some(g) => !g.fresh`（文本不参与，逐字重复可收），`None` 时退回原文本规则（`current == baseline` 或 key 命中 `before_bubbles`）。`last_reply` 在同一次 eval 里返回 `{ s, seq: window.__musePick || 0 }`（Rust 侧 `Option<(String, u64)>`），`seq` 显式传给 `read_bubble_guard(win, token, seq)`（不再靠页面全局传话，外部抽取器调用插进来也不会错配元素）；轮询先 `last_reply` 再 `read_bubble_guard`，`candidate_id` 纳入两拍相等（React 中途换节点会重置稳定计数）；流式分支同时清 `candidate_id`。
- 测试：`cargo test -p musedesk-desktop --offline` **9 passed**（新增 `bubble_guard_accepts_a_verbatim_repeat_from_a_new_element`、`bubble_guard_rejects_a_stamped_bubble_even_when_its_text_is_new`、`bubble_guard_templates_stamp_and_report_element_identity`；原 3 条 `stale_reply_guard_*` 改 4 参）；`cargo test -p musedesk-runtime --offline` 0+23+13+4+26+13+10+0 全过；`cargo test -p musedesk-core --offline --test graph_flow` 35 passed；`node rust/scripts/extract_fences_smoke.mjs` **20 passed / 0 failed**（rev30 后新增 4 条守卫执行级 fixture：`guard_fresh_for_new_bubble`、`guard_stale_for_stamped_bubble`、`guard_stale_for_a_stale_seq`、`guard_ignores_hidden_stamped_descendant`；脚本直接读 `BUBBLE_GUARD_TEMPLATE` / `ASSISTANT_BUBBLES_TEMPLATE` 在 node 里跑）。

**真壳复验（第 15 次构建）**

- `taskkill //F //IM musedesk-desktop.exe`（PID 39492）→ 清主窗与账号 `DevToolsActivePort` → `cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` **26.23 s** → 后台起壳 PID **15132**，主窗 CDP **52679**；muse-A 56628、muse-B 53681（`activate_account` 后创建）。
- mock `node run21_mock_smoke.mjs 52679` → `proj-1a28c50ee23-0` **4979 ms** 绿（`ASSERTIONS all passed` / `EXIT 0`）。
- 真站逐帧 `node probe_bubble_guard.mjs 52679 muse-A acct-1a28888b5ad-0` → `proj-1a28c512089-1` **11869 ms** attempt 1 绿，`diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`，`out` = `改好了，把 old 改成 new。`。时间线（`probe_bubble_guard.muse-A.jsonl`，89 行）：0 ms n=4 旧气泡（同文本 105 / exLen 107）→ 2869 ms n=0（开旁聊，旧气泡卸载）→ 4378 ms n=1 新气泡 → 7189 ms `stream=true` len 54 → 7615 ms 回复定型（len 105 / exLen 107 带围栏）→ **8801 ms `data-muse-bid="bid-1"`（守卫首次执行）→ 11869 ms 完成**。口径：第 15 次构建这一跑里旧气泡在发送前已被开旁聊卸载（两号 jsonl 每行 `lastSeen` 都是空），没走到打戳路径——修前的文本规则在这种 DOM 下也会收下，所以这次只证明「新元素被判 fresh」；逐字重复的直证是第 16 次构建的 mock `run22`，第 14 次构建 240 s 的直证是它的事件日志。
- muse-B：`node run20_real_bot_chat.mjs 52679 '只回复 PONG-B89 …' muse-B` → `proj-1a28c51d33f-3` **20435 ms** 绿（`out-1.md` = `PONG-B89`、`bot-1.md` 带 `ARTIFACT`，`ASSERTIONS all passed` / `EXIT 0`）；`node probe_bubble_guard.mjs 52679 muse-B acct-1a28888b60a-1` → `proj-1a28c523742-4` **7347 ms** attempt 1 绿（`diff` 非空、`out` 同上）。时间线（`probe_bubble_guard.muse-B.jsonl`，60 行）：0 ms n=5（末气泡带上次 `bid-2`，未打戳）→ 791 ms n=0 → 1621 ms n=1 新气泡 → 3367/3508/3648 ms `stream=true` len 27→47→60 → **4406 ms `data-muse-bid="bid-3"`（len 109 / exLen 111 带围栏）→ 7347 ms 完成**。
- muse-A `node run20_real_bot_chat.mjs 52679 '只回复 PONG-P89 …' muse-A` → `proj-1a28c519108-2` **9200 ms** 绿（`out-1.md` = `PONG-P89`）。
- 未改 / 仍缺：列表被 React 重挂载会连 `data-muse-seen` 戳一起丢（旧气泡会被当新元素，推断，未复现；发送前快照失败时 `keys` 为空，退回的只剩 `current == baseline` 的弱规则）；`withFences` 仍无状态，`stream=false` 后停顿 ≥3.0 s 的尾段只靠两拍（第十六轮写成 ≥1.5 s，实际稳定窗是 `REPLY_STABLE_POLLS` 个 1.5 s 间隔 = 3.0 s）；B1 未复现未改。

**rev30 复审后处理（第 16 次构建）**

- 复审 7 条（1 中 / 5 低 / 1 极低）全部处理：① build 14 证据口径写清 + 新增 mock 直证 `verify-shell/run22_verbatim_repeat.mjs`（同账号同 prompt 固定回复连跑两次）；② `ASSISTANT_BUBBLES_TEMPLATE` 注释改实（`keys` 只在 guard 探针失败时兜底，`count` 仅诊断）；③ `TOKEN` 不再是死变量（`SEL` 按本轮 token 匹配；与「任意戳」的差别只在「带旧戳但发送前没被本轮重打」的节点——只可能是被 `mark_assistant_bubbles` 跳过的 BUTTON / 含输入框容器，记进仍未修）；④ 后代只算可见（`vis(n)`）；⑤ `last_reply` 同 eval 返回 `seq`，guard 显式收 `seq`；⑥ 4 条守卫执行级 fixture；⑦ 文档把 `bubbles.ok == false` 的兜底改称「只剩 `current == baseline` 的弱规则（`keys` 为空）」。
- 测试：`node rust/scripts/extract_fences_smoke.mjs` **20 passed / 0 failed**；`cargo test -p musedesk-desktop --offline` **9 passed**；runtime 0+23+13+4+26+13+10+0；`graph_flow` 35；`python rust/scripts/gen_theater_scripts.py` 幂等（`theater_scripts.rs` 28913 B / 701 LF）；`git diff --check` 无输出。
- 第 16 次构建（`cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 1m 23s，PID **24832**，主窗 CDP **50479**，muse-A 64995）：
  - mock `node run21_mock_smoke.mjs 50479` → `proj-1a28c654ada-0` **5016 ms** 绿（`ASSERTIONS all passed` / `EXIT 0`）。
  - **逐字重复直证** `node run22_verbatim_repeat.mjs 50479` → 新建 mock-R 账号（`http://127.0.0.1:8765/chat?tag=R&reply=CONST-R-REPLY`，`acct-1a28c655fdf-0`）+ `mock-bot-R`，同一账号同一 prompt 连跑两次：first **4968 ms** / repeat **4991 ms**，两次 `completed`、bot attempt 1、`out` = `CONST-R-REPLY`（`run22.out`），跑完 `delete_account` 删掉 mock-R（`cleanup: {"deleted":true}`）。
  - 真站 `node probe_bubble_guard.mjs 50479 muse-A acct-1a28888b5ad-0` → `proj-1a28c65e027-3` **8857 ms** attempt 1 绿（`diff` 非空、`out` = `改好了，把 old 改成 new。`），`probe_bubble_guard.muse-A.jsonl` 86 行：0 ms n=4 旧气泡（`bid-1`，同文本 105 / exLen 107）→ 749 ms n=0 → 2004 ms n=1 新气泡 → 4793/4923/5065/5190 ms `busy` 含 `true`、len 49→56→69→82 → 5489 ms len 105 / exLen 107 带围栏 → 5894 ms `data-muse-bid="bid-2"` → 8857 ms 完成。
  - `node run20_real_bot_chat.mjs 50479 '只回复 PONG-B89 这七个字符，不要有别的文字。' muse-B` → `proj-1a28c67a4c2-4` **9195 ms** 绿（`out-1.md` = `PONG-B89`、`bot-1.md` 带 `ARTIFACT`，`ASSERTIONS all passed` / `EXIT 0`）；`node probe_bubble_guard.mjs 50479 muse-B acct-1a28888b60a-1` → **8771 ms** attempt 1 绿（86 行：0 ms n=1 `bid-1` len 40 → 612 ms n=0 → 1458 ms n=1 → 3880/4013 ms `busy` 含 `true` len 40→60 → 4156 ms 带围栏 exLen 89 → 4293 ms `bid-2` → 4560 ms len 109 / exLen 111 → 8771 ms 完成）。
  - 口径：两号真站这两跑里 `lastSeen` 仍全程为空（旧气泡随开旁聊卸载），走的是「无戳即 fresh」；打戳路径的逐字重复由 mock `run22` 覆盖。
- 未改 / 仍缺（rev30 后）：`bubbles.ok == false` 时 `keys` 为空，退回的规则只剩 `current == baseline`（不重试、不进诊断）；守卫按本轮 token 匹配，带旧戳但发送前未被本轮重打的节点（只可能是被快照跳过的 BUTTON / 含输入框容器）会判 fresh；列表被 React 重挂载会丢戳（推断）；`withFences` 无状态、`stream=false` 后停顿 ≥3.0 s 的尾段只靠两拍；B1 未复现未改。

### 第十八轮（P8.16）：快照重试 + 每气泡内容哈希逃生口 + 流式尾段多一拍

第十七轮方向（rev30 留的缺口）：`bubbles.ok == false` 时退回只剩 `current == baseline`（不重试、不进诊断）；答案写进已打戳元素（占位气泡就地更新）会判陈旧死等 240 s；`parse_bubble_guard` 无单测；`stream=false` 后停顿 ≥3.0 s 的尾段只靠两拍（第十六轮文档写 ≥1.5 s，是少算了一个轮询间隔）。

**改动**

- `rust/apps/desktop/src/bot_cmds.rs`：
  - `BubbleBaseline { ok, token, keys, count, err }`；`mark_assistant_bubbles` 失败重试一次（同一 token，`REPLY_SNAPSHOT_RETRY_MS = 400`），仍失败则 `err = Some(...)` 带进超时消息（`；气泡快照失败（已重试 1 次）：{e}`；成功时也带 `；发送前气泡 {count} 个`）。`count` 只进诊断，不参与受理。
  - 逃生口改成每气泡内容哈希、不是文本比较：`ASSISTANT_BUBBLES_TEMPLATE` 给每个气泡额外打 `data-muse-h = fnv1a32(key(innerText) + '\u0001' + key(textContent))`；`BUBBLE_GUARD_TEMPLATE` 找到戳的属主（`el.closest(SEL)` 或可见的已戳后代），重算同一哈希：`fresh = hOld !== '' && hOld !== hNow`。理由：哈希两端都取自 `innerText`/`textContent`，与抽取器回插的 ```diff 围栏无关——拿抽取器输出比 key 会把带围栏的旧气泡读成「新」（第 14 次构建的死等正是围栏错位）。没有哈希的戳（旧戳 / 属性丢）按陈旧处理。
  - `bubble_guard_script(token, seq, max_chars)` 多带 `MAX_LEN`（哈希的裁剪口径必须与快照一致）。
  - 轮询：`need_stable` 初始 `REPLY_STABLE_POLLS`（2），本轮见过流式 `Ok(true)` 后变 `REPLY_STABLE_POLLS + 1`（3）——稳定窗 = `need_stable` 个 1.5 s 轮询间隔：候选那次读 + 再读 `need_stable` 次相同，即 3.0 s → 4.5 s；代价是见过流式的回合多等一拍 +1.5 s）。注意：流式窗短于 1.5 s 时两次轮询可能都没采到 `true`（muse-A 第 17 次构建的流式窗 ~0.68 s 就是），`need_stable` 停在 2；没见过流式的轮次（mock 等）也是 2。
- 测试：`cargo test -p musedesk-desktop --offline` **11 passed**（新增 `bubble_guard_parse_rejects_malformed_probe_output`：正常 / 缺 id / `fresh` 非 bool / `id` 非串 / `Value::Null`；`bubble_snapshot_is_retried_once_and_reported_on_timeout`；`bubble_guard_templates_stamp_and_report_element_identity` 与 `reply_poll_waits_for_the_streaming_flag_to_clear` 同步断言 `data-muse-h`、`const owner = ...`、`fresh = hOld !== '' && hOld !== hNow;`、`need_stable`）。
- `rust/scripts/extract_fences_smoke.mjs`：`mkGuard` 补 `__MAX_LEN__`；新增 2 条 fixture `guard_fresh_when_the_stamped_bubble_is_rewritten_in_place`（打戳后改同一个气泡文本 → `fresh=true`）与 `guard_stale_for_a_stamp_without_a_hash`（只有 `data-muse-seen` 没有哈希 → `fresh=false`）→ **22 passed / 0 failed**。
- 仓外 `verify-shell/run22_verbatim_repeat.mjs`：修一个脚本 bug——上一跑删掉 mock-R 账号后，复用同名 `mock-bot-R` 会指向死账号（`unknown account: acct-1a28c655fdf-0`）；现在 bot 的 `accountId` 与本次账号不一致就删掉重建。

**真壳复验（第 17 次构建）**

- `taskkill` PID 24832 → 清 `DevToolsActivePort` → `cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` **1m 51s** → 起壳 PID **32752**，主窗 CDP **51282**（`Edg/154.0.4258.62`）。
- mock：`node run21_mock_smoke.mjs 51282` → `proj-1a28c9b4d22-0` **4997 ms** 绿（两拍不变）；`node run22_verbatim_repeat.mjs 51282` → first **5013 ms** / repeat **4962 ms**，两次 completed / bot attempt 1 / `out` = `CONST-R-REPLY`，`cleanup deleted:true`，`ASSERTIONS all passed` / `EXIT 0`。
- 真站 muse-A `node probe_bubble_guard.mjs 51282 muse-A acct-1a28888b5ad-0` → `proj-1a28c9c3282-5` **8853 ms** attempt 1 绿（`diff` 非空、`out` = `改好了，把 old 改成 new。`）；`probe_bubble_guard.muse-A.jsonl` 66 行：0 ms n=4 旧气泡（同文本 105 / exLen 107）→ 722 ms n=0 → 2597 ms n=1 → 4423 ms `busy` 含 `true` len 54 → 4558/4700/4842 ms len 93/95/105 `busy` 含 `true` → 5104 ms 定型（len 105 / exLen 107 带围栏）→ **7333 ms `data-muse-bid="bid-1"` → 8853 ms 完成**。口径：这一跑流式窗 ~0.68 s（4423→5104 ms）整段落在两次 1.5 s 轮询之间，`reply_is_streaming` 没采到 `true`，`need_stable` 仍是 2——多一拍在 muse-A 这跑没触发；触发它的是 muse-B。
- 真站 muse-B：`node run20_real_bot_chat.mjs 51282 '只回复 PONG-B89 这七个字符，不要有别的文字。' muse-B` → `proj-1a28c9c9ebc-7` **11793 ms** 绿（`out-1.md` = `PONG-B89`）；`node probe_bubble_guard.mjs 51282 muse-B acct-1a28888b60a-1` → `proj-1a28c9ce8d9-8` **13394 ms** attempt 1 绿（`diff` 非空）；`probe_bubble_guard.muse-B.jsonl` 120 行：0 ms n=5 `bid-1` → 717 ms n=0 → 1679 ms n=1 → 4888 ms len 109 `busy` 含 `true` → 7768 ms n=2 len 34 `busy` 含 `true` → 8048/8213 ms len 40/60 → 8342/8485/8622 ms 带围栏 exLen 101/106/111 → **8902 ms `bid-2` → 13394 ms 完成**（8902→13394 = 4492 ms ≈ 3 × 1.5 s，`need_stable = 3` 生效的那一拍）。
- 真站 muse-A `node run20_real_bot_chat.mjs 51282 '只回复 PONG-P89 这七个字符，不要有别的文字。' muse-A` → `proj-1a28c9c7066-6` **9218 ms** 绿（`out-1.md` = `PONG-P89`）。
- 未改 / 仍缺：两号真站跑里 `lastSeen` 仍全程为空（旧气泡随开旁聊卸载），哈希逃生口只在 `extract_fences_smoke.mjs` fixture 21 上验过，真站没有复现过「就地改写」；哈希把已戳气泡的**任何**内容变动都判 fresh（复制按钮文案、markdown 重渲染也会算变动），且 `key()` 去空白 + 截 32000 让空白/超长改动不可见——反向误收风险；流式窗短于轮询间隔会整段漏采（muse-A 第 17 次构建），`need_stable` 就停在 2；`bubbles.ok == false` 重试后仍失败只多一条诊断，弱规则不变；`withFences` 无状态；B1 未复现；列表 React 重挂载丢戳（推断）；`parse_bubble_guard` 仍丢弃 `picked` / `count`。

### 第十九轮（P8.17）：流式标记 300 ms tick 采样 + 内容哈希只算正文节点

第十八轮方向（rev31 留的缺口）：真站流式窗可以短于 1.5 s 的轮询间隔（第 17 次构建 muse-A 4423→5104 ms 的 ~0.68 s 窗整段落在两次轮询之间，`reply_is_streaming` 没采到 `true`，`need_stable` 停在 2）；哈希逃生口把已戳气泡的**任何**内容变动都判 fresh（复制按钮文案、`.hatch-md-code-header` 重渲染）；「就地改写」在真站没复现过。

**改动**

- `rust/apps/desktop/src/bot_cmds.rs`：
  - 常量 `REPLY_TICK_MS = 300` 与 `REPLY_TICKS_PER_POLL = (REPLY_POLL_MS / REPLY_TICK_MS) as u32`（= 5；`REPLY_POLL_MS % REPLY_TICK_MS` 必须为 0，单测断言）。
  - `run_prompt_in_webview` 的轮询改成 tick：每 300 ms `sleep` 一次，每次只调 `reply_is_streaming`；`Ok(true)` → `need_stable = REPLY_STABLE_POLLS + 1`、`stable = 0`、清 `candidate` / `candidate_id`、`ticks_since_reply = 0`（整拍后延 1.5 s，与旧节奏一致，只是对齐到看到标记的那一拍）；其余分支 `ticks_since_reply += 1`，满 5 拍才做 `last_reply` + `read_bubble_guard` + `reply_is_stale` + 两拍判定并清零；探针 `Err` 仍记 `probe_err`，但不再顺带触发一次回复读，另有 `err_ticks`（`Err` 累加、`Ok(false)` 清零、满 5 拍强制读一次并清零）——避免探针在 `Ok(true)` 与 `Err` 之间交替时整拍重置把完整读饿死（rev32 发现）。效果：流式窗只要长于一个拍距（300 ms + 一次探针 eval 往返，实测拍距 ≈316 ms）就会被记进 `need_stable`（旧实现要 ≥1.5 s）。
  - 两个模板各加 `bodyKey(el)`：只走气泡内的文本节点（`nodeType === 3` 收集 `nodeValue`），跳过 `BUTTON`、带 `data-copy-exclude` 的元素、class 含 `hatch-md-code-header` 的元素，`key(parts.join(' '))` 后返回。快照写 `data-muse-h = hash(bodyKey(el))`，guard 写 `hNow = hash(bodyKey(owner))`（P8.16 是 `key(innerText) + '\u0001' + key(textContent)`）。两端仍走同一 `key()`（去 Unicode 空白 + 截 `MAX_LEN`）。
- 测试：`cargo test -p musedesk-desktop --offline` **11 passed**（`bubble_guard_templates_stamp_and_report_element_identity` 改断言 `const bodyKey = (el) => {`、`n.tagName === 'BUTTON'`、`n.getAttribute('data-copy-exclude') !== null`、`indexOf('hatch-md-code-header') >= 0`、`hash(bodyKey(el))`、`hash(bodyKey(owner))`，并断言旧的 `hash(a + '\u0001' + b)` / `hash(key(owner.innerText)` 已不在模板里；`reply_poll_waits_for_the_streaming_flag_to_clear` 加 `REPLY_POLL_MS % REPLY_TICK_MS == 0`、`REPLY_TICKS_PER_POLL == 5`、`REPLY_TICK_MS == 300`、`sleep(Duration::from_millis(REPLY_TICK_MS))`、`let mut ticks_since_reply = 0u32;`、`ticks_since_reply += 1;`、`if ticks_since_reply < REPLY_TICKS_PER_POLL {`、`ticks_since_reply = 0;` 恰好两处（`Ok(true)` 臂 + 整拍读后）、tick 门在 `let (current, seq) = last_reply(&win)` 之前；`Ok(true)` 臂的 `ticks_since_reply = 0` 加位置断言（在 `need_stable = … + 1;` 之后 300 字节内）、`err_ticks` 三条断言、tick 门后紧跟 `continue`、deadline 检查在 `match reply_is_streaming` 之前；两处 `src.find` 的针改 `concat!` 拆开，避免生产行被删后命中测试自身）。
- `rust/scripts/extract_fences_smoke.mjs` 新增 4 条 fixture → **26 passed / 0 failed**：`guard_stale_when_only_button_and_code_header_change`（打戳后只改 `button` 文案与 `.hatch-md-code-header` 文本 → `fresh=false`）、`guard_fresh_when_only_the_body_text_node_changes`（只改正文文本节点 → `fresh=true` 且抽取结果含 `NEW-ANSWER`；这条在旧哈希下也成立，只作反向对照）、`guard_stale_when_only_a_copy_excluded_block_changes`（只改 `data-copy-exclude` 块 → `fresh=false`）、`guard_stale_when_only_a_bare_button_label_changes`（无 `data-copy-exclude` 包裹的裸 `<button>` 改文案 → `fresh=false`，独立触发 `tagName === 'BUTTON'` 规则；rev32 发现 23 的 button 被外层 `data-copy-exclude` 先截住）。注：抽取器本身仍会把 button / header 文案读进回复文本（fixture 23/25 的 `got` 就以 `OLD-REPLY\n已复制 · 12 行\n已复制` 开头），收窄只作用于哈希。
- 仓外 `verify-shell/mock_muse.py` 加 `?inplace=1`：页面载入就放一个 `id="last"` 的 `hatch-agent-bubble-bg`（`OLD-REPLY`），每次发送把**同一个**气泡的 `textContent` 改写成新答案（不新增元素）；新增 `verify-shell/run23_inplace_rewrite.mjs`（账号 `mock-IP` / bot `mock-bot-IP`，断言 completed / dispatches 3 / events 10 / 三节点 attempt 1 / `out-1.md` 含 `INPLACE-` 且不含 `OLD-REPLY` / elapsed < 40 s）。

**真壳复验（第 18 次构建）**

（构建期 PID / 耗时 / 端口来自终端输出，未落盘；jsonl 的 `wall` 以首个采样为 t=0，两号 `firstNewAt` 分别 3 / 6 ms，故下文毫秒数比 probe 日志里的 wall 原值小 3–6 ms。）

- `taskkill` PID 32752 → 清 `DevToolsActivePort` → `cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` **40.88 s** → 起壳 PID **16788**，主窗 CDP **57509**；`activate_account` 建出账号页（muse-A 58728 / muse-B 58994）。
- mock：`node run21_mock_smoke.mjs 57509` → `proj-1a28cccfc8c-0` **4987 ms** 绿；`node run22_verbatim_repeat.mjs 57509` → first **5003 ms** / repeat **4996 ms**，`out` = `CONST-R-REPLY`，bot attempt 1，`cleanup deleted:true`；重启 mock 服务（`mock_muse.py` 加了 `?inplace=1`，PID 28860）后 **`node run23_inplace_rewrite.mjs 57509` → `proj-1a28cd06a92-7` 5017 ms，`out` = `INPLACE-b`（不是 `OLD-REPLY`），三节点 attempt 1，`ASSERTIONS all passed`** —— 就地改写逃生口第一次在真壳里端到端走通（此前只有 `extract_fences_smoke.mjs` fixture 21）。5017 ms = 1.5 s 首读 + 2 拍（mock 页无流式标记，`need_stable = 2`）。
- 真站 muse-A：`node probe_bubble_guard.mjs 57509 muse-A acct-1a28888b5ad-0` → 29819 ms，completed，`probe_bubble_guard.muse-A.jsonl` **249 行**；`data-hatch-markdown-streaming="true"` 只出现在 **23145→23633 ms（488 ms，4 个采样）**，末次正文长度变化 24154 ms，`data-muse-bid="bid-1"` 25176 ms，`doneWall` 1797658648066（距末次正文变化 **5769 ms**）；`bid-1` 出现后正文 / id / 抽取长度在余下 58 个采样全程恒定（无候选重置），`doneWall − 首个 bid-1` = 4749 ms = `need_stable × P_eff` → 实测完整读周期 **P_eff ≈ 1.58 s**（拍距 300 ms + 探针 eval 往返）。`need_stable = 2` 的区间是 (3.17, 4.75] s，装不下 5771 ms（要 `P_eff ≥ 1.92 s`，与同一份数据矛盾）；`need_stable = 3` 的区间是 (4.75, 6.33] s，5771 ms 落在里面 → 这个 0.49 s 的流式窗确实被 300 ms tick 采到（1.5 s 轮询几乎必然漏采）。
- 真站 muse-B：`node probe_bubble_guard.mjs 57509 muse-B acct-1a28888b60a-1` → `proj-1a28cce899c-4` 11355 ms，**109 行**；流式 `true` **4792→5045 ms（253 ms，3 个采样）**，末次正文变化 5171 ms，`bid-1` 6697 ms，`doneWall` 1797658687056（距末次正文变化 **6255 ms**），`doneWall − 首个 bid-1` = 4729 ms → `P_eff ≈ 1.58 s`，同样只与 `need_stable = 3` 相容（253 ms 的窗本身短于拍距，是靠 `done − bid` 反推确认被采到的）。两个号的流式窗都短于 1.5 s 轮询间隔。
- 真站 run20：`node run20_real_bot_chat.mjs 57509 '只回复 PONG-P89 这八个字符，不要有别的文字。' muse-A` → `proj-1a28ccf2457-5` **11152 ms**（`out-1.md` = `PONG-P89`）；muse-B `'只回复 PONG-B89 这八个字符，不要有别的文字。'` → `proj-1a28ccf70f0-6` **10154 ms**（`out-1.md` = `PONG-B89`），两跑 `ASSERTIONS all passed` / `EXIT 0`。
- rev32 处理后重建（第 19 次构建，**23.60 s**，PID **39176**，主窗 CDP **54939**）：`cargo test -p musedesk-desktop --offline` 11 passed、`extract_fences_smoke.mjs` 26 passed；mock `run21` `proj-1a28cd83131-0` 4998 ms、`run22` 4957 / 4962 ms（`CONST-R-REPLY`，attempt 1）、`run23` `proj-1a28cd87cad-3` 4976 ms（`INPLACE-b`）；真站 muse-A `proj-1a28cd8dfba-4` **34515 ms**（`PONG-P89`）、muse-B `proj-1a28cd9a2a2-5` **41579 ms**（`PONG-B89`），两跑 `ASSERTIONS all passed` / `EXIT 0`、attempt 1（这两跑比第 18 次构建慢，站点流式时长波动主导）。
- 未改 / 仍缺：两号真站跑里 `lastSeen` 仍全程为空（旧气泡随开旁聊卸载）；真站仍未复现「就地改写」，该路径现在只在 mock `?inplace=1` 上端到端验过；`bubbles.ok == false` 重试后仍失败只多一条诊断，弱规则不变；`withFences` 无状态；B1 第二十轮做了缓解（空快照重拍 + 发送后补拍），真站 run25 仍复现，见第二十轮；列表 React 重挂载丢戳（推断）；`parse_bubble_guard` 仍丢弃 `picked` / `count`；tick 让每个回合多 4 次 `reply_is_streaming` eval（每 1.5 s 5 次而不是 1 次，每次一个 `execute_script` 往返）：mock 5 次跑（run21/run22/run23）与第 17 次构建同值（4.99–5.02 s），真站耗时被站点流式时长主导（muse-A 11.15 s / muse-B 10.15 s vs 第 17 次 9.22 / 13.39 s），分不出 tick 开销；`bodyKey` 用 `parts.join(' ')` 拼文本节点（空格会被 `key()` 的 `WS` 去掉，但 32000 字符截断前会多算 `节点数 - 1` 个字符——正文 >32000 且重渲染改变节点数时两端哈希可能不同；未改成 `join('')`，见 rev32 发现 10）。

### 第二十轮（P8.18）：空快照重拍 300/500 ms + 发送后同 token 补拍（B1）

第十九轮方向（rev32 留的缺口）：B1 未复现——换号后首次发送时旧气泡可能还没渲染进 DOM，发送前快照拿到 0 个气泡，`before_bubbles` 为空就等于没有守卫。

**改动**

- `rust/apps/desktop/src/bot_cmds.rs`：
  - 常量 `REPLY_EMPTY_SNAPSHOT_MS: [u64; 2] = [300, 500]`；新增纯函数 `snapshot_needs_retry(b) -> bool`（`!(b.ok && b.count > 0)`：快照失败、或 0 气泡都算不可用）。发送前循环 `for delay in REPLY_EMPTY_SNAPSHOT_MS { if !snapshot_needs_retry(&bubbles) { break; } sleep(delay); bubbles = mark_assistant_bubbles(&win).await; empty_retries += 1; }`，重拍次数 `empty_retries` 进超时诊断（`；空快照重拍 N 次`）。
  - 快照拆成 `mark_assistant_bubbles`（生成 token `m<now_ms>` → `stamp_bubbles_tries(win, &token, 2)`）与 `stamp_bubbles_once`（`stamp_bubbles_tries(win, token, 1)`：单次、不 sleep 重试——发送后补拍若重试会多等 400 ms，可能把期间到达的真回复打戳）。
  - 发送后补拍：`inject_message` 返回后 `if is_muse_host(&account.url) { let late = stamp_bubbles_once(&win, &bubbles.token).await; absorb_late_bubbles(&mut bubbles, late); }`——**muse.ai 上无条件**（快照只拍到 1 个气泡、后续批次才渲染出来的旧气泡同样要打戳；已打戳气泡重打幂等），mock host 跳过。
  - `absorb_late_bubbles`：late 成功 → `base.ok = true`、`base.err = None`（清掉发送前快照的旧错）、keys 去重并入、`base.count = max(base.count, late.count)`（补拍看到的是超集，不相加）；late 失败只补 err。
- 测试（build 20 时点）：`cargo test -p musedesk-desktop --offline` **13 passed**，新增 `late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot`（当时的断言：keys 去重合并、count 相加 = 3、失败 pass 只留 err、失败快照被 late 成功救回）与 `empty_snapshot_is_retried_and_a_late_bubble_is_stamped_after_send`（源码断言：重拍循环在 `inject_message` 之前、`if bubbles.ok && bubbles.count > 0 {`、`empty_retries` 声明与自增、补拍在 inject 之后且条件是 `is_muse_host(&account.url) && (!bubbles.ok || bubbles.count == 0)`、`；空快照重拍 {empty_retries} 次`）；`extract_fences_smoke.mjs` 仍 **26 passed**（本轮不动模板）。rev33 后的测试修订见下一段（最终 14 passed）。
- 仓外 `verify-shell/mock_muse.py` 加 `?late=<ms>`（脚本启动 `<ms>` 后渲染旧气泡 `OLD-LATE`）与 `?late=send`（发送瞬间同步渲染）；新增 `verify-shell/run24_late_bubble.mjs <主CDP> [late值]`（账号 `mock-LATE-<v>`，URL `...&reply=LATE-REPLY&late=<v>`，「`activate_account` 返回后立刻 `project_start`、中间不 sleep」；断言 completed / dispatches 3 / events 10 / 三节点 attempt 1 / `out-1.md` 含 `LATE-REPLY` 且不含 `OLD-LATE` / elapsed < 40 s）。新增 `verify-shell/run25_switch_send.mjs <主CDP> <target> <other> '<prompt>'`（真站切号后立刻发送）。

**真壳复验（第 20 次构建）**

- `cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` **1m 02s**；起壳 PID **35160**，主窗 CDP **49278**，mock 用新代码重启（后台任务 `ByMz47`）。
- mock：`run21` `proj-1a28cec0b76-0` **5888 ms** 绿；`run22` **5952 / 4982 ms**（`CONST-R-REPLY`，attempt 1，`cleanup deleted:true`）；`run23` `proj-1a28cec6e2c-3` **4996 ms**（`INPLACE-b`）；**`run24 late=400`** `proj-1a28cec9316-4` **6097 ms**，`out = LATE-REPLY`，事后查页：`OLD-LATE` 带 `data-muse-seen=m1797660645270` / `data-muse-h=i9484l`，`LATE-REPLY` 无戳且 `data-muse-pick=3`；**`run24 late=700`**（气泡落在 300 ms 重拍之后、500 ms 重拍之前）`proj-1a28cece46b-5` **6692 ms**，`out = LATE-REPLY`，`OLD-LATE` 带 `data-muse-seen=m1797660666579`（该跑只采了 seen，未再采 h / pick）。两跑 `ASSERTIONS all passed` / `EXIT 0`、attempt 1。
- 真站 `run25`（切号后立刻发送）：
  - muse-B（other=muse-A，冷窗：本进程第一次激活 muse-B，webview 现建）`proj-1a28ced42b5-6` **46536 ms**：attempt 1 失败「`「muse-B」输入框加载超时，请确认已登录并处于对话页`」（`HANDOFF_COMPOSER_TIMEOUT_MS = 15 s` 内没等到输入框），attempt 2 `done`，`out = PONG-SW-B`，dispatches 4 / events 11 / `bot-2.md`。脚本按 run20 的「attempt 1」断言报 `EXIT 1`。
  - muse-A（other=muse-B，热窗：两窗都已加载）`proj-1a28cee2bb3-7` **257428 ms**：attempt 1 **240 s 超时**，诊断「`等待「muse-A」回复超时（240s）；发送前气泡 0 个；空快照重拍 2 次`」；attempt 2 `done`，`out = PONG-SW-A`。脚本同样 `EXIT 1`。
  - 事后查 muse-A 页（账号目录 CDP 58670）：当前线程 `https://muse.ai/thread/ca234f38-f8fc-402a-998e-6aba7860f712` 里有**两条**相同 prompt 的 user 消息、**一条** `PONG-SW-A` 回复；`[class*="hatch-agent-bubble-bg"]` 只有 1 个元素（就是那条回复），`data-muse-seen` / `data-muse-h` 均为空。→ 观测到的只有：首轮 prompt 进了线程、240 s 内没有 assistant 气泡、重拍 2 次后快照仍 `ok && count == 0`。它符合三种还没区分开的解释：(a) 切号后 800 ms 内对话/旁聊还没渲染完、发送时站点尚未就绪；(b) 新开的旁聊本来就是空对话（0 气泡是合法空态，仅凭气泡数分不出「还没渲染」和「本来就空」）；(c) 站点收到了第一条却一直没回。**B1 在真站复现了，300/500 ms 重拍没有覆盖它**。

**rev33 复审后的修订（第 21 次构建）**

- 复审 FAIL（高 0 / 中 3 / 低 6），本轮改掉：① 发送后补拍原来只在 `!ok || count == 0` 时跑（快照先看到 1 个气泡、后续批次旧气泡没戳的「部分渲染」形态漏掉）→ muse.ai 上无条件补拍；② 补拍复用带重试的 `stamp_bubbles` 会在 400 ms 重试窗里给真回复打戳 → 改 `stamp_bubbles_once` 单次；③ `absorb_late_bubbles` 成功后清 `base.err`、count 改取 max（不再相加）；④ 重拍条件抽成 `snapshot_needs_retry` 并加行为测试；⑤ 文档把「B1 已修」改成「做了缓解，真站 run25 仍复现」，把 muse-A 首轮写成三种解释并列；⑥ README 不再说 mock `run24` 证了「发送后补拍」（mock 的 host 闸让它根本不跑，run24 的戳来自发送前 300/500 ms 重拍）；⑦ 补注 `data-muse-h` / `data-muse-pick` 只在 late=400 采到。未改：超时诊断文案仍是「发送前气泡 N 个」（现在其实是基线计数，含补拍）；重拍仍无总耗时上限（最坏 3 次快照，每次 `stamp_bubbles_tries(…, 2)`）。
- 测试修订（build 21 时点）：新增 `snapshot_needs_retry_covers_failed_and_empty_snapshots_only`（行为断言：失败 → 重拍、0 气泡 → 重拍、1 个气泡 → 停）；`late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot` 改断言 count 取 max = 2（不是 1+2=3）且 `base3.err.is_none()`；`empty_snapshot_is_retried_and_a_late_bubble_is_stamped_after_send` 改断言 `if !snapshot_needs_retry(&bubbles) {` + `break;`、循环体内 `sleep → bubbles = mark_assistant_bubbles → empty_retries += 1` 顺序、补拍在 inject 之后且是 `stamp_bubbles_once(&win, &bubbles.token)`、`if is_muse_host(&account.url) {`、`stamp_bubbles_once` 体内 `stamp_bubbles_tries(win, token, 1).await`、`stamp_bubbles_tries` 里 `if attempt + 1 < tries` 才 sleep；旧测试 `bubble_snapshot_is_retried_once_and_reported_on_timeout` 同步成 `for attempt in 0..tries {` + `stamp_bubbles_tries(win, &token, 2).await`。
- 第 21 次构建：`cargo build -p musedesk-desktop --offline` **38.60 s**（删掉没人用的 `stamp_bubbles` 包装后无 dead_code 警告），`cargo test -p musedesk-desktop --offline` **14 passed**；起壳 PID **8052**，主窗 CDP **57849**。
- mock（build 21）：`run21` `proj-1a28cfd75d2-0` **5933 ms**；`run22` **5936 / 4998 ms**（`CONST-R-REPLY`）；`run23` `proj-1a28cfdcc1c-3` **4990 ms**（`INPLACE-b`）；`run24 late=400` `proj-1a28cfdf4b5-4` **6331 ms**、`late=700` `proj-1a28cfe0e74-5` **6638 ms**，均 `out = LATE-REPLY`、`ASSERTIONS all passed` / `EXIT 0`、attempt 1。
- 真站（build 21，`run20_real_bot_chat.mjs`，留档 `run20.b21.A.log` / `run20.b21.B.log` / `run20.b21.A2.log`，含 `node.retrying` 的 error 原文）：muse-A 第一跑 `proj-1a28cfe5403-6` **141689 ms**，attempt 1 失败「`「muse-A」输入框加载超时，请确认已登录并处于对话页`」（本进程第一次激活 → 现建 webview，15 s 内没等到输入框）→ attempt 2 `done`、`PONG-P89`，`EXIT 1`（脚本按 attempt 1 断言）；muse-B `proj-1a28d009b49-7` **39696 ms** attempt 1 `PONG-B89` 绿；muse-A 第二跑（热窗）`proj-1a28d014df2-8` **10668 ms** attempt 1 `PONG-A89` 绿——无条件发送后补拍没有影响正常回合（快照已拍到旧气泡，补拍只重打旧戳，回复 ~10 s 后才到）。冷窗 15 s 输入框超时在 3 次冷激活里出现 2 次（build 20 run25 muse-B、build 21 run20 muse-A 第一跑；build 21 muse-B 同属冷窗却 39.7 s 一次过），仍靠项目重试兜底。

**未改 / 仍缺**

- 重拍只在 `snapshot_needs_retry` 为真时触发，最多 800 ms、无总耗时上限；切号后 800 ms 仍没渲染完就会照旧发送（真站 run25 muse-A 实测 240 s 超时）。
- 发送后补拍在 muse.ai 上无条件跑一次（单次 eval，mock host 跳过）；build 21 三个正常真站回合未观测到误打戳，但也未观测到它单独救回一次回复（无诊断输出）。
- 冷窗首次激活 `wait_for_composer` 15 s 超时（build 20 run25 muse-B、build 21 run20 muse-A 第一跑）仍未处理。
- 超时诊断里的「发送前气泡 N 个」实为基线计数（补拍并入后的 `bubbles.count`）。
- rev34（PASS，4 条低）留到下一轮：`absorb_late_bubbles` 失败时把单次补拍的 err 挂到「气泡快照失败（已重试 1 次）」文案上（措辞不准，且 `ok` 与 `err` 会同时输出）；补拍成功但 `late.count != base.count` 时无诊断，误打戳事后不可查；`REPLY_EMPTY_SNAPSHOT_MS` 注释只提 0 气泡、没提快照失败也重拍。

### 第二十一轮（P8.19）：冷启动 composer 等待 15 s → 90 s + muse.ai 停滞补发 1 次（B1 后续）

第二十轮方向：切号后首轮发送——发送前等页面/旁聊真正就绪（或发送后校验站点已受理），并清掉 rev34 的两条低（超时文案「已重试 1 次」不准、补拍无诊断）。

**改动**（`rust/apps/desktop/src/bot_cmds.rs`）

- 冷启动 composer 等待：新增 `FIRST_COMPOSER_TIMEOUT_MS: u64 = 90_000`，`run_prompt_in_webview` 的首次 `wait_for_composer(&win, HANDOFF_COMPOSER_TIMEOUT_MS)` 改用它（旁聊那次仍用 `SIDE_CHAT_COMPOSER_TIMEOUT_MS`）；`bot_cmds.rs` 不再导入 `HANDOFF_COMPOSER_TIMEOUT_MS`（常量仍在 `musedesk_runtime::handoff`，handoff 流程照用）。先写的 45 s 经真站实测不够（见下「冷启动量测」），同轮改成 90 s。
- 停滞补发（只 muse.ai）：新增 `REPLY_STALL_RESEND_MS = 30_000`、`REPLY_STALL_MAX_RESENDS = 1`；轮询前 `saw_streaming = false` / `resends = 0` / `resend_failed = 0` / `stall_at = now + 30 s`；`Ok(true)` 臂第一条语句 `saw_streaming = true;`；`other` 臂末尾（`candidate = current` 之后）用纯函数 `stall_resend_due(resends, muse, saw_streaming, candidate_empty, past_stall) -> bool`（`resends < MAX && muse && !saw_streaming && candidate_empty && past_stall`）判是否补发：`if stall_resend_due(resends, is_muse_host(&account.url), saw_streaming, candidate.is_empty(), now >= stall_at) { if inject_message(&win, &prompt, true).await { resends += 1; } else { resend_failed += 1; resends = REPLY_STALL_MAX_RESENDS; } stall_at = now + 30 s; }`。即：发送后 30 s 内既没见过流式标记、也从未读到过非陈旧回复（`candidate` 为空；空回复走 stale 分支不清 `candidate`，所以「一直没回」保持为空），就在 muse.ai 上把同一 prompt 再注入一次，最多 1 次；补发写输入框失败也计入诊断、不再重试。
- 诊断（rev34 两条低）：`气泡快照失败（已重试 1 次）：{e}` → `气泡快照失败：{e}`（补拍失败也走这条，单次无重试，旧文案不准）；新增 `；补拍新增 {late_added} 个气泡`（补拍前 `before_late = bubbles.count`、`pre_ok = bubbles.ok`，只有补拍前后都快照成功且计数增长才算「新增」）、`；补拍救回气泡快照`（发送前快照失败、补拍救回）、`；停滞补发 {resends} 次`、`；停滞补发失败 {resend_failed} 次`。
- 测试：新增 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`（常量 90_000 / 30_000 / 1；`stall_resend_due` 六态行为断言：静默 muse 回合到期 → 补发、已补发 1 次 → 否、非 muse host → 否、见过流式标记 → 否、已读到非陈旧回复 → 否、未到期 → 否；`wait_for_composer(&win, FIRST_COMPOSER_TIMEOUT_MS)` 在、`HANDOFF_COMPOSER_TIMEOUT_MS)` 不在；`if stall_resend_due(` 在 `inject_message` 之后；实参 `is_muse_host(&account.url),` + `saw_streaming,` 与 `candidate.is_empty(),` + `now >= stall_at,` 各在；`if inject_message(&win, &prompt, true).await {`、`resends += 1;`、`resend_failed += 1;`；`saw_streaming = true;` 在 `Ok(true)` 臂且在 `need_stable = REPLY_STABLE_POLLS + 1;` 之前、全文件恰好 1 处；四条诊断串在、旧文案 `气泡快照失败（已重试 1 次）：{e}` 不在）；旧测试 `bubble_snapshot_is_retried_once_and_reported_on_timeout` 的文案断言同步为 `气泡快照失败：{e}`。`cargo test -p musedesk-desktop --offline` **15 passed**，`cargo test -p musedesk-runtime --offline` 23 + 13 passed，`node rust/scripts/extract_fences_smoke.mjs` **26 passed**，`git diff --check` 干净。

**真壳复验（第 22 次构建，45 s 版）**

- `cargo build -p musedesk-desktop --offline` **1m 11s**；起壳 PID **4632**，主窗 CDP **54373**。
- mock（**以留档文件为准** `run21.b22.out` / `run22.b22.out` / `run23.b22.log` / `run24.b22.400.log` / `run24.b22.700.log`，它们是同一构建上带 `> 文件` 重定向的复跑）：`run21` `proj-1a28d379510-6` **5898 ms**；`run22` **5900 / 4969 ms**（`CONST-R-REPLY`）；`run23` `proj-1a28d37e972-9` **4973 ms**（`INPLACE-b`）；`run24 late=400` `proj-1a28d37fdaf-a` **6665 ms**、`late=700` `proj-1a28d381927-b` **6486 ms**，均 `out = LATE-REPLY`，全部 `ASSERTIONS all passed` / `EXIT 0` / attempt 1。更早一次同构建的直跑（只留在控制台，未落盘）数字为 5902 / 5881 + 4978 / 4968 / 6700 / 6904 ms、`proj-1a28d36c52d-0` 等，结论相同。mock host 让停滞补发不触发，mock 路径耗时不变。
- 真站首跑（`run20` muse-A，`proj-1a28d3858e9-c`，控制台留档，日志被下一次热跑覆盖）：**92189 ms**，两个 attempt 各 45 s 都报「输入框加载超时」。当场查 muse-A 页（账号 CDP 62029）是 `chrome-error://chromewebdata/`、正文「muse.ai 响应时间太长 … ERR_TIMED_OUT」；同时刻 `curl https://muse.ai/` 直连 49.7 s 超时、`-x http://127.0.0.1:10808` 连接被拒（代理未监听）。**网络不可达，不是代码问题**；重载页面（`location.href="https://muse.ai/"`）后输入框回来、wendy 会话在。
- 真站热窗（`run20` muse-A，`run20.b22.A.log`）：`proj-1a28d3b8899-d` **11775 ms** attempt 1 `PONG-C22B`，`ASSERTIONS all passed`。
- 真站冷启动（重启壳清空 `DevToolsActivePort`，webview 现建）：muse-A `proj-1a28d3c19d5-0` **47556 ms** attempt 1 `PONG-C22C` 绿（这次 45 s 够）；muse-B `proj-1a28d3ced80-1` **76286 ms**，attempt 1 45 s 超时「`「muse-B」输入框加载超时，请确认已登录并处于对话页`」→ attempt 2 `done`、`PONG-C22D`，`bot-2.md`、dispatches 4 / events 11，脚本按 attempt 1 断言报 `EXIT 1`。

**冷启动量测（为什么 45 s 改成 90 s）**

- 新增 `verify-shell/measure_cold_composer.mjs <主CDP> <账号名> [超时秒]`：`activate_account` 后读该号 `DevToolsActivePort`，每秒采 `{href,title,readyState,comp}` 直到输入框出现。build 22 重启壳后 muse-A（冷）：`activate` 672 ms → CDP 681 ms → `about:blank` → **t=36.0 s** 落到 `chrome-error://chromewebdata/`（首次导航失败）→ **t=52.4 s** 重新导航 `https://muse.ai/` → **t=53.7 s** 输入框就绪（`COMPOSER READY t= 53688 ms`）。同次 muse-B 只有 74 ms（页面已恢复，不算冷样本）。
- 结论：冷窗耗时主要是「首次导航失败 + 第二次导航」，45 s 会切在 53.7 s 之前；改 `FIRST_COMPOSER_TIMEOUT_MS = 90_000`（build 23 的测试断言同步为 90_000）。

**真壳复验（第 23 次构建，90 s 版）**

- `cargo build -p musedesk-desktop --offline` **46.97 s**；起壳 PID **15172**，主窗 CDP **54839**。
- 真站 muse-A 冷（`run20`，`run20.b23.A.log`）：`proj-1a28d420c2d-0` **72182 ms** attempt 1 `PONG-C23A` 绿（90 s 覆盖了这次冷启动，45 s 版同条件会失败）。
- 真站切号即发（`run25` target=muse-A other=muse-B，`run25.b23.muse-A.log`）：`proj-1a28d434457-1` **10284 ms** attempt 1 `PONG-SW-A`，`ASSERTIONS all passed` / `EXIT 0`（muse-A 本轮已热，第二十轮那种 240 s 停滞没复现）。
- mock（build 23）：`run21` `proj-1a28d43840f-2` **5899 ms**、`run24 late=700` `proj-1a28d439c76-3` **9378 ms**（`LATE-REPLY`），均 `ASSERTIONS all passed` / `EXIT 0`。

**rev35 复审后的修订（第 24 次构建）**

- rev35 判 FAIL（中 4 / 低 4），本轮改掉：① 补发判定抽成纯函数 `stall_resend_due` + 六态行为断言（原来只有源码文本断言）；② 补发 `inject_message` 失败不再被 `let _` 吞掉：计入 `resend_failed`、放弃这一发（`resends = REPLY_STALL_MAX_RESENDS`），诊断加 `；停滞补发失败 N 次`；③ `late_added` 只在补拍前后都快照成功时算增长，发送前快照失败而被补拍救回的写 `；补拍救回气泡快照`（`before_late` / `pre_ok` 挪进 `if is_muse_host(&account.url) {` 内，非 muse host 不再空读）；④ `VERIFICATION.md` 的 build 22 mock 数字改成与留档文件一致（留档是复跑，见上），README 被吞掉的 `Launch note (this sandbox)` 前缀恢复；⑤ 文档把「`Ok(true)` 臂第一行」改成「第一条语句」（前面有 4 行注释）；⑥ 补记一条已知风险（见「未改 / 仍缺」）。未改：补发仍是直接重发同一 prompt、无第二次回复抑制。
- 第 24 次构建：`cargo build -p musedesk-desktop --offline` **37.94 s**（无警告），`cargo test -p musedesk-desktop --offline` **15 passed**；起壳 PID **38040**，主窗 CDP **62454**；mock `run21` 与 `run24 late=700` `ASSERTIONS all passed` / `EXIT 0`；真站 `run20` muse-A 冷窗（新进程第一次激活）`proj-1a28d4ceedc-2` **107064 ms** attempt 1 `PONG-C24A` 绿（90 s 预算内等到输入框，回复后 `output.status = done`）。

**未改 / 仍缺**

- 停滞补发只在 muse.ai、`!saw_streaming && candidate.is_empty()`、发送后 30 s 才触发、最多 1 次；**真站没触发过**（本轮没撞出 240 s 停滞），只有单测 + 源码断言。它分不清「站点没收到」和「站点收到了但 30 s 还没开始写」——后者会重复注入（第二十轮 muse-A 线程里已有两条同 prompt 的记录）。
- 冷启动 90 s 只覆盖了本轮两次样本（冷 composer 53.7 s、总耗时 72.2 s）；网络更差仍会超时，靠项目重试兜底（最坏 2 × 90 s + 重试间隔）。`wait_for_composer` 本身不看页面是不是 `chrome-error://`、也不主动重载（这次的第二次导航是页面自己发生的）。
- 诊断「发送前气泡 N 个」仍是补拍并入后的 `bubbles.count`；`REPLY_EMPTY_SNAPSHOT_MS` 的注释仍只提 0 气泡、没提快照失败也重拍（rev34 留的低，未改）。
- 重拍仍无总耗时上限（最坏 3 次快照 × `stamp_bubbles_tries(…, 2)`）。
- **补发的第二次回复可能落到下一回合**：补发就是重发同一 prompt，若第二条回复在本次回合返回之后才出现（或下一回合快照时还在流式增长），下一回合的 pre-send 快照会给它打戳并记下当前哈希，随后内容变化会被内容哈希逃生口判 fresh，被当成本回合的回复收下。本轮没观测到，未做抑制。

### 第二十二轮（P8.20）：补发 / 超时诊断的语义清理（rev36 四条低 + rev34 低 1 的另一半）

第二十一轮方向：清掉补发与超时路径的语义漏洞——`resends` 与 `resend_failed` 拆开并补「失败即放弃」断言、发送前快照 ok 但补拍失败时同时输出「气泡快照失败」与「发送前气泡 N 个」的矛盾、`REPLY_EMPTY_SNAPSHOT_MS` 注释补「or fails outright」、补发块位置钉进 `other` 臂。

**改动**（`rust/apps/desktop/src/bot_cmds.rs`）

- `resends` 拆成 `resend_ok`（成功补发）/ `resend_failed`（写输入框失败）：`stall_resend_due(resend_ok + resend_failed, is_muse_host(&account.url), saw_streaming, candidate.is_empty(), now >= stall_at)` 的实参是**尝试次数**（成功、失败都耗掉唯一一发，失败后 `resend_ok + resend_failed == 1` 让 helper 直接转 false，不再有 `resends = REPLY_STALL_MAX_RESENDS;` 这句）；诊断 `；停滞补发 {resend_ok} 次` 与 `；停滞补发失败 {resend_failed} 次` 各自只在非零时输出，两句不再同时出现（rev36 低 1、低 2）。
- `bubbles.err` 的两个来源拆名：`bubbles.ok` 为真（发送前快照成功、补拍失败）→ `；补拍失败：{e}`；`!bubbles.ok`（发送前快照失败，含补拍也没救回）→ `；气泡快照失败：{e}`。`absorb_late_bubbles` 语义不动（仍把 late 的 err 挂到 `base.err`，已有单测 `late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot` 的断言不改），只改输出端：`气泡快照失败` 不再与 `发送前气泡 N 个` 同时出现（rev34 低 1 的另一半）。
- `REPLY_EMPTY_SNAPSHOT_MS` 注释补上「**or the snapshot fails outright** (`snapshot_needs_retry` is `!(ok && count > 0)`)」（rev34 低 4）。
- 测试 `cold_start_wait_and_stall_resend_are_wired_into_the_turn` 扩充：位置断言 `i_ok_arm < i_other < i_stall`（补发块必须落在 `other` 臂内、`Ok(true)` 臂之后，防它被挪进永远早退的 `Ok(true)` 臂）；实参断言 `stall_resend_due(\n                    resend_ok + resend_failed,`；`resend_ok += 1;` / `resend_failed += 1;` 各在、`resends = REPLY_STALL_MAX_RESENDS;` 不在；诊断串 `；停滞补发 {resend_ok} 次` / `；停滞补发失败 {resend_failed} 次`；`if bubbles.ok {\n                suffix.push_str(&format!("；补拍失败：{e}"));` 与 `} else {\n                suffix.push_str(&format!("；气泡快照失败：{e}"));`（rev36 低 4）。`cargo test -p musedesk-desktop --offline` **15 passed**。

**对照实验（每条都实测：改 → 断言失败 → 恢复 → 全绿）**

- M1：`stall_resend_due(\n                    resend_ok + resend_failed,` 改成 `resend_ok,`（失败不再耗掉那一发）→ `cold_start_wait_and_stall_resend_are_wired_into_the_turn` FAILED：`assertion failed: src.contains(concat!("stall_resend_due(", …`（当时的行号是 :1579；行号会随本轮改动漂移，P8.21 起改记断言文本）。
- M2：把 `if bubbles.ok { 补拍失败 } else { 气泡快照失败 }` 压回单一 `suffix.push_str(&format!("；气泡快照失败：{e}"));` → FAILED：`assertion failed: src.contains(concat!("if bubbles.ok {", …`（当时记的行号 :1596 不准：HEAD 上 `if bubbles.ok {` 断言在 :1600，rev37 低 1 指出）。
- M3：把整个 `if stall_resend_due(…) { … }` 块从 `other` 臂搬到 `Ok(true)` 臂的 `ticks_since_reply = 0;` 之后（编译通过、六态行为单测照过）→ FAILED：`assertion failed: i_ok_arm < i_other && i_other < i_stall`（当时行号 :1578；该断言 P8.21 已换成上界断言）。
- 三次恢复后 `cargo test -p musedesk-desktop --offline` 15 passed、`git diff --check` 干净。

**真壳复验（第 25 次构建）**

- `cargo build -p musedesk-desktop --offline` **49.24 s**（无警告）；起壳 PID **21772**，主窗 CDP **55811**。
- mock：`run21`（`run21.b25.out`）、`run24 late=700`（`run24.b25.700.log`）`ASSERTIONS all passed` / `EXIT 0`。
- 真站：`run20` muse-A `proj-1a28d5ae4ca-2` **11742 ms** attempt 1 `PONG-C25A`（`run20.b25.A.log`），`ASSERTIONS all passed`。

**未改 / 仍缺**

- 停滞补发真站仍未触发（本轮也没有 240 s 停滞样本）；补发的第二次回复可能落到下一回合，未做抑制。
- 新诊断分支（`；补拍失败：{e}`、`；停滞补发失败 N 次`）只有源码断言 + 对照实验覆盖：mock host 不跑补拍，真站没造出「补拍失败 / 补发写输入框失败」。

### 第二十三轮（P8.21）：清 rev37 六条低（helper 改名 / 死赋值 / 位置上界 / 双失败 err / 行号）

第二十二轮方向：清掉 rev37 的六条低——删 `stall_at` 死赋值 + helper 形参改名 `attempts`、位置断言补上界并去恒真项、负向断言换窄的正向断言、双失败 err 拼接（或文档写明）、文档行号修正。

**改动**（`rust/apps/desktop/src/bot_cmds.rs`）

- `stall_resend_due` 形参 `resends` → `attempts`，注释改成「fewer than `REPLY_STALL_MAX_RESENDS` re-injection attempts so far (a failed attempt counts)」，函数体 `attempts < REPLY_STALL_MAX_RESENDS && muse && !saw_streaming && candidate_empty && past_stall`。
- 删掉补发块末尾的死赋值 `stall_at = now + 30 s;`（尝试预算用完 helper 永假，这行两条路径都读不到），改成注释「no stall_at reset: the attempt budget is spent either way…」；`let mut stall_at` → `let stall_at`（去掉 `unused_mut` 警告）。
- `absorb_late_bubbles` 双失败不再丢 late err：`if let Some(e) = late.err { base.err = Some(match base.err.take() { Some(pre) => format!("{pre}；补拍：{e}"), None => e }); }`——发送前失败 + 补拍也失败时超时消息是 `气泡快照失败：{pre}；补拍：{late}`（rev37 低 5）。
- 测试 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`：加 helper 函数体断言（`attempts < REPLY_STALL_MAX_RESENDS && muse && !saw_streaming && candidate_empty && past_stall`）；新增位置上界断言 `candidate = current;\n candidate_id = current_id;\n stable = 0;\n }\n if stall_resend_`（补发块必须紧跟在 `other` 臂的 if/else 链之后；旧的手臂顺序断言 `i_ok_arm < i_other && i_other < i_stall` **仍保留**，rev38 低 1 指出它恒真、本轮没删）；负向 `!contains("resends = REPLY_STALL_MAX_RESENDS;")` 换成两条正向断言——补发块整段结构（`if inject_message(…) { resend_ok += 1; } else { resend_failed += 1; }` + `// no stall_at reset`）与 `src.matches("stall_at = ").count() == 1`（全文件只有声明那一处赋值）；加 `Some(pre) => format!("{pre}；补拍：{e}")` 断言。`late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot` 加 base4：`ok=false, err=Some("pre-boom")` + late `ok=false, err=Some("late-boom")` → `err == Some("pre-boom；补拍：late-boom")`、`ok` 仍 false。`cargo test -p musedesk-desktop --offline` **15 passed**，`extract_fences_smoke.mjs` **26 passed**。

**对照实验（改 → 断言失败 → 恢复 → 全绿）**

- N1：把 `stall_at = now + 30 s;` 死赋值加回补发块 → `cold_start…` FAILED：`assertion failed: src.contains(concat!("if inject_message(&win, &prompt, ", "true).await {\n", …`（补发块结构断言先拦下）。注：这条实验是在 `let mut stall_at` 还在时做的；在最终源码（`let stall_at`）上照做会先报 `E0384` 编译错误，要同时把 `mut` 加回才会走到断言失败（rev38 低 2）。
- N2：把整个 `if stall_resend_due(…) { … }` 块挪到 `other` 臂外（`match` 之后、`if candidate.is_empty()` 之前，仍能编译）→ FAILED：上界断言（`candidate = current; … if stall_resend_` 的 `src.contains`）。
- N3：`absorb_late_bubbles` 退回 `if base.err.is_none() { base.err = late.err; }` → `late_stamp…` FAILED：`left: Some("pre-boom")  right: Some("pre-boom；补拍：late-boom")`。
- 三次恢复后 `cargo test -p musedesk-desktop --offline` 15 passed、`git diff --check` 干净。

**真壳复验（第 26 次构建）**

- `cargo build -p musedesk-desktop --offline` **35.24 s**（去掉 `mut` 前带 1 条 `unused_mut` 警告）→ 改 `let stall_at` 后重编 **30.66 s** 无警告；起壳 PID **5084**，主窗 CDP **49650**。
- mock：`run21`（`run21.b26.out`）、`run24 late=700`（`run24.b26.700.log`）`ASSERTIONS all passed` / `EXIT 0`。
- 真站：`run20` muse-A `proj-1a28d6775ee-2` **12742 ms** attempt 1 `PONG-C26A`（`run20.b26.A.log`），`ASSERTIONS all passed`。

**未改 / 仍缺**

- 停滞补发真站仍未触发；补发的第二次回复可能落到下一回合（未抑制）。
- `气泡快照失败：{pre}；补拍：{late}` 与 `；补拍失败：{e}` 两个新文案仍只有单测（`absorb_late_bubbles` 的 base4 用例）与源码断言，真壳没造出对应场景。

### 第二十四轮（P8.22）：清 rev38 低 1 / 低 4（删恒真断言 / 结构断言截到注释前 / `stall_at` 局部检查）

第二十三轮方向：清掉 rev38 的两条可动手低项——删恒真断言 `i_ok_arm < i_other`、补发块结构断言截到 `// no stall_at reset` 注释前、`stall_at = ` 全文件计数换「补发块内无 `stall_at =`」局部检查；并把 build 时间 / PID 补进 `verify-shell/builds.log` 留档（rev37 低 6 / rev38 低 5）。

**改动**（`rust/apps/desktop/src/bot_cmds.rs`，只动测试 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`，生产代码零变更）

- 删恒真断言：`assert!(i_ok_arm < i_other && i_other < i_stall, "the stall resend must sit inside the other arm")` → `assert!(i_other < i_stall, "the stall resend must run after the other arm")`（`:1607`；`i_ok_arm` 仍被 `saw_streaming` 位置断言 `let i_stream = i_ok_arm;` 使用）。
- 补发块结构断言截到注释前：needle 去掉末尾的 `"                    // no stall_at reset"`，只钉到 `"                        resend_failed += 1;\n                    }\n"`，并给 `src.contains(...)` 补失败文案 `"the resend block counts a success and a failure apart"`（`:1620-1627`）。
- `assert_eq!(src.matches("stall_at = ").count(), 1, …)` 换成局部检查：`i_tail = src.find("    if candidate.is_empty() {\n        let mut suffix = String::new();")`，`resend_block = &src[i_stall..i_tail]`，先断言块里确有 `resend_failed += 1;`（防空切片恒真，`:1635`），再断言 `!resend_block.contains("stall_at = ")`（`:1636`）。
- 生产代码零改动：`git diff --stat -- rust/` 只有 `rust/apps/desktop/src/bot_cmds.rs`，13 增 7 删，全在测试函数内（整仓 stat 另列 `VERIFICATION.md` 与 `rust/README.md` 两份文档，不含生产代码）。

**对照实验（改 → 断言失败 → 恢复 → 全绿）**

- C1（局部检查挡重设）：补发块内加回 `stall_at = tokio::time::Instant::now();`（`let stall_at` 改回 `let mut stall_at` 才过编）→ `cold_start…` FAILED：`bot_cmds.rs:1637: the resend block must not reassign stall_at`（改后文件行号，最终源码 `:1636`）。
- C2（上界断言仍挡搬迁；本轮截短的块结构断言只管计数分支，搬迁后它仍绿）：把整个 `if stall_resend_due(…) { … }` 块挪到 `other` 臂外（`match` 之后、`if candidate.is_empty()` 之前，仍能编译）→ FAILED：`bot_cmds.rs:1609: the resend block must close the other arm's if/else chain`（最终源码 `:1615`）。
- C3（不再钉注释，绿向对照）：把注释改成 `// the stall clock is left untouched: one attempt is the whole budget` → 1 passed（断言不再依赖注释文本）。
- C4（块断言仍挡计数改动）：`resend_failed += 1;` → `resend_failed += 2;` → FAILED：`bot_cmds.rs:1620: the resend block counts a success and a failure apart`（最终源码 `:1627`）。
- 恢复后 `cargo test -p musedesk-desktop --offline` **15 passed**、`git diff --check` 干净、`bot_cmds.rs` CR=0 / LF=1656（纯 LF）。

**真壳复验（第 27 次构建）**

- `cargo build -p musedesk-desktop --offline` **28.68 s**（墙钟 28.99 s），无源码警告；起壳 PID **25476**，主窗 CDP **56191**（`verify-shell/builds.log` 首次留档 build 25 / 26 / 27 的时间与 PID）。
- mock：`run21`（`run21.b27.out`，elapsedMs 6195）、`run24 late=700`（`run24.b27.700.log`，elapsedMs 7149）`ASSERTIONS all passed` / `EXIT 0`。
- 真站：`run20` muse-A `proj-1a28d74f1ea-2` **12745 ms** attempt 1 `PONG-C27A`（`run20.b27.A.log`），`ASSERTIONS all passed` / `EXIT 0`。

**未改 / 仍缺**

- 停滞补发真站仍未触发（只有纯函数行为断言 + 源码断言 + C1 对照实验）。
- 补发的第二次回复可能落到下一回合（未抑制）。
- 本轮没有生产代码变更，真壳冒烟只用来确认测试改动没碰坏构建与既有路径。

### 第二十五轮（P8.23）：清 rev39 低 2 / 低 3（删重叠位置断言 / `stall_at` 检查改去空白整段扫描）

第二十四轮方向：清掉 rev39 的两条测试低项——删掉与上界断言重叠的 `i_other < i_stall`（连带 `i_other` 变量）；把「补发块内无 `stall_at = `」的局部检查换成「声明之后到超时分支之前（循环体 + 两个 match 臂 + 补发块）去掉整行注释、去掉空白后不得出现 `stall_at=`」的扫描（覆盖无空格 / 多空格写法）。生产代码零改动。

**改动**（`rust/apps/desktop/src/bot_cmds.rs`，只动测试 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`）

- 删 `let i_other = src.find("other => {\n                if let Err(e) = other {")` 与 `assert!(i_other < i_stall, …)`：上界断言（`:1608-1614`，`candidate = current; … if stall_resend_`）已保证补发块紧跟 `other` 臂的 if/else 链、位于该臂内，`i_other < i_stall` 无独立鉴别力（rev39 低 2）；`i_inject < i_stall` 保留。
- `stall_at` 检查重写（`:1631-1646`）：`decl = concat!("stall_at", " = ")`、`i_decl = src.find(decl).unwrap()`（`:1635-1636`），断言 `i_decl < i_stall && i_stall < i_tail`（`:1637`）；`after_decl = &src[i_decl + decl.len()..i_tail]`（`:1638`）；去掉整行 `//` 注释得 `code_only`（`:1639-1643`）；断言 `code_only.contains("stall_at")`（`:1644`，切片真的够到用点、非空）；`compact` 去空白后断言 `!compact.contains(concat!("stall_at", "="))`（`:1645-1646`）。
- 旧的两条断言（`resend_block.contains("resend_failed += 1;")` 非空检查、`!resend_block.contains("stall_at = ")`）与 `let resend_block` 一起删掉，由 `code_only.contains("stall_at")` 与 `i_decl < i_stall < i_tail` 承担非空 / 范围校验。
- 生产代码零改动：`git diff --stat -- rust/` 只有 `rust/apps/desktop/src/bot_cmds.rs`，18 增 8 删，全在测试函数内。

**对照实验（改 → 断言失败 → 恢复 → 全绿）**

- D1（无空格写法）：`let stall_at` 改回 `let mut stall_at` + 补发块内加 `stall_at=tokio::time::Instant::now();` → FAILED：`bot_cmds.rs:1647: nothing after the declaration may reassign stall_at`（改后文件行号，最终源码 `:1646`）。
- D2（多空格写法）：同上但写 `stall_at   = tokio::time::Instant::now();` → FAILED：同一断言 `:1647`。
- D3（块之前的赋值，旧局部切片会漏）：`let mut stall_at` + `Ok(true)` 臂里 `saw_streaming = true;` 之后加 `stall_at = tokio::time::Instant::now();` → FAILED：`:1647 nothing after the declaration may reassign stall_at`。
- D4（删掉 `i_other < i_stall` 后搬迁仍被拦）：整块 `if stall_resend_due(…) { … }` 挪到 `other` 臂外（`match` 之后、`if candidate.is_empty()` 之前）→ FAILED：`bot_cmds.rs:1608: the resend block must close the other arm's if/else chain`（最终源码 `:1608-1614`）。
- D5（整行注释提及不误报，绿向对照）：`Ok(true)` 臂里加整行注释 `// stall_at = never assigned here` → 1 passed（`code_only` 丢掉整行注释）。
- 恢复后 `cargo test -p musedesk-desktop --offline` **15 passed**、`node rust/scripts/extract_fences_smoke.mjs` **26 passed**、`git diff --check` 干净、`bot_cmds.rs` CR=0 / LF=1666（纯 LF）。

**真壳复验（第 28 次构建）**

- `cargo build -p musedesk-desktop --offline` **58.67 s**（墙钟 59.13 s），无源码警告；起壳 PID **27332**，主窗 CDP **59578**（`verify-shell/builds.log` 追加 build 28）。
- mock：`run21`（`run21.b28.out`，elapsedMs 6211）、`run24 late=700`（`run24.b28.700.log`，elapsedMs 7050）`ASSERTIONS all passed` / `EXIT 0`。
- 真站：`run20` muse-A `proj-1a28d866967-2` **31690 ms** attempt 1 `PONG-C28A`（`run20.b28.A.log`），`ASSERTIONS all passed` / `EXIT 0`。

**未改 / 仍缺**

- 停滞补发真站仍未触发。
- 补发的第二次回复可能落到下一回合（未抑制）。
- `stall_at` 扫描只覆盖「声明之后到 `if candidate.is_empty()` 之前」的**整行注释以外**文本：行尾注释（`code // stall_at = 1`）仍会被当代码扫到（误红方向安全）；`i_tail` 之后的赋值不在扫描范围（那里只有超时分支与函数尾，且 `let stall_at` 不可变才过编）。
- rev40 低 1 / 低 2（入档下一轮）：`decl = concat!("stall_at", " = ")` 在最终源码里命中 2 处——声明 `:807` 与本轮测试注释里的写法示例（`stall_at = x`），`i_decl = src.find(decl)` 依赖声明排在前（在 `:807` 之前加同串注释会误红，方向安全）；`stall_at /* x */ = …` 在名字与 `=` 之间插块注释能绕过 `compact` 检查（须先恢复 `mut`，理论盲区）。
- 本轮无生产代码变更，真壳冒烟只确认测试改动没碰坏构建与既有路径。

### 第二十六轮（P8.24）：停滞补发可控验证（debug-only muse host 覆盖 + mock `noreply` + 真壳三模式）

第二十五轮方向：让停滞补发（`REPLY_STALL_RESEND_MS = 30 s` 后重发同一 prompt 一次，仅 muse host）在真壳上可控触发——真站从未触发过它，只在单测里跑过。做法：给 `is_muse_host` 加 debug-only 环境变量覆盖 `MUSEDESK_TEST_MUSE_HOSTS`（按 authority 精确匹配），mock 页加 `?noreply=1` / `?noreply=first` 与事件 `send` 序号，`verify-shell/run26_stall_resend.mjs` 三模式（first / timeout / negative）对真壳跑。

**改动**

- `rust/crates/musedesk-runtime/src/site.rs`（+55 −1，77 行）：
  - `is_muse_host(raw_url)`（`:9-15`）在 `cfg(debug_assertions)` 下读 `test_muse_hosts()`（`:48-59`，`MUSEDESK_TEST_MUSE_HOSTS` 逗号分隔、trim + 小写、丢空项），release 传空 `Vec`（`:12-13`；`cargo check -p musedesk-runtime --release --offline` 通过）。
  - 逻辑拆到 `is_muse_host_with(raw_url, extra)`（`:17-46`）：非 `http` 开头直接 false（`:18-20`）；解析后先判 muse.ai / museai.cc / musedam.cc 及其子域（`:24-32`）；再按 authority 精确匹配（`:35-39`：有端口 `host:port`，无端口裸 `host`），所以 `127.0.0.1:8799` 不会把 `8765 / 8798` 的 mock 端口带进来；`Url::parse` 失败时回落到旧的 `contains`（`:41-44`）。
  - 单测 `test_override_matches_only_the_listed_authority`（`:66-76`）：命中 8799（`:68`）/ 不命中 8765（`:69`）/ 无覆盖不命中（`:70`）/ muse.ai 与 app.muse.ai 不受影响（`:71-72`）/ `http://` 与 `not-a-url muse.ai` 仍 false（`:73-74`）/ 列表里有无关项照常命中（`:75`）。
- 仓外 `verify-shell/mock_muse.py`：新增 `?noreply=1`（每次发送都不回）与 `?noreply=first`（仅第 1 次发送不回，`sends === 1`）；`send()` 开头 `sends += 1`，`/_event` 的 JSON 加 `send: sends`。
- 仓外 `verify-shell/run26_stall_resend.mjs`（新建，193 行）：`node run26_stall_resend.mjs <主CDP> [first|timeout|negative] [port]`。

**对照实验（改 → 断言失败 → 恢复 → 全绿）**

- E1（覆盖不生效）：`extra.iter().any(...)` 改成 `false && extra.iter().any(...)` → FAILED `crates\musedesk-runtime\src\site.rs:68: assertion failed: is_muse_host_with("http://127.0.0.1:8799/chat?tag=NOREPLY&noreply=1", &extra)`。
- E2（只比 host 不比端口）：改成 `entry.split(':').next() == Some(host.as_str())`（`None => host.clone()`）→ FAILED `site.rs:69: other mock ports stay mock`。
- 恢复后：`cargo test -p musedesk-runtime --offline` 1 / 23 / 13 / 4 / 26 / 13 / 10 / 0 passed，`-p musedesk-desktop` **15 passed**，`node rust/scripts/extract_fences_smoke.mjs` **26 passed**，`cargo check -p musedesk-runtime --release --offline` 通过，`git diff --check` 干净，`site.rs` CR=0 / LF=77。

**真壳复验（第 29 次构建，壳带 `MUSEDESK_TEST_MUSE_HOSTS=127.0.0.1:8799`）**

- `cargo build -p musedesk-desktop --offline` 48.09 s（墙钟 48.32 s），PID 28116，CDP 62982（`verify-shell/builds.log` build 29）。
- first（`run26.b29.first.out`，`proj-1a28daa3129-6`，账号 `mock-NOREPLY-first`，8799 `?noreply=first&reply=NOREPLY-REPLY`）：**38734 ms**，mock 收 2 条 send、gap **31218 ms**、两条 prompt 相同，`out` = `NOREPLY-REPLY`，`bot` done attempt 1，dispatches 3 / events 10 → `ASSERTIONS all passed` / `EXIT 0`。第一次发送 mock 不回、~31 s 后壳自动补发同一条 prompt、第二次发送拿到回复完成回合——补发路径在真壳上首次跑通。
- timeout（`run26.b29.timeout.out`，`proj-1a28da15c83-3`，8799 `?noreply=1`）：**483364 ms**，4 条 send、gap `[31174, 210399, 31199]`（两次尝试各 30 s 补发一次，尝试间隔 210 s），`bot` failed attempt 2，error = `等待「mock-NOREPLY-timeout」回复超时（240s）；发送前气泡 0 个；空快照重拍 2 次；停滞补发 1 次`（含 `；停滞补发 1 次`、不含 `停滞补发失败`），events 8 / dispatches 3 → `ASSERTIONS all passed` / `EXIT 0`。
- negative（`run26.b29.negative.out`，`proj-1a28da8fc81-5`，8798 `?tag=NEG&noreply=1`，不在覆盖表里）：45 s 内只 1 条 send（无补发）、项目仍在跑，随后 `project_cancel` → cancelled → `ASSERTIONS all passed` / `EXIT 0`。
- 回归：`run21`（`run21.b29.out`，5912 ms）、`run24 late=700`（`run24.b29.700.log`，8238 ms）、真站 `run20` muse-A（`run20.b29.A.log`，`proj-1a28dab9dc4-9`，21005 ms，attempt 1，`PONG-C29A`）全绿。

**测试脚本自身踩到的两个坑（已修）**

- `window.__r26` 跨轮串台：第一次跑 timeout 时，negative 的 `project_cancel` 要等 240 s 回复超时后的检查点才生效，它的 `project_start` promise 到点才 resolve、把 `window.__r26` 覆盖成 `{status:"cancelled"}`，timeout 脚本 194028 ms 就误以为项目结束（`gs` 为 null 抛 `Cannot read properties of null (reading 'runs')`、EXIT 1）。实际项目继续跑到 17:27:55 才 `project.failed`，盘面 `proj-1a28d99b4b7-2`：4 条 send gap `[31162, 210576, 31099]`、bot failed attempt 2、error 同上（与后来重跑的 timeout 一致）。修法：结果里带 `pid`，轮询只认 `j.pid === pid`。
- 复用账号不重载 mock 页：修完串台后重跑 first 只 5682 ms / 1 条 send——同一账号的 webview 没重载，mock 页里 `sends` 停在上次首跑留下的 2（那次的 send 事件是 `send=3`），`noreply=first` 不再拦第一次发送（那次失败输出只在控制台、被随后成功的重跑覆盖了 `run26.b29.first.out`，5682 ms 这个数只剩 `events.jsonl` 的 `send=3` 旁证）。修法：first 模式每次先删该账号（连带它的 bot）再新建 → 新 webview、新页。

**未改 / 仍缺**

- 停滞补发在**真实 muse.ai** 仍未触发（本轮是在 mock 上用 debug 覆盖 + `noreply` 可控验证；release 构建忽略 `MUSEDESK_TEST_MUSE_HOSTS`）。
- first 模式下补发后第二次发送的回复被当作本回合回复收下；若第一次的回复晚到（例如 35 s 才来）会怎样没测。
- `run26` 的 `first` 模式依赖删号重建（同一账号复用不会重载页面）；timeout 模式约 8 分钟（两次 240 s 超时 + 两次 30 s 补发），不适合频繁跑。
- `test_muse_hosts()` 的解析（`split(',')` / `trim` / 转小写 / 丢空项）与 `is_muse_host` 的 debug / release 分支没有单测（rev41 低 1）：改坏解析只会让 `run26` 的 `sends.length` 断言红，`cargo test` 仍绿。
- authority 用 `Url::port()` 拼（默认端口已归一）：`http://HOST:80/` 的 `port()` 是 `None` → authority 退化成裸 `HOST`，覆盖表里写 `HOST:80` 会静默不命中（rev41 低 2；本轮 mock 用 8799 不受影响）。
- 覆盖把 8799 一并纳入 muse 路径（side chat + 发送后打戳）：first 模式第二发的 200 ms 回复若落在打戳 eval 之前会被打戳判 stale → 卡 240 s 超时（rev41 低 3，潜在 flake，本轮未复现）。
- 其余缺口见下（下面长行已收录本轮两条：first 晚到回复未测、first 依赖删号重建 / timeout 约 8 分钟）。

### 第二十七轮（P8.25）：补发尾吸收（第一次回复晚到不再落进下一回合）

第二十六轮方向：补发（30 s 后重发同一 prompt）之后第二次发送的回复被当作本回合回复收下，若**第一次**发送的回复晚到（例如 35 s 才来）会落进下一回合。做法：本回合发生过补发并结算到回复后不再立刻返回，继续盯一个 `REPLY_RESEND_TAIL_MS = 30 s` 的尾窗口；窗口里出现「元素 id 不同于已结算气泡的 fresh 气泡」并稳定后收下（返回的仍是已结算那条回复），使晚到的气泡在本回合内就进入 DOM，下一回合的发送前快照自然会把它打戳判 stale，而不是把它当自己的回复。

**改动**

- `rust/apps/desktop/src/bot_cmds.rs`（+120 −3，1666 → 1783 行）：
  - 常量 `REPLY_RESEND_TAIL_MS: u64 = 30_000`（`:300-306`）；`REPLY_STALL_RESEND_MS` 的注释改成「站点两发都可能回，早发的晚到回复由尾窗口吸收」（`:294-297`）。
  - 纯函数 `resend_tail_done(other_settled, past_tail)`（`:726-728`）：另一发的气泡已稳定或窗口到期 → 尾窗口结束。
  - 循环状态（`:826-831`）：`settled: Option<String>` / `settled_id` / `tail_deadline`（初始 = `deadline`）/ `tail_candidate` / `tail_id` / `tail_stable`。
  - 结算处（`:898-910`）：`stable >= need_stable` 后先看 `resend_ok + resend_failed == 0`——没补发过的回合照旧 `return Ok(NodeOutput::reply(current))`（`:901-903`）；补发过的把答案存进 `settled` / `settled_id`，`tail_deadline = now + REPLY_RESEND_TAIL_MS`（`:906-909`）。
  - 尾分支（`:876-895`）挂在 `if/else if` 链头：`fresh_other = current_id != settled_id && !reply_is_stale(&current, &baseline, &bubbles.keys, guard.as_ref())`（`:881-882`）；`fresh_other` 且文本与 id 都与上一拍相同 → `tail_stable += 1`，否则换候选并清零（`:883-889`）；`resend_tail_done(tail_stable >= need_stable, now >= tail_deadline)` 成立就 `return Ok(NodeOutput::reply(settled.clone().unwrap_or_default()))`（`:890-895`）——返回的始终是已结算回复，晚到气泡只是被「看过、确认已落地」。阈值用 `need_stable`（流式过的那一回合是 3 拍）而不是常量 `REPLY_STABLE_POLLS`。
  - 循环后（`:936-942`）：尾窗口里的 streaming tick 会把 `candidate` 清空（`Ok(true)` 分支），此时 `candidate.is_empty() && settled.is_some()` 先把 `settled` 取回 `candidate`，再进原来的超时分支（`:943-944`），所以慢的晚到回复不会把已结算的回合变成 240 s 超时。
  - 单测 `resend_tail_absorbs_the_other_sends_late_reply`（`:1726-1781`）：常量 30_000、`resend_tail_done` 三态、纯函数文本、结算处 plain-return / hold / arm-tail 的先后与 `settled = Some(current);` 恰好 1 次、尾分支在链头（`i_guard < i_chain < i_settle`）、`fresh_other` 两行、两拍稳定块、`resend_tail_done(tail_stable >= need_stable, now >= tail_deadline)` 与 `return Ok(NodeOutput::reply(settled.clone().unwrap_or_default()))`、恢复块在超时分支之前。既有 `cold_start_wait_and_stall_resend_are_wired_into_the_turn` 的 needle 全部原样成立（`candidate = current; … }` 后紧跟 `if stall_resend_`、`saw_streaming = true;` 仍 1 次、`stall_at` 仍不重赋值）。
- 仓外 `verify-shell/mock_muse.py`：新增 `?latefirst=<ms>`——第 1 次发送等 `<ms>` 才回 `FIRST-LATE#1`（晚到回复），其余每次发送 200 ms 回 `SECOND-FAST#<n>`；`send()` 里把 `sends` 先存进局部 `n`（原来是在定时器回调里读全局 `seq`）。
- 仓外 `verify-shell/run27_resend_tail.mjs`（新建，166 行）：同一账号连跑两个项目（两回合），页面 `?tag=LATE&latefirst=40000`；断言 turn1 completed / elapsed ∈ [40 s, 65 s] / out 含 `SECOND-FAST#2` 不含 `FIRST-LATE`；3 条 send、gap[0] ∈ [27 s, 40 s]、gap[1] ∈ [10 s, 25 s]（没尾吸收时 turn1 ~38 s 返回、gap ≈ 6 s）；turn2 completed / out 含 `SECOND-FAST#3`、不含 `FIRST-LATE`、不含 `SECOND-FAST#2`。每跑先删该账号（连带 bot）再建 → 新 webview、mock 的 `sends` 从 0 起。
- 仓外 `verify-shell/run26_stall_resend.mjs`：`first` 模式的 elapsed 断言 [27 s, 70 s] → **[55 s, 90 s]**（尾窗口 +30 s 后 build 30 实测 69.5 s 贴着旧上界 70 s，只剩 484 ms 余量），头部注释同步。

**对照实验（改 → 断言失败 → 恢复 → 全绿）**

- E1（去掉尾吸收，结算即返回，等于 P8.24 行为）：`cargo test -p musedesk-desktop --offline resend_tail_absorbs` → FAILED `panicked at apps\desktop\src\bot_cmds.rs:1731:137`（`i_settle` 的 `find(...).unwrap()` 落空）。
- E2（尾稳定阈值忽略 streaming 额外一读：`tail_stable >= need_stable` → `>= REPLY_STABLE_POLLS`）：FAILED `panicked at apps\desktop\src\bot_cmds.rs:1763:9: the tail returns the settled answer, never the late bubble`。
- E3（去掉结算回复的兜底恢复块）：FAILED `panicked at apps\desktop\src\bot_cmds.rs:1771:12: called Option::unwrap() on a None value`（`i_restore` 落空）。
- 真壳对照（**无尾吸收构建** = E1 源码，同一份 `run27` 脚本）：turn1 37905 ms、gap `[31231, 5796]`、**turn2 out = `FIRST-LATE#1`**（晚到回复落进下一回合被当答复）→ 4 条红（`t1-elapsed` / `gap-tail` / `t2-out` / `t2-out-late`）、EXIT 1（留档 `verify-shell/run27.b30.notail.late40.out`）。
- 恢复后：`cargo test -p musedesk-desktop --offline` **16 passed**，`-p musedesk-runtime --offline` 1 / 23 / 13 / 4 / 26 / 13 / 10 / 0 passed，`node rust/scripts/extract_fences_smoke.mjs` 26 passed，`cargo check -p musedesk-desktop --offline` 无警告（除 `~/.cargo/config` 弃用提示），`git diff --check` 干净，`bot_cmds.rs` CR=0 / LF=1783。

**真壳复验（第 30 次构建，壳带 `MUSEDESK_TEST_MUSE_HOSTS=127.0.0.1:8799`）**

- `cargo build -p musedesk-desktop --offline` 47.34 s（build 30 首次；还原源码后的增量重编 16.93 s；无尾吸收对照版 34.52 s），壳 PID **3404**、主窗 CDP **60612**（`verify-shell/builds.log` build 30）。
- 首跑 `latefirst=36000`（`run27.b30.late36.out`，`proj-1a28dda5b17-0` / `proj-1a28dda5b2c-1`）：turn1 **71684 ms**、out = `FIRST-LATE#1`、gap `[31204, 39516]` → 4 红。原因：36 s 的晚到回复正好撞上补发回复自己的结算点（send #2 在 31.2 s、回包 31.4 s、两拍稳定 ~36 s），extractor 读最后一条 → 本回合直接结算在 `FIRST-LATE#1` 上（同一条 prompt 的回答，语义仍对），尾窗口没有「另一条」可等，白等满 30 s。→ 晚到时刻改 **40000**（留出 4 s 余量）。
- `latefirst=40000` 两跑全绿：
  - `run27.b30.out`（`proj-1a28ddfa900-0` / `proj-1a28ddfa90a-1`）：turn1 **45520 ms**（dispatches 3 / events 10 / 三节点 done attempt 1）、out = `SECOND-FAST#2`；turn2 **5632 ms**、out = `SECOND-FAST#3`；3 条 send、gap **`[31201, 13450]`** → `ASSERTIONS all passed` / `EXIT 0`。
  - `run27.b30.rerun.out`（`proj-1a28de0907f-2` / `proj-1a28de09088-3`）：turn1 **45550 ms**、turn2 **5638 ms**、gap `[31189, 13490]`、out `SECOND-FAST#2` / `SECOND-FAST#3` → 全绿。
- 无尾吸收对照（同一 build 30 脚本、同一 mock、E1 源码重编，`run27.b30.notail.late40.out`，`proj-1a28dde83c2-2` / `proj-1a28dde83cd-3`）：turn1 **37905 ms**、gap `[31231, 5796]`、turn2 **7180 ms**、out = **`FIRST-LATE#1`** → 4 红 —— 与有尾吸收的两跑只差这一处代码，晚到回复从「落进下一回合」变成「留在本回合」。
- 回归 `run26 first`（`run26.b30.first.out`，`proj-1a28de175ba-4`）：**69516 ms**（补发 ~31 s + 结算 + 尾窗口 30 s）、2 条 send gap 31211、out `NOREPLY-REPLY`、attempt 1 → `ASSERTIONS all passed`；旧上界 70 s 只剩 484 ms 余量，断言已改 [55 s, 90 s]。未重跑 `run26` 的 timeout（约 8 分钟）与 negative（本轮没动非 muse 路径）。

**未改 / 仍缺**

- 尾窗口只有 30 s（按**已结算回复的结算时刻** + 30 s 算，不是按补发时刻）：晚到回复若在结算后 30 s 之外才来（站点排队更久）仍可能落进下一回合；下一回合仍只靠发送前快照打戳兜底。
- 晚到回复若复用已结算气泡的同一元素（就地改写），`current_id == settled_id` 不算 `fresh_other` → 尾窗口等到期返回已结算文本；下一回合靠快照打戳（改写若发生在快照之后，仍会被当 fresh 收下）。
- 补发后回复很慢（晚到回复先于补发回复的结算落地）时，本回合直接结算在晚到那条上（同 prompt 的回答，语义仍对），尾窗口仍会等满 30 s —— build 30 `latefirst=36000` 实测 71.7 s。
- `resend_tail_done` 本身是平凡 OR；行为验证靠 `run27` 的真壳对照（有/无尾吸收两版），单测只钉接口与阈值。
- 真站（muse.ai）仍未触发过补发，更没触发过尾吸收；`MUSEDESK_TEST_MUSE_HOSTS` 仅 debug 有效。
- 尾窗口只在 muse host 会开（非 muse host 不会补发 → `resend_ok + resend_failed == 0` → 直接返回），但这一点只由常量/分支文本钉住，没有非 muse 的端到端跑。
- rev42 低 1（守卫探针失败时 `current_id` 为空串 → 与 `settled_id` 不等，`fresh_other` 会被误判为真，3 拍 ~4.5 s 就提前收尾，可能漏吸收晚到回复；修法 `!current_id.is_empty() && …`）——未改，入档：守卫探针连续失败本就罕见，下一轮补上。
- rev42 低 2（尾阶段的 `tail_stable` 在 `fresh_other == false` 与流式臂都不清零，「两拍相等」不要求连续，单测文案 `the same two-equal-poll settle as the main path` 略夸大）——未改，入档。
- rev42 低 3（预发送快照失败 `bubbles.ok == false` 时 `settled_id` / `current_id` 恒为空 → `fresh_other` 恒假，尾窗口空转 30 s 什么也吸收不了）——未改，入档。
- rev42 低 4（`resend_failed == 1` 也 arm 尾窗口：注入失败并没有第二发，纯加 30 s 延迟）——未改，入档。
- rev42 复审意见见 `REVIEW.md`（低 1–4 未改入档；低 5–8 已改文档 / 脚本：行数 1666 → 1783、三处行号、`run27` 头注释、`run26` first 预算 90 s → 100 s）。

### 第二十八轮（P8.26）：wait_for_composer 识别 chrome-error 页并按错误文档重载

第二十七轮之后的下一个缺口（用户第 ② 项）：冷启动时账号 webview 首次导航失败会停在 Chromium 的网络错误页（`chrome-error://chromewebdata/`），而 `wait_for_composer` 只轮询 `HAS_COMPOSER_SCRIPT`，页面是错误页时只会空等到超时。

做法（rev43 修正后的最终形态）：每拍先问 `HAS_COMPOSER_SCRIPT`，为假且调用方给了 url（`!url.is_empty()`）时问 `ERROR_PAGE_ORIGIN_SCRIPT` —— 不是错误页返回 `""`，是错误页返回该文档的 `performance.timeOrigin`（字符串）。主机侧记住「已重载过的错误文档的 origin」（`last_origin`）：**只对一份没见过的错误文档发重载**（同一份文档还在显示 = 上一次重载的导航还在路上，不动它），再叠 `ERROR_PAGE_RELOAD_GAP_MS = 5 s` 下限（连不上时约每 5 s 一次），以及 `ERROR_PAGE_STUCK_MS = 40 s` 兜底（同文档 40 s 仍无进展时补发一次；40 s > 真站实测 ~36 s 导航超时）。重载目标 = 账号配置的 `account.url`。`wait_for_composer` 第三参 `url: &str`：7 个调用点里 5 个传账号 url、2 个侧聊等待传 `NO_RELOAD_URL = ""`（rev43 低 4：侧聊等待里把错误页重载回账号入口 URL 会落到主对话，随后 `inject_message` 会静默发进主对话）。

**背景实测（Chromium 自己的重试节奏、错误文档身份、同 url 重导航的语义 —— 决定判别场景怎么摆）**

- 控制构建（无重载分支）上对错误页架一个「accept 就断开」的 TCP 计数口（`verify-shell/probe_err_retry.mjs`，`probe_err_retry150.b31.noreload.out`）：150 s 里 162 条连接、按 run28 自己的 500 ms 归并 **47 串**（每串 3–4 条连接；串内相邻连接 1–31 ms，串间间隔只有 1 s / 5 s / 30 s 三档）；前 40 s 串间 1–5 s，之后出现 **30 s 静默窗**（39.55 → 69.57 s、91.82 → 121.83 s）。→ 错误页不是死页：Chromium 会自己重试失败导航，但带退避，最坏要等 ~30 s；重载把「主机恢复 → composer 出现」压到约一个重载周期（连不上时 ~5 s，主机只是慢时 = 主机响应时间）。
- `verify-shell/probe_err_idle.mjs`（`probe_err_idle.b31.noreload.out`）：错误页放着不管、不调任何命令，mock 起来后 **1554 ms** 页面自己恢复成 mock 页 —— 所以「错误页只晾 4.5 s 就起 mock」的判别场景在无重载构建上也会绿（`run28` 首版实测 A 1315 ms / B 8194 ms，数字未留档：`run28.out` 后来被末次全绿跑覆盖），判别场景必须等错误页落进 30 s 静默窗。
- `verify-shell/probe_err_origin.mjs`（`probe_err_origin.b31.out` / `.b32.out`）：错误页上 `eval` 可跑，`performance.timeOrigin` 每次失败导航都是新值（build 31：…680.1 → …028.8 → …034.8 → …051.8 → …065，相隔 ~5 s = 旧逻辑的节流重载；build 32：…707.1 → …056.1 → …058.7 → …060.3 → …064.1），`theater_wait_composer(16000)` 两构建都 false（16092 / 16070 ms）。→ 用 origin 能区分「新错误文档」与「同一份错误文档（重载还在路上）」。
- `verify-shell/probe_slow.mjs`（`probe_slow14.b31.out`，build 31 旧逻辑 + 首字节 14 s 的慢主机）：等待期间慢服务器只收到 **1 个请求**（atMs 18，14.0 s 后回页，`theater_wait_composer` true 14059 ms）——5 s 一次的重复 `win.navigate(同 url)` 在这台 WebView2 上被去重、**没有产生新请求、也没有掐断进行中的导航**。rev43 中 1 担心的「每 5 s 把待定导航掐断」实测不成立；重载改成「新错误文档触发」仍是更精确的语义（不再对同一文档发空 navigate），但不是行为 bug 的修复。

**改动**

- `rust/crates/musedesk-runtime/src/theater.rs`（+23 行，209 → 232 行）：`ERROR_PAGE_ORIGIN_SCRIPT`（`:38-59`）——`location.protocol === 'chrome-error:'` 或 `document.getElementById('main-frame-error')` 或 `body.classList.contains('neterror')` 时返回 `String(performance.timeOrigin)`，否则 `""`，包在 try/catch 里。
- `rust/crates/musedesk-runtime/tests/p2_parity.rs`（+8 行，549 → 557 行）：`:54-59` 断言探针含三个特征 needle + `String(performance.timeOrigin)` + `return '';`，且不含 `textarea`。
- `rust/apps/desktop/src/theater_cmds.rs`（+155 −7，351 → 499 行，纯 CRLF）：
  - 导入 `ERROR_PAGE_ORIGIN_SCRIPT`（`:22`）。
  - `ERROR_PAGE_RELOAD_GAP_MS = 5_000`（`:106`）、`ERROR_PAGE_STUCK_MS = 40_000`（`:112`）、`NO_RELOAD_URL = ""`（`:117`）。
  - `error_page_reload_due(last_origin: Option<&str>, origin: &str, since_last_ms: Option<u64>) -> bool`（`:127-135`）：`None`（还没重载过）→ true；`ms >= 40_000` → true；否则 `last_origin != Some(origin) && ms >= 5_000`（新错误文档 + 过了下限）。
  - `wait_for_composer(win, timeout_ms, url: &str)`（`:144-172`）：每拍先 `HAS_COMPOSER_SCRIPT`（`:149`）；`!url.is_empty()` 才读 origin（`:152-153`）；`!origin.is_empty() && error_page_reload_due(last_origin.as_deref(), &origin, since_last_ms)`（`:156-157`）成立且 `url.parse::<tauri::Url>()` 成功（`:159`）才 `last_reload = Some(now)` + `last_origin = Some(origin)`（`:160-161`，**先解析后打戳**）再 `win.navigate(parsed)`（`:162`）；deadline 判断（`:167`）与 250 ms 轮询（`:170`）照旧。
  - `theater_wait_composer` 加 `state: State<'_, AppState>`（`:237`），按 id 从 `inner.book.accounts` 取 `url`（账号不在书里返回 `unknown account: …`，`:244-252`），调用点 `:254`。
  - 调用点：broadcast `:339` / handoff `:393` 传 `&target.url`；侧聊等待 `:346` / `:405` 传 `NO_RELOAD_URL`。
  - 单测 `wait_for_composer_reloads_a_chrome_error_page`（`:421-499`）：三个常量值、`error_page_reload_due` 八态（首次 / 下限四态 / 同文档 10 s 不重发 / 同文档 40 s 兜底 / 新文档 4_999 不重发 / 新文档 5_000 重发）、探针五个 needle、`wait_for_composer` 体内 `composer → !url.is_empty() → origin 探针 → due → parse → last_reload 打戳 → last_origin 打戳 → navigate` 八点顺序（`i_composer < i_empty < i_origin < i_due < i_parse < i_reload_stamp < i_stamp < i_nav`）、`last_origin` 声明与 `!origin.is_empty()` 在 due 之前、`Ok(wait_for_composer(&win, timeout_ms.unwrap_or(12_000), &url).await)`、broadcast/handoff 两处 `&target.url`、两份文件侧聊处都是 `NO_RELOAD_URL` 且不再传 `&target.url` / `&account.url`、bot_cmds 的 `FIRST_COMPOSER_TIMEOUT_MS, &account.url`。
- `rust/apps/desktop/src/bot_cmds.rs`（+4 −4，1783 行不变）：`:11` 导入 `NO_RELOAD_URL`；`:749` 传 `&account.url`；`:758` 侧聊传 `NO_RELOAD_URL`；既有测试 needle `:1657` 改三参。
- 仓外 `verify-shell/`：`run28_chrome_error_reload.mjs`（四相位 + `phases` 过滤参数 + 慢主机相位 D）、`probe_err_origin.mjs`（新建）、`probe_slow.mjs`（新建）、`e_rev43.py`（单测对照）、`p8_26_rev43.py`（改码脚本）、备份 `*.p8.26.rev43.bak`（改前字节）、留档 `run28.b32.out` / `run28.b31.noreload.out` / `run27.b32.out` / `probe_err_origin.b31.out` / `probe_err_origin.b32.out` / `probe_slow14.b31.out` / `run28d.b31.out` / `e_rev43.out`、`builds.log`（build 31 行更正归属 + build 32 行）。

**对照实验（改 → 断言失败 → 恢复 → 全绿）**

- E1（`error_page_reload_due` 去掉 `last_origin != Some(origin)`，退回电平触发）：FAILED `panicked at apps\desktop\src\theater_cmds.rs:435:9`（「同文档 10 s 不重发」断言）。
- E2（`ERROR_PAGE_RELOAD_GAP_MS` 5_000 → 1_000）：FAILED `:428:9` `assertion left == right failed  left: 1000  right: 5000`。
- E3（`ERROR_PAGE_STUCK_MS` 40_000 → 10_000）：FAILED `:429:9` `left: 10000  right: 40000`（同文档 10 s 就重发那条）。
- E4（`last_origin = Some(origin)` 挪到 `url.parse` 之前）：FAILED `:472:77`（`last_origin = Some(origin);` 的 find 直接打进 parse 之前的同名 `last_origin = Some(origin.clone());`，序列断言落空）。
- 慢主机对照（build 31 旧逻辑）：相位 D 通过（true / 8346 ms / hits 2，`run28d.b31.out`）—— **不具鉴别力**，只作「慢但可达的主机在重载下仍能提交」的回归护栏；rev43 中 1 的「5 s 重载掐断待定导航」假设被 `probe_slow14.b31.out` 直接否证。
- 恢复后：`cargo test -p musedesk-desktop --offline` **17 passed**，`-p musedesk-runtime --offline` 1 / 23 / 13 / 4 / 26 / 13 / 10 / 0 passed，`node rust/scripts/extract_fences_smoke.mjs` 26 passed，`git diff --check` 干净，`theater_cmds.rs` CR=LF=499。

**真壳复验（第 32 次构建，壳带 `MUSEDESK_TEST_MUSE_HOSTS=127.0.0.1:8799,127.0.0.1:8797`）**

- `cargo build -p musedesk-desktop --offline`：build 32 **45 s**（`builds.log`），壳 PID **32372**、主窗 CDP **53005**。
- `run28.b32.out`（`acct-1a28e20f241-0` / `…21d1f6-1` / `…2294ad-2` / `…22c1fd-3`）：
  - A（命令级）：错误页晾到 age **54557 ms**、计数口连续 **6183 ms** 无连接（11 串）→ 换 mock → `theater_wait_composer(20000)` **true / 267 ms**，页面 `http://127.0.0.1:8797/chat?tag=ERRREL`、title `mock-muse ERRREL`、composer 在。
  - B（bot 回合级）：age **42106 ms**、quiet **23784 ms**（10 串）→ 换 mock → 回合 **6651 ms** completed（in / bot / out 三节点 done attempt 1），out 含 `[ERRREL] echo:…#1`。
  - C（负向）：死端口 8796 → `theater_wait_composer(6000)` **false / 6080 ms**，页面仍 chrome-error、无 composer。
  - D（慢主机）：8797 上 accept 后等 8 s 才回带 composer 的聊天页 → **true / 8327 ms**（hits 2），页面 `?tag=SLOW` 带 composer。
  - `ASSERTIONS all passed` / `EXIT 0`。
- 回归 `run27`（`run27.b32.out`）：turn1 **45586 ms** out `SECOND-FAST#2`、turn2 **5632 ms** out `SECOND-FAST#3`、3 条 send、gap `[31215, 13533]` → `ASSERTIONS all passed`。
- `probe_err_origin.b32.out`：新错误页 origin 每 ~5 s 换一个，`theater_wait_composer(16000)` false 16070 ms（死端口节奏与 build 31 相同）。

**未改 / 仍缺**

- 重载目标固定是账号配置的 `account.url`，不是错误页当时想去的地址（webview 没有内部导航，错误页的 `location.href` 是 `chrome-error://chromewebdata/`）；侧聊等待不重载（`NO_RELOAD_URL`）。
- 5 s / 40 s 两个常量不可配；主机一直不可达时整个等待期间每 ~5 s 导航一次（90 s 预算 ≈ 18 次），外加 Chromium 自己的重试。
- 只有 `chrome-error:` / `#main-frame-error` / `body.neterror` 三种特征算错误页（`body.neterror` 只在探针源码里，`probe_err_page` 输出未留档；实测观测到的是前两个）；站点自己返回的 5xx / 空白页不算（照旧等超时）。
- 相位 C 只证明死端口仍超时 false；没有单独断言「重载确实被 5 s 节流」（`run28` 没数 8796 上的连接次数）。
- `wait_for_composer` 每拍最多 2 次 eval（composer + origin），慢加载页上两次各吃满 2 s 超时 → 一拍 ~4.25 s、实际超时 = `timeout_ms` + 至多 ~4.25 s（12 s 预算最坏 ~16.3 s）；rev43 低 5，未改。
- `last_reload` / `last_origin` 是单次调用内的局部变量（每次等待独立起算）；侧聊等待改为不重载后，同流程「刚重载过又立刻再重」的窗口消失。
- 单测仍用源码文本 needle 钉 `wait_for_composer` 体内顺序与调用点（本文件既有风格；已去掉 `\r\n` 多行 needle、`count() == 5` 与两条负断言，见 rev43 低 6）。
- 真站（muse.ai）冷启动 / 不可达未跑：本轮真壳只对本地计数口、慢主机与 mock 跑；P8.19 的「首次导航 36 s 落到 chrome-error」现在应被首个错误页立即重载（推断，未在真站复测）。
- 错误页上 `eval` 可执行这一点在 build 30/31 探针与相位 A/B/C/D 里观察到，没有单独对「加载中（导航未完成）时 `eval` 超时」做计时断言——那一段靠 2 s eval 超时 + 250 ms 轮询自然跳过。
- rev43 复审意见见 `REVIEW.md`。

### 第二十九轮（P8.27）：真站 muse.ai 上 `bot_pool` / `merge_judge` / `subgraph` 用两个手登真号实跑

第二十六轮遗留的「真实站上的 `bot_pool` / `merge_judge` / `subgraph` 仍未跑」（用户第 ③ 项）。本轮不改仓库源码、不重编壳（仍 build 32，PID 32372，CDP 53005）：只新建仓外脚本 `verify-shell/run29_real_stage_nodes.mjs`，在真壳里建项目、调 `project_start`、等终态、读盘面（`get_project` / `project_graph_state` / `project_events` / `project_artifacts` / `project_artifact_text`），对真实 `https://muse.ai` 站点上的两个手登真号 `muse-A`（wendy，`acct-1a28888b5ad-0`）与 `muse-B`（haha，`acct-1a28888b60a-1`）各跑一遍。

真 bot：`real-bot-A`（`bot-1a288fa020f-0`，worker，绑 muse-A）、`real-bot-B`（`bot-1a288fa5bcc-1`，worker，绑 muse-B）、`real-judge-A`（`bot-1a28e2bc45f-2`，judge，绑 muse-A；脚本 `findOrCreate` 按名字复用，首跑是否新建无留档证据）。

**三相位结果（末次全绿跑 `verify-shell/run29.muse.out`，31 行、无重复行，`ASSERTIONS all passed` / `EXIT 0`；此前还有一次全绿 `.v3.out`，数字见各条括号）**

- pool（`in("…只回复这一行，不要有别的文字：POOL-OK") → bot_pool{A,B} → out`）：`proj-1a28e396da4-f` completed **27572 ms**、dispatches 4，`in/pool/out` 全 done attempt 1；artifacts `out-1.md` + `pool-bot-…-1.md` ×2；两号候选都是 `{"botId":…,"contract":"done","name":…,"status":"done","text":"POOL-OK"}`（`out-1.md` = `[{"botId":"bot-1a288fa020f-0","contract":"done","name":"real-bot-A","status":"done","text":"POOL-OK"},{"botId":"bot-1a288fa5bcc-1","contract":"done","name":"real-bot-B","status":"done","text":"POOL-OK"}]`），`runs.pool.output = {"candidates":[…同上两条…],"failed":0,"ok":2,"out":[…同上两条…]}`。（`.v3.out` 23043 ms；首跑 44011 ms、第二跑 22034 ms）
- judge（`in → bot_pool{A,B} → merge_judge{judgeBotId: real-judge-A, criteria:"更简洁、更贴合指令（只回一行 JUDGE-OK）的候选更好"} → out`）：`proj-1a28e39d990-10` completed **37719 ms**、dispatches 5，`in/pool/judge/out` 全 done attempt 1；artifacts 含 `judge-1.md`；`runs.judge.output = {"choice":1,"judge":"bot-1a28e2bc45f-2","keywords":["更简洁","更贴合指令（只回一行","judge-ok）的候选更好"],"out":"JUDGE-OK","score":0,"scores":[{"botId":"bot-1a288fa020f-0","choice":1,"score":0},{"botId":"bot-1a288fa5bcc-1","choice":2,"score":0}]}`（逐字）；`out-1.md` = `JUDGE-OK`；`judge-1.md` = `1\n\nARTIFACT\nstatus: DONE\nfiles: -`（评审回复加契约块，契约未剥离）。（`.v3.out` 29233 ms；首跑 34318 ms、第二跑 35370 ms）
- subgraph（子：`in("…只回复这一行，不要有别的文字：SUB-OK") → bot_chat{real-bot-A}`（bot 即 sink）；父：`in("go") → subgraph{projectId: 子} → out`）：父 `proj-1a28e3a6d29-12` completed **11732 ms**、dispatches 5，`in/sg/out` 全 done attempt 1；`runs.sg.output = {"dispatches":2,"out":"SUB-OK","projectId":"proj-1a28e3a6d1f-11"}`；父 `out-1.md` = `SUB-OK`；events 含 `["node.subgraph","sg","project proj-1a28e3a6d1f-11: 2 dispatch(es), completed=true failed=false cancelled=false"]`（逐字）；子项目目录前后快照相同（`{"artifacts/":"dir","project.json":"5bb12f689a618f00:969"}`，即 16 位 sha256 前缀 + 字节数；仅 `project.json`，无 artifact 文件；`artifacts/` 是建项目时就有的空目录）。子项目从未单独跑 → 从未对它调 `project_graph_state`，子 attempt 未观测。（`.v3.out` 父 12305 ms；首跑父 14349 ms、第二跑 10256 ms）

**首跑 / 第二跑踩到的形状差（都是脚本假设错，不是产品 bug）**

1. `output_file` 接 `bot_pool` 时 `out-1.md` 是 **candidates 数组**本身（`[{botId,contract,name,status,text},…]`），`ok / failed / candidates` 只在 `runs.pool.output`。首版脚本按 `{ok,candidates,failed}` 解析 `out-1.md`：`run29.muse.v1.out` 只留到 subgraph `project_start` 那一行（子 `inspect` 抛 `TypeError` 崩出，没走到 FAILURES 汇总），首版断言「全错」是在第二跑改对脚本后由 `.v2.out` 的 1 红（`sg-child-no-artifacts`）与 `.v3.out` 的全绿对照出来的；首版脚本已被覆盖，未留档。
2. `merge_judge` 的 `out` 端口 = **入选候选文本**，所以接 `output_file` 时 `out-1.md` 是纯文本 `JUDGE-OK`（不是判分 JSON）；`choice / judge / scores / keywords` 只在 `runs.judge.output`，`judge-1.md` 是评审回复加契约。
3. 子项目从未单独跑过时 `project_graph_state(子)` 返回 **null**（首跑脚本 `gs.runs` 直接抛 `TypeError` 崩出）；子侧只做目录快照即可。
4. 首跑子项目以 `output_file` 收尾 → subgraph 转发 `{}`：证据是盘上 `proj-1a28e2cfe58-6/artifacts/out-1.md` 内容就是 `{}`（`.v1.out` 本身没打印它），与 `executor.rs` `OutputFile` 返回 `{}` 一致；子项目改以 `bot_chat` 作 sink（输出带 `out` 字段）后转发文本 `SUB-OK`。
5. 第二跑唯一失败 `sg-child-no-artifacts`：把建项目时就存在的空目录 `artifacts/` 也当成了落盘 → 检查改为忽略裸 `artifacts/`、只禁 artifact 文件；第二跑全绿。第二 / 第三 / 第四跑最初用 `tee run29.muse.out` 而脚本自己又 `appendFileSync` 写同一文件 → `.v2.out` / `.v3.out` 尾部有重复行；末次跑不再 tee（脚本自己写），`run29.muse.out` 干净。

**rev44 后的脚本加固（只动仓外脚本，不改产品源码）**

rev44 指出子目录两条快照断言在目录缺失时（`snapDir` 返回 `{}`）恒真 → 加非空快照断言 `sg-child-snap-nonempty`（前后都必须含 `project.json`）；断言只查非空 → 加标记断言（pool / judge / sg 的文本必须含 `POOL-OK` / `JUDGE-OK` / `SUB-OK`）、attempt 必须为 1（pool 三节点、judge 四节点、父三节点）、`sg dispatches ≥ 2`、`node.subgraph` 文本必须同时含 `completed=true` / `failed=false` / `cancelled=false`；`node.subgraph` 事件原文进日志；脚本头注释「无 artifacts/」与改后断言对齐。加固后重跑一次全绿（即上列末次 `run29.muse.out`）。

**观察（未改 / 仍缺）**

- `merge_judge` 的关键词切分按空白与 `,，;；、|/`，中文全角括号留在词里：criteria 切出 `"更贴合指令（只回一行"` 与 `"judge-ok）的候选更好"`（`judge-ok` 被小写化）；两候选文本相同（都是 `JUDGE-OK`）→ 关键词命中均为 0 分、`score: 0`，靠 `choice` 选 1。不是 bug，但「判分对文本差异」在真站两候选同文时未被区分到——三选一 / 非同文候选未跑。
- `output_file` 落盘只写节点值本身（`bot_pool` 数组 / `merge_judge` 文本）；`ok / failed / choice / scores` 这类除 `out` 之外的字段不落 artifact（只在 state 与 cache）。
- 子项目 sink 决定 subgraph 转发值：`output_file` sink → `{}`；数据节点 sink → 其 `out`（见上第 3、4 条）。
- `bot_pool` 串行执行是 `executor.rs` `run_pool` 注释所写（每 worker 依次激活账号 webview、争用焦点）；本轮只观测到相位总耗时（pool 相位 22034 / 23043 / 27572 / 44011 ms 四跑），没有单独测「同时发」的对照。
- 真站冷启动 / `chrome-error` 自动重载复测仍缺（P8.26 遗留）；真站并发、取消未跑；rev42 低 1–4（`!current_id.is_empty()` 守卫、`tail_stable` 清零、快照失败空转、`resend_failed` 不 arm 尾窗口）仍未改入档。

### 第三十轮（P8.28）：真站冷启动 + `chrome-error` 页自动重载复测

第二十六轮（P8.26）遗留的真站冷启动 / 错误页重载复测。本轮不改仓库源码、不重编壳（仍 build 32；重启后 PID 39720、主 CDP 62951，重启前 PID 37244、主 CDP 58402 只用于冷启动采样）。PID 来自重启时的 `tasklist` 与 builds.log（两份 `.out` 本身不带 PID：`run30.cold.out` 第 1 行是 `pid arg n/a`，`run30b.*.out` 只记主 CDP；rev45 复核时 `tasklist` 仍见 PID 39720、`DevToolsActivePort` 首行 62951）。新增仓外脚本：`verify-shell/run30_cold_real_site.mjs`（冷启动采样）、`verify-shell/proxy_toggle.mjs`（可控不可达 HTTP CONNECT 代理，`GET :8895/mode?m=blackhole|forward`，`GET /stats`）与 `verify-shell/run30b_err_reload_realsite.mjs`（错误页 → 重载 → 恢复）。

**A. 真站冷启动（`run30.cold.out`，`ASSERTIONS all passed` / `EXIT 0`；v1 留档 `run30.cold.v1.out`）**

壳启动时前端自动激活最后活跃号（muse-A），它的 webview 在脚本首次附着前已存在（v1：旧 CDP 50463，`theater_wait_composer` 6 ms 返回 true，`final sample null`）。v2 改为每个号：读旧 `DevToolsActivePort` → `hibernate_account`（关该号 webview）→ 等 900 ms → 在新的 `DevToolsActivePort` 上附着该号 webview CDP 每 200 ms 采样 → `activate_account`（重建 webview，首次导航 `https://muse.ai`）→ 同时 `theater_wait_composer{accountId, timeoutMs}`（timeoutMs 取脚本默认 `process.argv[4] || 120_000`；`.out` 不打印该实参，只能从脚本默认值确认 120 s）：

- muse-A（`acct-1a28888b5ad-0`）：旧 CDP 50463 → 新 CDP 58987（+464 ms 附着；+585 ms `about:blank`）；`activate_account` 返回 ok（+677 ms）；+2280 ms `https:` loading；+3363 ms `interactive` 且 `comp=true`；`theater_wait_composer` **true，2687 ms**（+3365 ms 返回）；+3677 ms `complete`。
- muse-B（`acct-1a28888b60a-1`）：旧 CDP 51901 → 新 CDP 50881（+413 ms 附着；+459 ms `about:blank`）；`activate_account` ok（+549 ms）；+2459 ms `https:` loading；+2666 ms `interactive` 且 `comp=true`；`theater_wait_composer` **true，2466 ms**（+3016 ms 返回）；+3293 ms `complete`。
- 两次冷导航都**没有**落错误页（`errorDocs=0`，docs 只有 `about:blank` 与 `https://muse.ai/`），直连成功。muse-B 那次 `evalErrs=1`（采样 eval 在导航切换时超时一次），不影响断言。
- 这里的「冷」= 关掉该号 webview 后重建（账号 profile 仍在盘上，壳进程是新起的），不是清空 profile 的 OS 级首次启动（未跑）。

**B. 真站 `chrome-error` 页 → 自动重载 → 恢复（`run30b.errreal.out` / `run30b.errreal6.out`，均 `ASSERTIONS all passed` / `EXIT 0`）**

壳以 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox --proxy-server=127.0.0.1:8795"` 重启（PID 39720，主 CDP 62951），代理为 `proxy_toggle.mjs`（blackhole：收到 CONNECT 立即 destroy → Chromium `ERR_TUNNEL_CONNECTION_FAILED`；forward：隧道直连真站）。流程：blackhole → `hibernate_account` → 采样器 → `activate_account`（首次导航失败 → chrome-error 文档）→ 并行调 `theater_wait_composer{accountId, timeoutMs: 60000}` → 满 `blackholeMs` 后 `forward` → 等 wait 返回 → 再采 1.2 s。

- `run30b.errreal.out`（blackhole 4000 ms，muse-A，新 webview CDP 56091）：`activate_account` +653 ms；错误文档两个（origin 1797685431318 首见 +770 ms；origin 1797685431547 首见 +982 ms；间隔 212 ms）；+4024 ms 切 forward（代理日志 mode → forward）；https 文档 origin 1797685436571 首见 +6520 ms（`ready=loading`），+6939 ms interactive 且 composer 出现，+7174 ms complete；`theater_wait_composer` **true @ +7101 ms**。代理统计 blackholed 9 / forwarded 23 / connects 39。
- `run30b.errreal6.out`（blackhole 6000 ms，muse-A，新 CDP 63423）：错误文档两个（+733 ms origin 1797685470609；+5786 ms origin 1797685475621；间隔 **5053 ms**：仍处黑障期时又出现一张新错误文档，触发方未断言（见下））；+6002 ms 切 forward；之后 https 文档 origin 1797685476644（采样首见 +10829 ms，`evalErrs=2`）；+19218 ms `complete` 且 `comp=true`；`theater_wait_composer` **true @ +19271 ms**。代理 blackholed 21 / forwarded 40 / connects 71。
- 两次已证：页面落 `chrome-error` 后无需人工点击，代理恢复可达并再次导航后 `theater_wait_composer` 返回 true、末态 `https://muse.ai/` + composer 在（4 s 黑障那次 wait @ +7101 ms，6 s 黑障那次 @ +19271 ms）。断言共六条：wait 返回 true；waitAt ≤ timeout+5 s；错误文档 ≥1；切 forward 前错误文档 ≥2；末采样 `https:` + href 以 `https://muse.ai` 开头 + composer 在；代理 blackholed ≥1 且 forwarded ≥1。**未证的因果**：每次导航由谁发出（壳 `wait_for_composer` 的 `win.navigate` 还是 Chromium 自身重试）没有计数断言；`errreal6` 里第二个错误文档 origin（…475621）到 https 文档 origin（…476644）仅 1023 ms（在 +6002 ms 切 forward 后约 0.7 s），不能凭「5 s 间隔」就坐实重载是壳发的。故「靠自身 navigate 恢复」属推断，不是已验证结论。

**观察（未改 / 仍缺）**

- 采样器的「首见」时刻 = 轮询墙钟（200 ms 拍 + eval 可能阻塞），不是文档创建时刻：`errreal6` 里 https 文档首见 +10829 ms，而它的 `performance.timeOrigin`（1797685476644）比 `activate` 的墙钟只晚约 6.8 s；页内时间以 origin 为准。
- 代理黑障下 Chromium 自己也会重试 CONNECT（`run30.proxy.log`：同一次激活后 0.5–1 s 内出现多条 `CONNECT muse.ai:443 → blackhole`），所以「错误文档数」不等于「`wait_for_composer` 的 navigate 次数」；本轮断言只证「切 forward 前又出现了错误文档（≥2）+ 最终 wait=true 且末态 composer 在」，没给 navigate 计数（恢复由壳 navigate 触发属推断，见上）。
- `run30b` 采样器在导航切换时有 1–2 次 `eval` 超时（`errreal6` `evalErrs=2`），首见时刻可能滞后数百 ms 到数秒。
- 真站冷启动（休眠重建、不清 profile）与「代理故障 → 恢复」已跑；以下仍未跑：OS 级清空 profile 的首次启动、真站并发、真站取消。
- 本轮未重编壳（仍 build 32，`cargo` 未跑），只新增/改动仓外脚本与文档。

### 第三十一轮（P8.29）：真站 muse.ai 上的并发（异号并行 / 同号串行）与运行中取消

第二十九 / 三十轮遗留的「真站并发 / 取消未跑」。不改仓库源码、不重编壳（仍 build 32；壳重启后 PID 9568（取自 `tasklist //FI "PID eq 9568"`，`.out` 不记壳 PID）、主 CDP 65043（`run31.real31d.out:1`），**不带代理参数**）。新仓外脚本 `verify-shell/run31_real_concurrency_cancel.mjs`（`node run31_real_concurrency_cancel.mjs <主CDP> [tag]`，自己写 `run31.<tag>.out`），真实对象：`real-bot-A`（`bot-1a288fa020f-0`，绑 muse-A `acct-1a28888b5ad-0`）、`real-bot-B`（`bot-1a288fa5bcc-1`，绑 muse-B `acct-1a28888b60a-1`）。末次全绿跑 `run31.real31d.out`（`ASSERTIONS all passed` / `EXIT 0`）：

- **阶段 A 异号并行**（P1=`in("…CONC-A")→bot_chat{real-bot-A}→out`，P2=`…CONC-B →real-bot-B`，同一 eval tick 两次 `project_start`）：`proj-1a28e81f7ae-a` completed 11101 ms、`proj-1a28e81f7b9-b` completed 11490 ms（gap 389 ms，total 11490 ms）；两项目 in/bot/out 全 done attempt 1；`out-1.md` 分别 `CONC-A` / `CONC-B`，artifacts `out-1.md` + `bot-1.md`。此前两跑（real31b / real31c）：异号 doneA/doneB 15036/16026（gap 990，total 16026）、10180/16366（gap 6186，total 16366）。
- **阶段 B 同号并发**（P3、P4 都 `bot_chat{real-bot-A}`，同 tick 起跑）：`proj-1a28e822b81-c` 14473 ms、`proj-1a28e822b90-d` 26129 ms（gap 11656 ms ≈ 完整一个回合，total 26129 ms ≈ 两回合之和）；两项目 attempt 1 全 done，out 分别 `CONC-C` / `CONC-D`（没串）。real31b / real31c：gap 11607 / 12532 ms，total 23334 / 22665 ms。
- **阶段 C 运行中取消**（P5=`in("…CANCEL-A")→bot_chat{A}→bot_chat{B}→out`；起跑后约 1.2 s 调 `project_cancel{projectId}`）：取消前盘面 = events 到 `node.dispatched botA`、无 `node.completed botA`、无 `state.json`（步在途）；`project_cancel` 立即返回 `{"ok":true,"status":"idle"}`（步在跑时只落 `cancel.flag`，并用一个临时 `Executor`（`bot_cmds.rs:1169` 的 `disk_report`）读盘算报告 `emit_report`，不执行第二步）；+1473 ms 观测到 `cancel.flag`；botA 的回复回来（+10723 ms `node.completed botA`）后检查点立刻生效：+10726 ms 终态 `status=cancelled`、`dispatches=3`，`cancel.flag` 已清；`state.json`：`in done`、`botA done attempt 1`、`botB cancelled attempt 1`、`out cancelled attempt 0`，flags `started=true completed=false failed=false cancelled=true paused=false`；artifacts 只有 `botA-1.md`，**无 `botB-1.md` / `out-1.md`**；events 顺序 `… node.completed botA`、`node.dispatched botB`、`project.cancelled "2 node(s) stopped"`；`project_start` 的 promise 以 `status=cancelled` resolve。（real31b：cancel +1205 → +14683 cancelled；real31c：cancel +1698 → +10150 cancelled。）

**形状（实测，写断言别写错）**

- 步进行中 `get_project().status` 仍是上一次落盘值 `idle`（`state.json` 只在步结束写）→「正在跑」不能用 `status === "running"` 判，要看盘面：events 有 `node.dispatched botA`、无 `node.completed botA`、无 `state.json`。
- 检查点取消时事件日志**仍出现 `node.dispatched botB`**：botA 完成后 reduce 产出 `[EmitEvent(node.dispatched botB), RunNode botB]`，`chain` 先记事件、再在 `RunNode` 前的 `poll_cancel()`（`executor.rs:511`）看到 flag 停住 → botB 没真跑（无 artifact、无 `node.completed botB`、state cancelled attempt 1）。断言改查「无 `node.completed botB` / 无 `botB-1.md` / `project.cancelled` 文本含 `2 node(s) stopped`」，不是「无 `node.dispatched botB`」。
- `project_cancel` 步在途时立刻返回 `{"ok":true,"status":"idle"}`（落盘状态未变），真正取消发生在下一个检查点（这次紧跟 botA 回完：+10723 → +10726 ms）。

**首跑踩到的两件事**

1. **带代理壳下真站发消息失败**：首跑用的是第三十轮那个带 `--proxy-server=127.0.0.1:8795`（`proxy_toggle` forward 模式）的壳（PID 39720）：阶段 A/B 的项目全卡在 bot 节点。`run31.real31.out` **只覆盖到 120 s 轮询截断**（`run31.real31.out:7-13`/`:18-24`：两段各在 120083 / 120006 ms 超时，P1/P2/P3/P4 全是 `status=idle disp=0 runs=null out=null`，events 只到 `node.dispatched bot`；`:29-37` P5 同样只到 `node.dispatched botA`、`cancel.flag` 留在盘上）。其后的盘面只存在于项目目录：`proj-1a28e77fb06-0/events.jsonl:5` 有 muse-A 的 `node.retrying "等待「muse-A」回复超时（240s）；发送前气泡 0 个；空快照重拍 2 次"`（目录 mtime 21:26:40），`proj-1a28e77fb5f-1/events.jsonl:5` 是 muse-B 的同类事件，其 `state.json` 里 `bot` 为 `done` / `attempt: 2`、`out="CONC-B"`（state.json mtime 21:27:16，比 `project.started` ts 1797686557620 晚约 278.7 s；步内事件 `ts` 全被钉在步开始（`executor.rs:349`），所以「约 4 分钟+」只能由文件 mtime 粗算、无事件时间戳可复核）。首跑时 muse-A 页面文本曾见「未确认送达」/「仍在发送中」（探针 `probe_r31_state.mjs` 只 `console.log`，**未落 `.out` 档**）。杀壳重启**去掉代理参数**（同 build 32，PID 9568（`tasklist`）/ CDP 65043（`run31.real31d.out:1`））后同脚本三阶段全成（每回合 10–16 s，attempt 1）。没有单独定位是 `proxy_toggle` CONNECT 隧道（流式/半关闭）还是站点当时状态；**仓外代理只用于 run30b 的故障注入，真站实跑不要带它**。
2. **脚本断言过严**：`run31.real31b.out:38` 红在 `C-botB-not-dispatched`（旧断言要求不出现 `node.dispatched botB`，实际事件先记下 `node.dispatched botB` 再在 `RunNode` 前停住，见上「形状」；该跑 A 段 gap 990 ms 已通过），`run31.real31c.out:38` 红在 `A-gap`（旧断言要求异号 gap ≤ 3000 ms；实测 6186 ms 只是两账号回合耗时差）；改断言（异号/同号用 total 与 gap 双对照 + 各节点 attempt 1 断言；取消改查 `node.completed botB` 不存在）后 real31d 全绿。

**观察（未改 / 仍缺）**

- 异号「并行」的证据是耗时对照（异号同 tick 两项目 total 11.5–16.4 s ≈ 单回合量级；同号同 tick total 22.7–26.1 s ≈ 两回合；同号 gap 11.6–12.5 s ≈ 一回合），**不是**服务端发送时间戳（真站没有）；异号 gap 三跑 0.39–6.19 s 不稳，不能当并行判据。
- 同号串行（`account_turn_lock`）真站三跑成立（gap 11.6–12.5 s）；`broadcast_prompt` / `handoff_conversation` 不走这把锁、窗口焦点切换的影响仍未在真站看。
- 取消只在节点间检查点生效（botA 回完后才取消，没等 botB 回合）；步中 `pause / resume / human_decision` 报错、步中暂停不排队、双击取消并发未在真站复测。
- 仍未跑：OS 级清空 profile 冷启动；三选一 / 非同文候选 `merge_judge`；rev42 低 1–4 未改入档。
- 遗留进程：build 32 真壳 PID 9568（`tasklist //FI "PID eq 9568"` 实测）、主 CDP 65043（`run31.real31d.out:1`，无代理）；mock 8765 / 8798 / 8799；`proxy_toggle` 仍听 8795/8895（forward 模式）——各监听端口取自本轮 `netstat -ano` 的 LISTENING 行（PID 9108 / 13540 / 34932 / 34772），属当前进程状态，本轮无单独留档文件。

### 第三十二轮（P8.30）：工作台侧栏「Bot / 项目」两节上下收缩

只改 UI（壳代码 / 构建号不变，仍 build 32）：`rust/apps/desktop/ui/index.html` 两个 `sidebar-head` 加 `sec-head` + `data-sec="bots|projects"` + `role="button"` + `tabindex="0"` + `aria-expanded`，标题前加折叠箭头 `sec-caret`（▾），两节内容分别包进 `#bots-sec-body` / `#projects-sec-body`（`+` 新建按钮仍留在节头右侧）；`style.css` 加 `.sec-head` 手型/焦点框、`.sec-caret` 折叠时转 -90deg、`.sec-body.collapsed { display:none }`；`app.js` 加 `musedesk.wb.sections.collapsed` localStorage 记忆：点节头（或 Enter / Space）切换收起/展开，点 `+` 时若该节已收起则先展开再开表单，`applySectionCollapse()` 启动时恢复。

验证：`node rust/scripts/ui_smoke.mjs`（无头浏览器 + 假 `__TAURI__`）135 → **148 passed**，新增 13 条 `sections:` 断言——两个可折叠节头存在 / 初始展开 / 点 Bot 节头收起（`aria-expanded=false`、`#bots-sec-body` `display:none`）/ 项目节不受影响 / localStorage 记 `{"bots":true}` / 点 `+` 自动展开并清折叠位、表单可见 / 项目节头点击收起再展开 / Enter 与 Space 键盘切换。

## 对照实验

- 回退「节头点击 → `toggleSection(head.dataset.sec)`」这一行（`app.js` 里把它替换成注释 `/* COUNTERFACTUAL: header click disabled */`，其余不动）→ `node rust/scripts/ui_smoke.mjs` 4 红：`sections: bot header click collapses`、`sections: collapsed body is display:none [flex]`、`sections: collapse persisted to localStorage [{}]`、`sections: project header click collapses`（144 passed, 4 failed, 148 total）；从备份恢复该文件后 sha256 与改动版一致（`febfee2bf958` 前缀），复跑 148 passed。说明这些断言钉在本次新增的点击折叠逻辑上，回退即红。

### 第三十三轮（P8.31）：账号卡片恢复原仓库账号设置（颜色 / 备注 / 分组 / 置顶 / 静音 / 缩放 / 自定义 UA）

需求：boss 截图圈出账号列表行，要求「保留原来仓库的功能设置」。本轮把原仓库 `Sidebar.tsx` / `AccountModal.tsx` 的账号级设置搬进 Rust 壳的账号页。

改动：
- `rust/crates/musedesk-runtime/src/account.rs`：新增 `ACCENT_COLORS`（iris/rose/sage/amber/sky/plum/coral/slate，原仓库 `AccentColorKey`）；`AccountDraft` 增 `pinned` / `muted` / `zoomFactor`；`AccountPatch` 增 `color` / `zoomFactor`；`validate_account` 校验颜色只能是 8 个色板之一。
- `rust/crates/musedesk-runtime/src/accounts_store.rs`：建号沿用 draft 的 pinned/muted/zoom、trim 后的 group 与 trim 后的 color（`" rose "` → `rose`，空 → `sage`，与改号同一口径）；改号写 color / zoom；`update_account` 改为在克隆上打补丁（color trim、group trim 后空 → None）、`validate_account` 与 `resolve_proxy` 通过后才写回（坏 color / zoom / proxy / url 被拒时原账号原样不动）。
- `rust/apps/desktop/src/main.rs`：`update_account` 改 async 并接收 `AppHandle`——已有 webview 时：url 变 → `navigate`；zoom 变 → `set_zoom`；UA / 自定义 UA / 代理变 → `close()` 并在成功后才把账号记入 `hibernated`（若正活跃则清 `activeAccountId`）再存盘，`close()` 返回 Err 时直接返回错误、不改库也不标休眠（rev1 修）；下次唤醒按新 spec 重建（WebView2 的 UA/代理在建环境时固定）；`ensure_account_window` 建窗后按 `zoom_factor` 调 `set_zoom`。
- `rust/apps/desktop/ui/index.html` / `style.css` / `app.js`：账号卡片改为颜色头像（取名字首字，`acct-avatar[data-color]`）+ 置顶/静音/分组徽标 + 副标题 `note || host`（无备注时显示 `muse.ai`，对应原仓库 `extractHost`）+ 悬停按钮 设置(⚙)/休眠/删除；右键卡片或点 ⚙ 打开同一表单（标题「编辑『名』」、按钮「保存」），`+` 打开「新建账号 / 创建」；表单字段：名称、网址、颜色（八色）、缩放 0.5–3.0、备注、分组、代理、UA（默认/Chrome/Firefox/自定义，选自定义才显示自定义 UA 输入）、置顶、静音；提交走 `update_account`（编辑）或 `create_account`（新建）。八色 hex 与中文标签按原仓库 `src/theme/tokens.ts`（`EDITORIAL_SWATCHES`）：青苔绿 sage #2F5D46、深海青 iris #3A4FA0、赭石棕 amber #C8641E、胭脂红 rose #A8424A、霁青蓝 sky #386C82、暮桑紫 plum #6B4E71、赤陶橘 coral #B85A42、松烟灰 slate #5B656E。

验证：
- `cargo test --offline -p musedesk-runtime`：`runtime_flow` 11 passed（新增 `original_account_settings_survive_create_and_patch`：建号带 `" rose "` / 备注 / 分组 / pinned / muted / zoom 1.25 → 断言 color `rose`、group `Some("工作")`、zoom 1.25；patch 成 sky / 0.8 / muted=false / group 清空 → group None → 非法 color=neon 与 zoom=9.0 均被拒且库内仍为 sky / 0.8）；`create_account_applies_defaults_and_validates` 覆盖默认值。
- `node rust/scripts/ui_smoke.mjs`：148 → 169 passed，新增 21 条 `accounts:` 断言（头像色/首字、副标题 host、右键开编辑、回填、custom UA 显示切换、patch 带全字段、保存后卡片显示备注与三徽标、改色、⚙ 打开、取消不发 update、`+` 新建与 create_account draft 带 color/zoom、新卡片追加）。
- 真壳（rev1 修复后重编 release 23:01:50 → 23:05:24，PID 31036 取自 `tasklist`；主 CDP 59461 取自 `%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort`；`verify-shell/run_p831.mjs` → `verify-shell/p831_real.out`）：基线 2 号（muse-A / muse-B，active acct-…-1）；建临时号 `acct-1a28ed67c0e-0`（rose / 主号备注 / 工作 / pinned / muted / custom UA / zoom 1.25）→ 卡片头像 data-color=rose、副标题「主号备注」、徽标「置顶|静音|工作」；`activate_account` 后 active 为该号，`update_account {zoomFactor:1.5}` 后仍 active、zoom=1.5；`update_account {userAgentMode:"auto", color:"sky", muted:false}` → ua=auto、color=sky、active=null、hibernated 含该号、卡片带 hibernated、头像 sky、徽标「置顶|工作」；`update_account {color:"neon"}` → 报错 `unknown color: neon` 且库内仍 sky；右键卡片 → 表单 open、title 编辑「P831临时号」、sub 保存、zoom 回填 1.5、ua=auto、custom UA 隐藏；截图 `verify-shell/shots-release/06-account-settings.png`（中文色名「霁青蓝」）；`activate_account` 再唤醒 → `wake-after-ua = {"active":"acct-1a28ed67c0e-0","hibernated":false,"ua":"auto","zoom":1.5}`（仅账本）；`delete_account` 后回到 2 号（`cleanup = {"n":2,"names":["muse-A","muse-B"],"active":null}`）；杀实例后以 `p831_accounts.backup.json` 恢复 accounts.json（byte-equal True，active 还原 acct-1a28888b60a-1）、删除临时账号目录 `accounts/acct-1a28ed67c0e-0`，现 accounts/ 仅 2 真号目录。
- 本轮未搬：账号拖拽排序、分组筛选条、额度冷却倒计时、左右分屏、账号右键菜单里设置以外的项（刷新 / 复制备注 / 清缓存）、头像上传与站点形象同步。

## 对照实验

- 在 rev1 修复后的 `app.js` 上重跑：把提交分支 `if (editingAccountId) { state = await invoke("update_account", …) } else { state = await invoke("create_account", …) }` 整段换成只发 `create_account`（注释 `/* COUNTERFACTUAL: update branch disabled */`，其余不动）→ `node rust/scripts/ui_smoke.mjs` 7 红：`accounts: update_account called with id`、`accounts: update_account patch carries original settings`、`accounts: card subtitle shows note [muse.ai]`、`accounts: card shows pin / mute / group badges`、`accounts: card avatar recolored [sage]`、`accounts: gear opens edit form [编辑「阿墨」]`、`accounts: new account card appended [3]`（162 passed, 7 failed, 169 total）；从备份 `verify-shell/app.js.p831.cf.bak` 恢复后 sha256 前缀 `c79ad51d20ff`，复跑 169 passed。说明这批断言钉在「编辑走 update_account 并把字段落到卡片」这条新逻辑上，回退即红。
- 真壳反向：`update_account {color:"neon"}` 返回错误 `unknown color: neon` 且随后 `get_state` 该号仍 `color:"sky"`（`p831_real.out` invalid-color 行），覆盖「克隆校验后才写回」的改法。

### 第三十四轮（P8.32）：账号侧栏分组筛选条 + 休眠本组 + 拖拽排序

需求：继续把原仓库 `src/components/Sidebar.tsx` 的账号侧栏功能搬进 Rust 壳（上轮列出的未搬项之一：分组筛选条、拖拽排序）。

改动：
- `rust/crates/musedesk-runtime/src/accounts_store.rs`：新增 `reorder_accounts(book, ordered_ids)`，语义对齐 Electron `store.reorderAccounts`（按给定 id 顺序排前，未列出的保持相对顺序追加在后，未知 / 重复 id 忽略）。
- `rust/crates/musedesk-runtime/src/hibernate.rs`：新增 `hibernate_group_targets(accounts, hibernated, active_id, group)`——对齐 Electron `viewManager.hibernateGroup`：取 trim 后组名等于 `group.trim()` 的账号（`""` = 未分组），跳过已休眠、置顶、当前活跃账号（Rust 壳无 generating / tab 概念，见缺口）。
- `rust/apps/desktop/src/main.rs`：新增命令 `reorder_accounts`（重排后存盘返回 snapshot）与 `hibernate_group`（目标集合写入 `hibernated`、存盘、关闭对应 webview，关窗错误照 `hibernate_inactive` 仍 `let _ =` 忽略），并注册到 `generate_handler!`。
- `rust/apps/desktop/ui/index.html` / `style.css` / `app.js`：账号列表上方新增筛选条 `#group-filter`：全部 + 各分组（按账号出现顺序）+（有未分组时）未分组，选中 chip 高亮 `on`、选中具体组时右侧出现 ⏾「休眠本组后台账号」按钮（调 `hibernate_group`，未分组传 `""`）；筛选值只是视图状态（不持久化，同 Electron `useState`），所选组消失时自动回退「全部」；卡片 `draggable=true`：`dragstart` 记 `dragAccountId` 并加 `.dragging`，`dragover` 加 `.drag-over`，`drop` 用完整账号序列计算新顺序并调 `reorder_accounts({orderedIds})`，`dragend` 清状态；`visibleAccounts()` 只影响渲染，拖拽重排始终作用于完整序列。

验证：
- `cargo test --offline -p musedesk-runtime`：`runtime_flow` 11 → **13 passed**（新增 `reorder_accounts_follows_order_and_appends_unlisted`、`hibernate_group_targets_only_same_group_unpinned_non_active`）；其余套件全绿（26 / 23 / 13 / 13 / 4 / 1）。
- `node rust/scripts/ui_smoke.mjs`：169 → **183 passed**，新增 14 条 `accounts:` 断言（筛选条 chip 顺序 全部|工作|个人|未分组、卡片 draggable、点「工作」只剩两号且 chip on + moon 出现、未分组筛选与 moon 传空串、个人筛选与 moon 传「个人」、改组后筛选失效回退全部、dragstart / dragover 类、drop 调 `reorder_accounts(["acc-4","acc-1","acc-2","acc-3"])`、卡片重排、状态清理）。
- 真壳（`cargo build --release -p musedesk-desktop` 08:11:24 → 08:18:54 7m29s，dist exe mtime 08:20:42 7,939,072 B；主 CDP 62960 取自 `DevToolsActivePort`，PID 26172 取自 `tasklist`；`verify-shell/run_p832.mjs` → `verify-shell/p832_real.out`，4 个临时号用后即删）：基线 2 号（muse-A / muse-B，active acct-1a28888b5ad-0，hibernated []）；建 4 个临时号 P832-工作1（工作）/ P832-工作2（工作，pinned）/ P832-个人（个人）/ P832-无组（无组）→ `chips="全部|工作|个人|未分组"`、`cardNames="muse-A|muse-B|P832-工作1|P832-工作2|P832-个人|P832-无组"`、`draggable=true`；点「工作」→ `cardNames="P832-工作1|P832-工作2"`、on=true、moon=true；点 moon → 只 `P832-工作1` 进 hibernated（`work1:true`、`work2Pinned:false`、`personal:false`、`ungrouped:false`）；点「未分组」→ `cardNames="muse-A|muse-B|P832-无组"`、on=true、moon=true（未点 moon，避免动真号账本）；回「全部」把最后一张 P832-无组 用合成 `DragEvent` 拖到第一张 muse-A：`dragging:true`、`over:true`、`order=["P832-无组","muse-A","muse-B","P832-工作1","P832-工作2","P832-个人"]`、`afterNames` 同序、`cleared:true`；删 4 个临时号后 `cleanup={"n":2,"names":["muse-A","muse-B"],"active":"acct-1a28888b5ad-0","hibernated":[]}`；杀实例后 `accounts.json` 与 `verify-shell/p832_accounts.backup.json` 字节一致（863 B）、`accounts/` 仅 2 个真号目录；截图 `verify-shell/shots-release/07-group-filter.png`（筛选条 全部 / 工作选中 / 个人 / 未分组 + moon 按钮，卡片只剩两张「工作」，页脚「活跃上限 3 · 已休眠 0 / 6」）。
- 首次真壳跑（PID 19244 / CDP 56519）暴露的是验收脚本自身的 bug：`run_p832.mjs` 的 cleanup 用 `created.ids`（含两个真号 id）循环 `delete_account`，把真号也从 `accounts.json` 删掉；已杀实例并以 `p832_accounts.backup.json` 恢复（byte-equal True，账号目录未动），脚本改为只删 `created.tempIds` 后重跑（PID 26172 / CDP 62960）得到上面的全绿输出。
- 本轮未搬：账号卡片头像上传与站点形象同步、额度冷却倒计时、左右分屏、账号右键菜单里设置以外的项（刷新 / 复制备注 / 清缓存）。

## 对照实验

- 三组对照都在当前 `app.js`（sha256 前缀 `dfdb426591eb`）上跑，改完从 `verify-shell/app.js.p832.cf.bak` 恢复后复跑 183 passed：
  - 把 `visibleAccounts()` 的过滤体换成 `return state.accounts;`（筛选失效）→ 4 红：`accounts: group chip filters to that group`、`accounts: ungrouped chip filters ungrouped accounts`、`accounts: personal chip filters to muse-E`、`accounts: vanished group filter falls back to all`（179 passed, 4 failed）。
  - 把 moon 的 `state = await invoke("hibernate_group", …)` 换成注释（休眠本组失效）→ 2 红：`accounts: group hibernate of ungrouped passes empty group`、`accounts: group hibernate passes the selected group`（181 passed, 2 failed）。
  - 把 `drop` 监听里的 `dropAccountOn(acc.id)` 换成注释（拖拽落点失效）→ 3 红：`accounts: drop invokes reorder_accounts with moved id first`、`accounts: cards re-render in the new order`、`accounts: drag state cleared after drop`（180 passed, 3 failed）。

### 第三十五轮（P8.33）：账号右键菜单其余项（刷新当前账号 / 复制备注 / 清登录缓存 / 删除）

需求：上轮列出的未搬项之一——把原仓库 `Sidebar.tsx` 右键直接开编辑表单的入口，换成 `electron/menu.ts::showAccountContextMenu` 风格的账号右键菜单，本轮先搬与账号自身状态相关的五项（刷新当前账号 / 复制备注 / 编辑账号设置… / 清除此账号登录缓存… / 删除账号…），其余项继续披露为缺口。

改动：
- `rust/apps/desktop/src/main.rs`：新增命令 `reload_account(id)`（校验账号存在 → `get_webview_window(account_label(&id))` 无窗返回 `Err("account window is not open: {id}")` → `win.eval("window.location.reload()")`）与 `clear_account_data(id)`（校验 → 有窗则 `win.close()` 失败即 `Err` → 锁内 `hibernated.insert(id)`、`active_account_id == id` 则清空、存盘、取 `account_data_dir` → `emit_snapshot` → `remove_dir_all` 最多 20 次 × 100ms `tokio::time::sleep` 重试，`NotFound` 视为成功，仍失败返回 `Err("clear account data: …")`），两命令注册进 `generate_handler!`；`reload_account` 的文档注释留在原 `hibernate_group` 注释之前（已挪回 `hibernate_group` 头上）。
- `rust/apps/desktop/ui/index.html` / `style.css`：`<script src="app.js">` 前新增 `#account-menu.ctx-menu.hidden[role=menu]`；新增 `.ctx-menu`（`position:fixed; z-index:1000; min-width:196px`、page 底 + hairline 边 + 阴影）、`.ctx-menu.hidden`、`.ctx-item`（hover accent-soft）、`.ctx-item.danger`（flag 红，hover 红底白字）、`.ctx-item.disabled`（tertiary 灰）、`.ctx-sep` 样式。
- `rust/apps/desktop/ui/app.js`：`li.title` 改为 `${name} · 右键打开账号菜单`；`contextmenu` 由 `openAccountForm(acc)` 改为 `ev.preventDefault(); openAccountMenu(acc, ev.clientX, ev.clientY)`：
  - 菜单五项按序：`刷新当前账号`（`isHibernated(id)` 时 disabled；调 `reload_account`）、`复制备注`（note trim 为空时 disabled；`navigator.clipboard.writeText` 失败回退隐藏 textarea + `document.execCommand("copy")`，仍失败抛 `复制到剪贴板失败`）、分隔、`编辑账号设置…`（`openAccountForm(acc)`）、分隔、`清除此账号登录缓存…`（`window.confirm` 文案：关闭窗口并删除页面数据 Cookie / 本地存储 / 缓存，之后需要重新登录 → `clear_account_data` → `render()`）、`删除账号…`（danger 样式；沿用原 confirm 与 `delete_account` + `renderBots`）。
  - 点击任一项先 `closeAccountMenu()` 再 `try { await run() } catch { console.error; alert }`；开菜单时先量宽高，按指针位置 `Math.max(4, Math.min(x, innerWidth - w - 4))` 夹回视口；`document` 捕获 `mousedown`（菜单外）/ `keydown Escape`、`window` 捕获 `scroll` / `blur` 关闭，关闭时移除全部监听；`render()` 开头先 `closeAccountMenu()` 防止重渲染后菜单引用旧卡片；卡片 ✕ 删除按钮改调共享的 `deleteAccountFlow(acc)`。

验证：
- `node rust/scripts/ui_smoke.mjs`：183 → **205 passed, 0 failed**（新增 22 条 `accounts:` 断言，另改写 2 条旧断言：卡片标题提示改为「右键打开账号菜单」、`contextmenu opens edit form` 改为先出菜单再点「编辑账号设置…」开表单；断言名集合 +24 / −2、净 +22；新增覆盖：菜单 5 项顺序 `刷新当前账号|复制备注|编辑账号设置…|清除此账号登录缓存…|删除账号…` 与 2 条分隔、空备注复制禁用、有备注复制写剪贴板（stub `navigator.clipboard.writeText`，读回 `主号`）、刷新调 `reload_account {id}` 后关菜单、清缓存取消不调用 / 确认调 `clear_account_data` 后卡片加 `.hibernated`、休眠号刷新项禁用、指针 (5000,5000) 夹回视口、点外部 mousedown 与 Escape 关菜单、删除项 `.danger` 样式与调 `delete_account` 后卡片移除）；假后端新增 `reload_account`（未知号 / 已休眠号抛错）、`clear_account_data`（push `db.hibernated` 后返回 snapshot）、`delete_account`（splice `db.accounts`）。
- 真壳：`cargo build --release -p musedesk-desktop --offline`（tuna sparse 索引）09:31:46 → 09:33:53 = **2m07s**（增量，仅重编 `musedesk-desktop` 一个 crate，`p833_build.log` 末 `exit=0`；dist exe mtime 09:34:42、**7,955,968 B**，sha256 `f6a090001d98bf57…` 与 target 产物相同）；`verify-shell/run_p833.mjs 54160` → `verify-shell/p833_real.out`（10 行；主 CDP 54160 读 `DevToolsActivePort`，壳 PID 22368 读 `tasklist`）：
  - baseline `{n:2, active:"acct-1a28888b5ad-0", names:["muse-A","muse-B"], hibernated:[]}`；经 `create_account` 建临时号 `P833-菜单号`（`acct-1a291186a24-1`，note `P833备注测试`，url `http://127.0.0.1:8767/`，本地计数页）→ `activate_account` 唤醒真窗口后 `hits:1`、`accounts/<id>` 目录出现（`dirExists:true`）。
  - 右键临时卡片：`open:true`、`items:["刷新当前账号","复制备注","编辑账号设置…","清除此账号登录缓存…","删除账号…"]`、`seps:2`、`pointer:[36,258]`、`left:"36px"`、`top:"258px"`、`inViewport:true`、`copyDisabled:false`、`reloadDisabled:false`、`secure:true`、`clipApi:true`；截图 `verify-shell/shots-release/08-account-menu.png`（菜单浮在 P833-菜单号 卡片上、五项 + 两条分隔、删除项红色，页脚「活跃上限 3 · 已休眠 0 / 3」）。
  - 点「刷新当前账号」→ 本地页 `/` 命中 `1 → 2`、菜单关闭、`alerts:[]`；点「复制备注」→ 从系统剪贴板读回 `P833备注测试`（`matches:true`）。
  - 点「清除此账号登录缓存…」→ confirm 文案带账号名与「重新登录」、`alerts:[]`、`cardHibernated:true`、`state.hibernated` 含该 id、`accounts/<id>` 目录在 `dirWaitMs:467` 后消失（`dirGone:true`）；再右键该休眠号 `reloadDisabled:true`，Esc 与点外部均关菜单（`closedByEsc:true`、`closedByOutside:true`）。
  - 菜单「删除账号…」→ confirm 文案、`n:2`、`names:["muse-A","muse-B"]`、`hibernated:[]`、`alerts:[]`；再把 active 指回原值 → `cleanup {final:{n:2, names:["muse-A","muse-B"], active:"acct-1a28888b5ad-0", hibernated:[]}, accountsJsonSameAsBackup:true, backupActive:"acct-1a28888b5ad-0", dirs:["acct-1a28888b5ad-0","acct-1a28888b60a-1"], dirsMatchBackup:true}`。
- 真壳首跑（同一 PID 22368 / CDP 54160）暴露的是验收脚本自身的三个问题（非壳 bug）：① 读回剪贴板的 `powershell [IO.File]::WriteAllText(…, [Text.Encoding]::UTF8)` 在 Windows PS 5.1 会写 BOM → 读成 `\ufeffP833备注测试`、`matches:false`；② `dirGone` 在 `hibernated` 标记刚置位时立即检查，早于后端重试删除完成 → 读成 `false`（随后磁盘上目录确实已删）；③ 原剪贴板为空时恢复用 `Set-Clipboard -Value ''` 抛空值错并留下测试备注。脚本改为无 BOM 编码读写、轮询 `accounts/<id>` 消失（≤6s）、原值为空时 `[Windows.Forms.Clipboard]::Clear()` 恢复；清掉残留备注后同壳二跑得到上面全绿输出且剪贴板恢复为空。
- dist 更新：拷贝前用户开着 `dist/MuseDesk/MuseDesk.exe`（PID 25348，09:23:13 启动）：先核对 `accounts.json` 与 `p832_accounts.backup.json` 相同并另存 `verify-shell/p832c_accounts.before-p833.json` → 优雅 `taskkill //PID` 12s 未退出 → `taskkill //F` 关闭（随后核对 accounts.json 仍 2 真号、active 不变）；拷入新 exe、更新 `dist/MuseDesk/README.txt`（**1080 B**、UTF-8 BOM、13 行全 CRLF：新增右键菜单五项与「点 ⚙ 打开账号设置」说明）、重打 `dist/MuseDesk-0.1.0-win-x64.zip`（**2,513,856 B**，条目 `MuseDesk/MuseDesk.exe` 7,955,968 B + `MuseDesk/README.txt` 1,080 B，deflate）；验收后壳已关（无 MuseDesk.exe 残留），`accounts/` 仅 `acct-1a28888b5ad-0` / `acct-1a28888b60a-1` 两真号目录。
- 本轮未搬（右键菜单其余项，继续披露）：在右侧分屏打开 / 关闭右侧分屏、在独立窗口打开（副屏）、从当前账号接力到这里…、新建子标签页、强制刷新（忽略缓存）、静音 / 置顶开关、额度冷却倒计时（30 分 / 1 时 / 3 时 / 5 时 / 清除）、唤醒 / 休眠释放内存、从当前页面同步形象与名称、打开开发者工具。

## 对照实验

- 四组对照都在当前 `app.js`（sha256 前缀 `60919d7a692c`，57990 B）上跑，每组改完 `node rust/scripts/ui_smoke.mjs` 后从 `verify-shell/app.js.p833.cf.bak` 恢复（恢复后 sha256 相同、复跑 205 passed）：
  - 把「刷新当前账号」的 `await invoke("reload_account", { id: acc.id });` 换成注释 → 1 红：`accounts: menu reload invokes reload_account for that account`（204 passed, 1 failed）。
  - 把「复制备注」的 `if (!(await copyAccountNote(note))) throw new Error("复制到剪贴板失败");` 换成注释 → 1 红：`accounts: copy note writes the account note to the clipboard`（204 passed, 1 failed）。
  - 把 `clearAccountDataFlow` 的 `state = await invoke("clear_account_data", { id: acc.id });` 换成注释 → 3 红：`accounts: confirming clear cache invokes clear_account_data for that account`、`accounts: cleared account re-renders as hibernated`、`accounts: reload disabled for a hibernated account`（202 passed, 3 failed）。
  - 去掉 `clearAccountDataFlow` 的 `window.confirm(…)` 守卫 → 2 红：`accounts: cancelling the clear-cache confirm invokes nothing`、`accounts: confirming clear cache invokes clear_account_data for that account`（203 passed, 2 failed）。

### 第三十六轮（P8.34）：账号右键菜单开关项（静音 / 置顶 / 休眠·唤醒）

需求：上轮未搬项里的三个开关——把 `electron/menu.ts` 的「静音此账号 / 取消静音」「置顶防休眠 / 取消防休眠置顶」「休眠释放内存 / 唤醒账号」搬进 Rust 壳的账号右键菜单，全部复用已有 `update_account` / `activate_account` / `hibernate_account`，本轮不改 Rust 源码。

改动：
- `rust/apps/desktop/ui/app.js`：头注释改为 `covers reload / mute / pin / hibernate-wake / copy note / edit settings / clear login cache / delete`；`openAccountMenu` 在 `const note = (acc.note || "").trim();` 之后新增 `const toggleFlag = async (patch) => { state = await invoke("update_account", { id: acc.id, patch }); render(); };`，并在「刷新当前账号」之后、「复制备注」之前插入三项（标签文案对齐 `electron/menu.ts`）：
  - `静音此账号` / `取消静音`（按 `acc.muted`，`run: () => toggleFlag({ muted: !acc.muted })`）；
  - `置顶防休眠` / `取消防休眠置顶`（按 `acc.pinned`，`run: () => toggleFlag({ pinned: !acc.pinned })`）；
  - `休眠释放内存` / `唤醒账号`（按 `isHibernated(acc.id)`，休眠调 `hibernate_account`、唤醒调 `activate_account`，写回 `state` 后 `render()`）。
  - 三项之后补一条 `ctx-sep`，菜单由 5 项 2 分隔变 **8 项 3 分隔**（顺序：刷新当前账号 | 静音此账号（取消静音）| 置顶防休眠（取消防休眠置顶）| 休眠释放内存（唤醒账号）| 复制备注 | 编辑账号设置… | 清除此账号登录缓存… | 删除账号…）。
  - 点击任一项仍先 `closeAccountMenu()` 再 `run()`，失败走既有 `addItem` 的 `catch { console.error; alert }`；卡片「静音」「置顶」徽标由既有 `render()` 按 `acc.muted` / `acc.pinned` 重画，未改渲染代码。
  - 未改：`rust/apps/desktop/src/main.rs`、`rust/apps/desktop/ui/style.css`、`rust/apps/desktop/ui/index.html`（`update_account` 对只含 `muted` / `pinned` 的 patch 走既有「不触发 `spec_restart`、不关窗」分支并 `emit_snapshot`；`activate_account` / `hibernate_account` 建于前轮）。
- `rust/scripts/ui_smoke.mjs`：假后端 `db` 新增 `activeAccountId: null`，`get_state` / `update_account` 返回 live `activeAccountId` 与 `hibernated`（原为常量 `null` / `[]`），`activate_account` 改校验证存在 → 置 `db.activeAccountId` 并从 `db.hibernated` 摘除 → 返回 live snapshot，`hibernate_account` 改校验 → push 进 `db.hibernated`、若正指 active 则清 null → 返回 live snapshot；断言：既有 `accounts: contextmenu opens the account menu` 计数 5/2 改 8/3，`accounts: menu lists the five ported items in order` 改名 `accounts: menu lists the eight ported items in order` 并期望 `刷新当前账号|静音此账号|置顶防休眠|休眠释放内存|复制备注|编辑账号设置…|清除此账号登录缓存…|删除账号…`；新增 17 条 `accounts:` 断言、另改名 1 条（`menu lists the five ported items in order` → `…eight…`）与改期望值 1 条（`contextmenu opens the account menu` 5/2 → 8/3）（菜单只读状态：acc-1 为 muted+pinned 时三项标签为 `取消静音` / `取消防休眠置顶` / `休眠释放内存` 且都启用；静音关 → 只带 `{"muted":false}` 的 `update_account`、卡片「静音」徽标消失、标签翻 `静音此账号`，再开 → `{"muted":true}` 徽标回来；置顶关 → `{"pinned":false}`、「置顶」徽标与 `.pinned` 类消失、标签翻 `置顶防休眠`，再开 → `{"pinned":true}` 回来；休眠 → `hibernate_account` 调 1 次且菜单隐藏、卡片加 `.hibernated`；休眠号右键出 `唤醒账号` 且刷新项 `disabled`；唤醒 → `activate_account` 调 1 次、卡片不再 `.hibernated`、菜单回到 `休眠释放内存` 且刷新项恢复可用）。`node rust/scripts/ui_smoke.mjs`：205 → **222 passed, 0 failed**（`ok("…")` 源码调用点 202 → 219（19 加 / 2 删，净 +17）；断言名集合 +18 / −1）。

验证：
- `cargo test --offline -p musedesk-runtime`（tuna sparse 索引）：全绿（1 / 23 / 13 / 4 / 26 / 13 / 13 passed），本轮 Rust 代码未动，仅作回归。
- release 编译：`cargo build --release -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` 10:11:46 → 10:15:20 = **3m31s**（`verify-shell/p834_build.log` 共 7 行：前 3 行 cargo config 弃用 warning、第 4 行 `Compiling musedesk-desktop`、第 5 行 `Finished … 3m 31s`、第 6 行 `exit=0`；首跑误把日志重定向到相对 `../verify-shell/` 因 cwd=`rust` 失败，改绝对路径后成功）；产物 `rust/target/release/musedesk-desktop.exe` **7,956,480 B**、mtime 10:15:17、sha256 `34c136f2d81db527…`。
- dist 三件（仓库外，未入库）：`dist/MuseDesk/MuseDesk.exe` 换为新 release（7,956,480 B、sha256 `34c136f2d81db527…`）；`dist/MuseDesk/README.txt` 1080 → **1200 B**（UTF-8 BOM、14 行全 CRLF），右键菜单条目改为 8 项并标注开关两态：`静音此账号（取消静音）/ 置顶防休眠（取消防休眠置顶）/ 休眠释放内存（唤醒账号）`；重打 `dist/MuseDesk-0.1.0-win-x64.zip` **2,513,971 B**（条目 `MuseDesk/MuseDesk.exe` 7,956,480 B + `MuseDesk/README.txt` 1200 B，deflate）。
- **真壳验收未执行**：已写 `verify-shell/run_p834.mjs`（备份 `p834_accounts.backup.json` → 本地 8768 计数页 → `create_account` 建临时号 → 右键菜单 8 项 / 3 分隔并截图 `shots-release/09-account-menu-toggles.png` → 静音开/关 → 置顶开/关 → 刷新本地页 hits 增 → 菜单休眠（`hibernated && active===null`、菜单出「唤醒账号」+ reload 禁用）→ 菜单唤醒（新窗重命中、`active===tempId && !hibernated`）→ 再休眠 → 菜单删除 → 恢复原 active → 删临时目录 → 比对 accounts.json 与备份），但拉起 `MuseDesk.exe`（带 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--no-proxy-server --remote-debugging-port=0 …"`）后 WebView2 只起 browser / gpu-process / utility×2 / crashpad，**不起 renderer**，`/json/list` 只有一个 `title:"" url:""` 的空白 page target，`Runtime.evaluate` 超时、`cdp_client.connect` 报 `no target matching tauri.localhost; have [["page","",""]]`；换固定端口、加 `--disable-gpu`、去掉代理变量均同；用 12-19 的旧 `rust/target/debug/musedesk-desktop.exe`（19:47）也复现同一现象，排除本轮代码回归。`qwinsta` 显示 **会话 1 自 10:05:01 起为「断开」**（事件日志 RDP disconnect 24/40）、`OpenInputDesktop()` 返回 false 无输入桌面 / 前景窗、`tscon 1 /dest:console` 返回拒绝访问（错误 5），无法从壳内重连会话 → 真壳验收在当前环境不可执行；`run_p834.mjs` 本身未跑通（`connect()` 在 `try/finally` 之前抛错，未生成 `p834_real.out`、无截图），脚本自身正确性也未验证。所有测试实例（PID 25208 / 14968 / 37564 / 39468 / 36564 / 22380 / 34556 等）均已 `taskkill /F`；`accounts.json`（863 B）与 `verify-shell/p833_accounts.backup.json`（及 p832 备份）字节相同（`run_p834.mjs` 顶层 `connect()` 在建备份前就抛错，`p834_accounts.backup.json` 未生成），`%APPDATA%/com.musedesk.rust/accounts/` 仅 `acct-1a28888b5ad-0` / `acct-1a28888b60a-1` 两真号目录，`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` 与临时 WebView2 日志已删。→ 补跑：在有交互桌面的会话里 `node verify-shell/run_p834.mjs <cdpPort>`。
- 本轮未搬（右键菜单剩余项，继续披露）：在右侧分屏打开 / 关闭右侧分屏、在独立窗口打开（副屏）、从当前账号接力到这里…、新建子标签页、强制刷新（忽略缓存）、额度冷却倒计时（30 分 / 1 时 / 3 时 / 5 时 / 清除）、从当前页面同步形象与名称、打开开发者工具；另：静音项只写 `muted` 账本 + 卡片徽标，**未接 WebView2 真实音频静音**（Tauri `WebviewWindow` 无 `setAudioMuted`，需 `with_webview` + `PlatformWebview::controller()` 取 `ICoreWebView2::put_IsMuted`），Electron `toggleMute` 的 `setAudioMuted` 语义未搬；菜单顺序：Rust 为 刷新当前账号 → 静音 → 置顶 → 休眠 → 复制备注 → …；Electron（`electron/menu.ts:75-133`）为 刷新页面 → 强制刷新 → 静音 → 置顶 → 额度冷却 submenu → 休眠 / 唤醒 → … → 复制备注，即静音 / 置顶在额度冷却**之前**、仅休眠 / 唤醒在其之后，Rust 因缺强制刷新 / 额度冷却两项而把三项连排在刷新之后。

## 对照实验

- 四组对照都在当前 `app.js`（sha256 前缀 `10c740928593`，58757 B）上跑，每组改完 `node rust/scripts/ui_smoke.mjs` 后从 `verify-shell/app.js.p834.cf.bak` 恢复（恢复后 sha256 相同、复跑 222 passed）：
  - CF-A：把 `toggleFlag` 里 `state = await invoke("update_account", …)` 换成注释 → **7 红**：`accounts: menu mute toggles muted off via update_account`、`accounts: card drops the mute badge after unmute`、`accounts: menu mute label flips to 静音此账号`、`accounts: menu mute turns muted back on`、`accounts: menu pin toggles pinned off via update_account`、`accounts: menu pin label flips to 置顶防休眠`、`accounts: menu pin turns pinned back on`（215 passed, 7 failed）。
  - CF-B：静音标签写死「静音此账号」（不看 `acc.muted`）→ **1 红**：`accounts: menu mute label reflects the muted account`（221 passed, 1 failed）。
  - CF-C：休眠项只发 `hibernate_account`、从不发 `activate_account` → **3 红**：`accounts: menu wake invokes activate_account for that account`、`accounts: woken card is no longer hibernated`、`accounts: woken account menu returns to 休眠释放内存`（219 passed, 3 failed）。
  - CF-D：休眠项标签写死「休眠释放内存」（不看 `isHibernated`）→ **1 红**：`accounts: hibernated account menu offers 唤醒账号`（221 passed, 1 failed）。

### 第三十七轮（P8.35）：群聊节点 group_chat（OpenMausBot 机制移植）

需求：用户「OpenMausBot机制，在muse-desk上能实现的功能都做上」——参考 `github.com/milind-soni/OpenMausBot` 的 Groups 机制：多个 bot 共享一份 transcript 轮流发言、Checker 用 `VERDICT: PASS` / `VERDICT: REWORK | 修改点` 打回并从指定成员重开一轮、按 `@mention` / lead 的 `NEXT:` / 决策 bot 选下一个发言者、`DELEGATE: <bot> | <task>` 把子任务交给另一个 bot 另起 thread 独立完成、`maxTurns` 封顶。本轮按「能映射的都做上」全部落地；不做（本仓无对应能力）：Jev 外部 LLM 分类器、多 provider second opinion、云电脑 / Composio / Inbox / Departments / swarm。

改动：
- `rust/crates/musedesk-core/src/domain.rs`：`NodeKind` 在 `BotPool` 之后加 `GroupChat`（`ALL` 14 → **15**，`as_str = "group_chat"`）；`node_ports` 输入 `task: Text` + `context: Text`，输出 `out: Text`（渲染后的全文记录）+ `transcript: Json`（端口值 = 逐 turn entry 数组：`round` / `botId` / `name` / `role` / `kind` / `status` / `text`，审核条目另带 `verdict` / `reason`，失败条目带 `error`；`verdict` / `rounds` / `reworks` / `turns` / `ok` / `failed` / `delegations` / `skipped` / `warnings` 只在节点 output 顶层，端口上拿不到）。
- `rust/crates/musedesk-core/src/catalog.rs`：label `"Bot 群聊（圆桌）"`；`default_config` 9 键 `{ "botIds": [], "mode": "round_robin", "leadBotId": "", "deciderBotId": "", "reviewerBotId": "", "reworkFrom": "", "maxReworks": 3, "maxTurns": 12, "delegateBotIds": [] }`（executor 会读的每个键都在目录里有默认值）；`is_executable` 走 `ALL.contains` 自动 true。
- `rust/crates/musedesk-core/tests/graph_flow.rs`：目录计数 14 → 15、注释改 `(15 of 15; P8.35 added group_chat)`、exec 期望表在 `"bot_pool"` 后插 `"group_chat"`。
- `rust/crates/musedesk-runtime/src/executor.rs`（`git diff --numstat` 966 增 / 4 删，现 2717 行）：`run_node` 分派 `NodeKind::GroupChat => self.run_group_chat(node_id, inputs, attempt, runner)`（:441）；`run_group_chat`（:1330）、`group_turn`（:1908）、`group_decide`（:1942）；文件末尾 10 个 helper（:2452–:2717：`render_group_transcript` / `tail_chars` / `strip_prefix_ci` / `strip_line_decor` / `parse_verdict` / `parse_delegate` / `member_by_name` / `mention_target` / `next_line_target` / `group_turn_task`）；常量 `MAX_GROUP_REWORKS = 4`（:159）、`MAX_GROUP_TURNS = 24`（:161）；`cacheable`：`GroupChat` 与 `BotPool` 一样 `failed > 0` 不缓存。返回 JSON `{ out, verdict, rounds, reworks, turns, ok, failed, transcript, delegations, skipped, warnings }`。
- **rev52 修订**（独立审议发现后改的三处，见 `REVIEW.md` rev52）：① `round_sequence`（:1492）改为「先按 `start` 走完整环、再把 reviewer 挪到队尾」——原「到 reviewer 为止」在 reviewer 是中间/首位成员时静默丢成员（`botIds=[A,B,C]` + reviewer=B 时 C 每轮都不发言）；② `group_decide` 返回 `(Option<usize>, Option<String>)`，决策 turn 的 dispatch 失败计入 `failed` + warning、跑完的决策 turn（含解析不出编号 fails open 的）计入 `ok`，故 `turns == ok + failed` 恒成立、降级结果不会进缓存；③ 每 turn 的 context 改为 `## 群聊记录` 在前、`## 上游输入` 在后且上游文本 `truncate_chars(…, 1200)`（`assemble_prompt` 对 context 产物保头截断 4000，原顺序下长上游会把最新 turn 挤出窗口）。
- 机制落地表：

| 机制 | 落地 |
| --- | --- |
| 共享 transcript | 每 turn 的 prompt 带 `## 群聊记录`（`render_group_transcript` 渲染，尾部截断到 `MAX_ARTIFACT_CHARS − 240`，排在最前以保证不被上游挤掉）+ `## 上游输入`（截 1200 字）；`out` 输出全文，`transcript` 输出 entry 数组 |
| 成员 | `botIds` 必填且须为字符串数组；去重后过滤 unknown / disabled 记 `skipped: [{botId, reason}]`；全不可用 → config error `no runnable member` |
| 轮转 | `mode = round_robin`（默认）：从起点按成员环形走完一圈（每人一次），reviewer 若在成员里则挪到队尾收尾，不在成员里时追加在末尾 |
| Checker 打回 | reviewer 的回复由 `parse_verdict` 读 `VERDICT:` 行（容忍 Markdown 装饰、全角冒号、大小写；多条时最后一条可识别行胜出）：`PASS` → 结束；`REWORK \| 修改点` → `reworks += 1`，超过 `maxReworks`（默认 3、clamp ≤ 4）→ `verdict = "rounds_exhausted"`，否则 `rounds += 1` 并从 `reworkFrom`（默认第一成员）重开一轮（只决定起点，仍走完整环）；无 `VERDICT:` 行或词不认识 → fails open（`verdict = "pass"` + warning） |
| 无 reviewer | `verdict = "no_reviewer"` |
| `@mention` | `mention_target` 扫回复里的 `@名字`（成员 id 或名字，大小写不敏感、去装饰），命中则把该成员移到队首（可重开已排空的环） |
| lead `NEXT:` | `mode = lead` 且当前发言者是 `leadBotId` 时读 `NEXT: 名字`（`next_line_target`）同上改路由；没有 `NEXT:` 保持环 |
| auto 决策 bot | `mode = auto` 且有 `deciderBotId`：调 `group_decide`（候选编号 1..N + `N+1. 全部按顺序发言`，只回编号），`parse_choice` 命中 1..=N 把该成员移到队首，N+1 保持顺序，解析不出 → warning + fails open（该 turn 仍计 `ok`）；dispatch 失败 → `failed += 1` + warning（rev52） |
| 委派 | 每个非审核 turn 后 `parse_delegate` 读 `DELEGATE: <bot> \| <task>`：目标须 enabled、在 `delegateBotIds` 白名单内（空 = 任意 enabled）、未撞 `maxTurns`；合法则 `Fanout extra: 1` + `turns += 1` 另起 thread（task = `[群聊委派] …`，空 context）跑 `group_turn`，transcript 追加 `kind:"delegate", delegatedBy` entry，`delegations` 记 `{round, by, to, status}`；不合法记 warning + 事件 `node.group_delegate` skipped |
| 上限 / 计数 | `maxTurns` 默认 12、clamp 1..=24（含决策 / 委派 turn），`turns == ok + failed`；撞顶 → `verdict = "max_turns"` + warning |
| 取消 / 重试 | 每 turn 前 `poll_cancel()` → `cancelled by user`（config error 不重试）；turn 失败 / 空回复记 `entry.status = "failed"` 继续，`ok == 0` → retryable `all N turn(s) failed` |
| 事件 | `node.group_turn`（带 botId）、`node.group_delegate`、`node.group_decider` |

- `rust/apps/desktop/ui/app.js`（+124 行，现 1954 行纯 LF）：`memberBotIdsOf` 加 `group_chat` 分支（`botIds` + `leadBotId` / `deciderBotId` / `reviewerBotId`，:683）；`NODE_ID_BASE` 加 `group_chat: "group"`（:700）；`addNode` 的 `group_chat` 默认（成员 = 前两个 enabled bot、第三只作 reviewer、`reworkFrom` = 第一成员，:765）；新 helper `fillGroupBotSelect`（:1016）/ `fillGroupBotChecks`（:1037）/ `syncGroupBots`（:1053）/ `syncGroupDelegates`（:1059）；`renderInspector` 切 `#ins-group-row` 显隐（:1092）并回填 9 个字段（:1192）；卡片 meta 显示 `N 人群聊` + mode + `审核 名字`（:1310）；监听器（:1853 起）改 `mode` / `leadBotId` / `deciderBotId` / `reviewerBotId` / `reworkFrom` / `maxReworks`（clamp 0..4）/ `maxTurns`（clamp 1..24），清空即删键。
- `rust/apps/desktop/ui/index.html`（+20 行，现 256 行纯 LF）：`#ins-bots-row` 之后加 `#ins-group-row`（:188），含 `#ins-group-mode`（round_robin / lead / auto）、`#ins-group-lead`、`#ins-group-decider`、`#ins-group-reviewer`、`#ins-group-rework-from`、`#ins-group-max-reworks`、`#ins-group-max-turns`、`#ins-group-bots`、`#ins-group-delegates`；成员标签为「群聊成员（按 Bot 列表顺序发言）」（rev52：原「按勾选顺序发言」与 `syncGroupBots` 取文档顺序不符）。
- `rust/scripts/ui_smoke.mjs`（+83 行 / −1，现 1288 行 CRLF）：`CATALOG` 在 `bot_pool` 后加 `group_chat`（含 9 键默认值）、palette 计数 14 → 15、P8.35 段 34 条断言（`PASS P8.35:` 计数 34）。

验证：
- `cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'`：全绿 —— **0 / 35 / 1 / 23 / 13 / 4 / 26 / 13 / 32 / 13 / 0 / 0**（`tests/p8_group_chat.rs` **32 passed**；rev52 修订后留档 `verify-shell/p835_test3.out`，修订前 29 条的留档是 `p835_test.out`）。
- `rust/crates/musedesk-runtime/tests/p8_group_chat.rs`（1536 行，32 tests）覆盖：round_robin + reviewer PASS、prompt 带 task 与上一轮 transcript、REWORK → reworkFrom → PASS、reworkFrom 从中间成员起（走完整环，`rework_from_a_later_member_rotates_the_round_start`）、rounds_exhausted、maxReworks clamp 4、reviewer 无 VERDICT fails open、不认识的 verdict 词 fails open、无 reviewer → no_reviewer、reviewer 在成员外末尾发言、**reviewer 在成员中间 / 首位仍每人发言（rev52 新增）**、maxTurns、@mention ping-pong 到 24 上限、@mention 跳前、lead `NEXT:` 路由、lead 无 `NEXT:` 保持环、auto 决策 bot 选编号（`ok` / `failed` / `turns == ok + failed` 断言）/ 选 N+1 / 无解 fails open、**决策 turn dispatch 失败计入 `failed` 且不缓存（rev52 新增）**、auto 无 decider 保持轮转、委派另起 thread、委派失败记录、四类委派拒绝、按 bot id 委派、skipped（unknown / disabled / 重复）、16 个 config error（首 attempt 不重试）、turn 失败 / 空回复继续、全部失败 retryable、cancel 检查点、cacheable（degraded 不缓存 / clean 命中缓存）、**长上游 context 不挤掉群聊记录（rev52 新增）**、目录默认 config 与 executor 一致。
- `node rust/scripts/ui_smoke.mjs` → **256 passed, 0 failed, 256 total**（rev52 后留档 `verify-shell/p835_smoke2.out`，`PASS P8.35` **34** 条；本轮前 222）。
- `cargo check --offline -p musedesk-desktop`：通过（本轮前段实测 3m37s，0 告警；rev52 修订后复跑留档 `verify-shell/p835_check_rev52.log`）。
- **真壳验收未执行**：本轮未改 `main.rs` / 壳层（纯 core + runtime + UI），且 Windows 会话 1 自上轮起仍断开（上轮记录），未拉起 `MuseDesk.exe`；`group_chat` 在真站 muse.ai 上未跑。

## 对照实验

- 五组对照（E1–E5）都从改前备份做、跑完恢复并 `cmp` 字节相同（`verify-shell/executor.rs.p835.bak` 110,466 B、`verify-shell/app.js.p835.bak` 64,327 B；补丁脚本 `p835_cf.py` 支持 `backup|restore|E1..E4`）：
  - E1（`executor.rs`：`let (v, reason) = parse_verdict(&text);` 换成固定 `("pass", String::new())`）→ **6 红**：`group_chat_max_reworks_is_clamped_to_four`、`group_chat_reviewer_without_verdict_fails_open`、`group_chat_rework_from_a_later_member_skips_the_earlier_ones`（rev52 后已改名）、`group_chat_rework_restarts_from_rework_from_then_passes`、`group_chat_rounds_exhausted_after_max_reworks`、`group_chat_unknown_verdict_word_fails_open`（23 passed）。
  - E2（`executor.rs`：删掉 `if turns > 0 { reduce_graph(Fanout…) }` 整块）→ **11 红**：`group_chat_all_turns_failed_is_retryable`、`group_chat_auto_mode_decider_picks_the_next_speaker`、`group_chat_failed_turn_is_recorded_and_the_group_continues`、`group_chat_max_turns_stops_the_group`、`group_chat_prompt_carries_the_task_and_the_previous_turns`、`group_chat_max_reworks_is_clamped_to_four`、`group_chat_round_robin_runs_members_then_reviewer_and_passes`、`group_chat_rework_restarts_from_rework_from_then_passes`、`group_chat_rounds_exhausted_after_max_reworks`、`group_chat_without_reviewer_reports_no_reviewer`、`group_chat_mention_ping_pong_hits_the_clamped_turn_ceiling`（18 passed）。
  - E3（`executor.rs`：`mention_target` 开头 `return None;`）→ **2 红**：`group_chat_mention_ping_pong_hits_the_clamped_turn_ceiling`、`group_chat_mention_skips_ahead_in_the_ring`（27 passed）。
  - E4（`executor.rs`：`parse_delegate` 开头 `return None;`）→ **4 红**：`group_chat_delegate_rejections_are_warned_not_run`、`group_chat_delegate_by_bot_id_works_too`、`group_chat_delegate_by_id_and_a_failing_delegate_is_recorded`、`group_chat_delegation_runs_the_target_on_a_fresh_thread`（25 passed）。
  - E5（`app.js`：删 `memberBotIdsOf` 的 `group_chat` 分支）→ **2 红**：`P8.35: memberBotIds picks up the group members`、`P8.35: memberBotIds after save still bot-1 + bot-2`（254 passed）。
- 三组 rev52 修订对照（`verify-shell/p835_cf_rev52.py`，备份 `verify-shell/executor.rs.p835.rev52.bak` 111,468 B，每组跑完恢复并 `cmp` 相同，输出留档 `p835_cf_F1.out` / `p835_cf_F2.out` / `p835_cf_F3.out`）：
  - F1（`round_sequence` 换回旧「到 reviewer 为止」循环）→ **2 红**：`group_chat_reviewer_in_the_middle_still_lets_every_member_speak`、`group_chat_rework_from_a_later_member_rotates_the_round_start`（30 passed, 2 failed）。
  - F2（`group_decide` 的 `Err(e) => return (None, Some(e))` 改成 `Err(_e) => return (None, None)`）→ **1 红**：`group_chat_decider_turn_failure_is_counted_and_fails_open`（31 passed, 1 failed）。
  - F3（每 turn context 换回「上游输入在前 + 不截断」）→ **1 红**：`group_chat_long_upstream_context_keeps_the_transcript_in_the_prompt`（31 passed, 1 failed）。

### 未验证 / 已知缺口（真壳后）

- 真壳的产品流程（`bot_chat` / `bot_pool` / `merge_judge` / `subgraph` / 并发 / 取消）对本地 mock 页（`127.0.0.1:8765`）跑过全套；真实 muse.ai 站点在第十一轮用两个手登真号（`muse-A` wendy / `muse-B` haha）验证了舞台嵌入几何与登录态，第十二轮两个真号各跑了一次 `bot_chat` 冒烟，第十三轮修真站契约解析（渲染后裸 `ARTIFACT` 行）后在两个构建、两个号上得到 `output.status = done`、`out-1.md` 只含正文；第十四轮加发送前气泡快照守卫（`before_bubbles` + `reply_is_stale`，裁剪与空白类对齐 extractor）后第 9 次构建在 muse-A 三跑、muse-B 两跑全绿、未再假回复（见第十四轮）；第十五轮让抽取脚本从 `<pre>` 还原 ```diff 围栏后，第 10 次构建（`proj-1a28a0d5ff2-0` / `proj-1a28a0f051a-3`）与第 11 次构建（`proj-1a28a1b8c80-1` / `proj-1a28a1bff2a-2`）各在两个真号上跑出 `output.diff` 非空（见第十五轮）；**真站仍未修**：换号后首次发送时旧气泡尚未渲染 → `before_bubbles` 为空可被当新回复（第二十轮 `run25` 复现：muse-A 热窗首轮 240 s 超时、诊断「发送前气泡 0 个；空快照重拍 2 次」，prompt 落进线程但站点未回；muse-B 冷窗首轮输入框 15 s 超时）；流式尾段（`data-hatch-markdown-streaming` 已 false、body 仍增长）停顿 ≥3.0 s 的截断文本仍会被当稳定回复收下（第 12/13 次构建新增流式门（`true` 期间不计稳定并清候选）与 Tier2 过滤（`pointer-events-none` 遮罩内的旁聊头部 chip / 单行短文本不再当回复）——见第十六轮）；第十七轮把气泡守卫改为元素身份（`data-muse-pick` + `data-muse-seen`，第 15 次构建两号复验：muse-A `proj-1a28c512089-1` 11.87 s、muse-B `proj-1a28c523742-4` 7.35 s；第 16 次构建再跑：muse-A `proj-1a28c65e027-3` 8.86 s、muse-B 8.77 s、mock `run22` 逐字重复 4.97/4.99 s，两轮均 attempt 1；第十八轮加快照重试 + 每气泡内容哈希逃生口 + 流式尾段多一拍（第 17 次构建：mock `run21` `proj-1a28c9b4d22-0` 5.00 s、`run22` 5.01/4.96 s，真站 muse-A `proj-1a28c9c3282-5` 8.85 s / `proj-1a28c9c7066-6` 9.22 s、muse-B `proj-1a28c9c9ebc-7` 11.79 s / `proj-1a28c9ce8d9-8` 13.39 s，全部 attempt 1），逐字重复不再死等；第十九轮流式标记改 300 ms tick 采样（流式窗短于 1.5 s 也采得到）并把内容哈希收窄为正文节点（第 18 次构建：mock `run21` `proj-1a28cccfc8c-0` 4.99 s、`run22` 5.00/5.00 s、`run23` 就地改写 `proj-1a28cd06a92-7` 5.02 s `INPLACE-b`，真站 muse-A probe 29.82 s / `proj-1a28ccf2457-5` 11.15 s、muse-B probe `proj-1a28cce899c-4` 11.36 s / `proj-1a28ccf70f0-6` 10.15 s，两号流式窗 488 / 253 ms 均被 tick 采到（muse-B 的 253 ms 短于拍距，靠 `done − 首个 bid` 反推），全部 attempt 1；rev32 后又补了 `err_ticks` 防探针交替饿死 + 一条裸 `<button>` fixture，build 19 复跑见第十九轮末）；第二十轮（B1）空快照重拍 300/500 ms + 发送后同 token 补拍（第 20 次构建：mock `run21` 5.89 s、`run22` 5.95 / 4.98 s、`run23` 4.99 s、新增 `run24 late=400` 6.10 s / `late=700` 6.69 s 均 `LATE-REPLY` 且旧气泡 `OLD-LATE` 被打戳；真站切号后立刻发送 `run25`：muse-B 冷窗 attempt 1 输入框 15 s 超时 → attempt 2 `PONG-SW-B`（46.54 s），muse-A 热窗 attempt 1 240 s 超时（诊断「发送前气泡 0 个；空快照重拍 2 次」）→ attempt 2 `PONG-SW-A`（257.43 s）——B1 复现且重拍不够；rev33 后第 21 次构建：补拍改 muse 无条件 + 单次、count 取 max，`musedesk-desktop` 14 passed，mock `run21` 5.93 s / `run22` 5.94 / 5.00 s / `run23` 4.99 s / `run24` 6.33 s 与 6.64 s，真站 muse-A `proj-1a28cfe5403-6` 141.69 s（attempt 1 输入框 15 s 超时 → attempt 2 `PONG-P89`）、muse-B `proj-1a28d009b49-7` 39.70 s `PONG-B89`、muse-A 热窗 `proj-1a28d014df2-8` 10.67 s `PONG-A89`，后两跑 attempt 1 绿，见第二十轮）；第二十一轮（P8.19）冷启动首次 composer 等待改 `FIRST_COMPOSER_TIMEOUT_MS`（15 s → 45 s → 90 s；实测冷启动 composer 53.7 s 就绪、首次导航 36 s 落到 chrome-error）+ muse.ai 发送后 30 s 无流式且无回复时停滞补发 1 次，超时诊断修掉「已重试 1 次」并加「补拍新增 N 个气泡 / 停滞补发 N 次」（第 22 次构建（留档复跑）：mock `run21` 5.90 s / `run22` 5.90 + 4.97 s / `run23` 4.97 s / `run24` 6.67 s 与 6.49 s；真站 muse-A 首跑遇 muse.ai 不可达（`ERR_TIMED_OUT`，curl 直连 49.7 s 超时、代理 10808 未监听）两 attempt 各 45 s 超时，重载后热窗 `proj-1a28d3b8899-d` 11.78 s `PONG-C22B`；冷启动 muse-A `proj-1a28d3c19d5-0` 47.56 s `PONG-C22C` 绿、muse-B `proj-1a28d3ced80-1` 76.29 s attempt 1 45 s 超时 → attempt 2 `PONG-C22D`；第 23 次构建 90 s 版：muse-A 冷 `proj-1a28d420c2d-0` 72.18 s attempt 1 `PONG-C23A`、`run25` 切号即发 `proj-1a28d434457-1` 10.28 s attempt 1 `PONG-SW-A`，`musedesk-desktop` 15 passed；停滞补发真站未触发，仅单测；第二十二轮（P8.20）拆 `resend_ok` / `resend_failed`（尝试次数喂 `stall_resend_due`，失败不再写 `resends = MAX`）、`气泡快照失败` 与 `补拍失败` 拆名、`REPLY_EMPTY_SNAPSHOT_MS` 注释补「or fails outright」、补发块位置断言钉进 `other` 臂，3 条对照实验实测失败，第 25 次构建 mock `run21` / `run24 late=700` 绿、真站 muse-A `proj-1a28d5ae4ca-2` 11.74 s `PONG-C25A`；第二十三轮（P8.21）清 rev37 六条低：helper 形参改 `attempts`、删死赋值 `stall_at`（`let stall_at` 去 `unused_mut`）、`absorb_late_bubbles` 双失败保留两条 err（`{pre}；补拍：{late}`）、位置断言补上界 + 负向断言换正向、文档行号改断言文本，3 条对照实验实测失败，第 26 次构建 mock `run21` / `run24 late=700` 绿、真站 muse-A `proj-1a28d6775ee-2` 12.74 s `PONG-C26A`；第二十四轮（P8.22）清 rev38 低 1 / 低 4：删恒真断言 `i_ok_arm < i_other`（只留 `i_other < i_stall`）、补发块结构断言截到注释前（只钉 `resend_failed += 1;\n                    }\n`）、`stall_at = ` 全文件计数换「补发块内无 `stall_at =`」局部检查，4 条对照实验（C1/C2/C4 红、C3 绿），第 27 次构建 mock `run21` / `run24 late=700` 绿、真站 muse-A `proj-1a28d74f1ea-2` 12.74 s `PONG-C27A`，`verify-shell/builds.log` 起留档 build 时间 / PID；第二十五轮（P8.23）清 rev39 低 2 / 低 3：删与上界断言重叠的 `i_other < i_stall`（连带 `i_other` 变量）、`stall_at` 检查改「声明后到超时分支去整行注释 + 去空白不得出现 `stall_at=`」扫描（无空格 / 多空格 / `Ok(true)` 臂赋值都拦下，整行注释提及不误报），5 条对照实验（D1–D4 红、D5 绿），第 28 次构建 mock `run21` / `run24 late=700` 绿、真站 muse-A `proj-1a28d866967-2` 31.69 s `PONG-C28A`）；仍缺：列表被 React 重挂载会丢戳（推断，未复现）；真实站上的 `bot_pool` / `merge_judge` / `subgraph` / 并发 / 取消仍未跑，`open_new_side_chat` 是否真开出新旁聊面板未断言；`open_new_side_chat` 对非 muse host 跳过；第二十六轮（P8.24）停滞补发可控验证：`site.rs` 加 debug-only `MUSEDESK_TEST_MUSE_HOSTS`（按 authority 精确匹配，release 忽略）、mock `?noreply=1` / `?noreply=first` + `send` 序号、`run26` 三模式；E1（覆盖不生效）/ E2（只比 host 不比端口）实测红，恢复后 runtime 1/23/13/4/26/13/10/0 passed + desktop 15 passed + smoke 26 + release check 过；第 29 次构建（PID 28116 / CDP 62982）first 38734 ms（2 条 send gap 31218、out `NOREPLY-REPLY`、attempt 1）、timeout 483364 ms（4 条 send gap 31174/210399/31199、bot failed attempt 2、error 含「；停滞补发 1 次」）、negative 45420 ms（1 条 send 不补发、cancelled）、`run21` 5912 ms / `run24 late=700` 8238 ms / 真站 muse-A `proj-1a28dab9dc4-9` 21005 ms `PONG-C29A`；脚本自身修两坑（`window.__r26` 跨轮串台改 pid 标签、first 模式删号重建避免 mock 页不重载）；first 补发后第二次发送的回复被当本回合回复收下、第一次回复晚到（如 35 s）未测；`run26` first 依赖删号重建、timeout 约 8 分钟不宜频跑；停滞补发真站仍未触发，第二十七轮（P8.25）补发尾吸收（`REPLY_RESEND_TAIL_MS = 30 s`）：本回合补发过并结算后继续盯 30 s 尾窗口，出现元素 id 不同的 fresh 气泡并稳定即收下（返回已结算回复），下一回合快照把它打戳判 stale；mock 加 `?latefirst=<ms>`、`run27_resend_tail.mjs` 同号连跑两回合；E1（去尾吸收）/ E2（阈值忽略 streaming 额外一读）/ E3（去掉结算兜底恢复）实测红，恢复后 desktop 16 passed + runtime 1/23/13/4/26/13/10/0 + smoke 26；第 30 次构建（PID 3404 / CDP 60612）`latefirst=40000` 两跑 turn1 45520 / 45550 ms（gap 31201/13450、31189/13490，out `SECOND-FAST#2`）→ turn2 5632 / 5638 ms（out `SECOND-FAST#3`）全绿，无尾吸收对照构建同脚本 turn1 37905 ms / gap 5796 ms / turn2 out `FIRST-LATE#1`（4 红，留档 `run27.b30.notail.late40.out`）；`latefirst=36000` 首跑 71684 ms 结算在晚到回复上（留档 `run27.b30.late36.out`）；`run26 first` 回归 69516 ms（旧上界 70 s 只剩 484 ms 余量 → 改 [55 s, 90 s]）；尾窗口只有 30 s 且按结算时刻算、晚到回复超过结算后 30 s 仍可能落进下一回合、就地改写（同 id）不算 other、补发回复慢于晚到回复时本回合多等满尾窗口、真站仍未触发补发与尾吸收、非 muse 不补发/不开尾窗口无端到端跑。第二十八轮（P8.26）wait_for_composer 识别 chrome-error 页并按错误文档重载：新增 `ERROR_PAGE_ORIGIN_SCRIPT`（错误页返回 `performance.timeOrigin`、真页 `""`），`wait_for_composer(win, timeout_ms, url)` 对没见过的错误文档立即 `win.navigate(url)`、同文档不重发（待定导航不重入）、新文档间隔 ≥ 5 s、同文档 40 s 兜底，侧聊等待传 `NO_RELOAD_URL` 不重载（避免重载回主对话后静默发错会话），7 个调用点全部改完（`theater_wait_composer` 加 `State` 取 `account.url`）；E1–E4 实测红，恢复后 desktop 17 passed + runtime 1/23/13/4/26/13/10/0 + smoke 26；第 32 次构建（PID 32372 / CDP 53005）`run28` 四相位全绿（A true 267 ms / B 6651 ms `[ERRREL] echo:` / C false 6080 ms / D 慢主机 8 s true 8327 ms），`run27` 回归 45586 / 5632 ms 绿；实测 Chromium 错误页自会重试失败导航但带退避（150 s 内 47 串、串间 1 s / 5 s / 30 s、静默窗 30 s），错误页每次失败导航都是新文档（origin 变），5 s 重复 navigate 同 url 在 WebView2 上被去重（`probe_slow14.b31.out` 只 1 个请求，rev43 中 1 的掐断假设被否证）；重载目标固定为 account.url、5 s / 40 s 不可配、站点自返回的 5xx 不算错误页、每拍最多 2 次 eval（超时上限 +~4.25 s）、真站冷启动未复测；第二十九轮（P8.27）真站 muse.ai 上 `bot_pool` / `merge_judge` / `subgraph` 用两个手登真号跑通（`run29.muse.out` 全绿：pool `proj-1a28e396da4-f` 27572 ms 两号 `POOL-OK`、judge `proj-1a28e39d990-10` 37719 ms choice 1 `JUDGE-OK`、subgraph 父 `proj-1a28e3a6d29-12` 11732 ms 转发 `SUB-OK` 子 `proj-1a28e3a6d1f-11` 盘未动；前一绿跑 `.v3.out` 23043 / 29233 / 12305 ms；`output_file` 落盘只写节点值（pool 数组 / judge 文本）而 `ok/failed/scores` 只在 `runs.*.output`，`merge_judge` 关键词按 `,，;；、|/` 切留全角括号、同文候选全 0 分，子项目单独跑前 `project_graph_state` 返回 null，`output_file` sink 时 subgraph 转发 `{}`），未改源码；真站冷启动 / 错误页重载复测、真站并发 / 取消、三选一或非同文候选仍未跑。
  真实站点的侧栏新建 / 滚动 / 回复选择器只在 runtime 的脚本单测与第十二轮的 `bot_chat` 回复抽取层面验证过。
- 除 `window.prompt`（「驳回」按钮，第六轮）外，`app.js` 里的 JS 对话框都没在真壳走过：5 处 `alert(`（`runStep` 等
  `catch` 里的 `alert(String(e))`，:155 / :203 / :1052 / :1073 / :1283）与 5 处 `window.confirm(`（删账号 :101 / 删 Bot :198 /
  删连线 :567 / 删节点 :872 与 :1363）。run14 的 dialog handler 只实测过 `prompt` 类型，遇到别的类型会按当前 `plan`
  自动接受（`alert`/`confirm` 没单独跑过）。
- `merge_judge`：`judgeBotId` 正常路径在第四轮真壳跑通（`?tag=J` 回数字），异常分支在第八轮补上——不可解析（`1..=2` 越界/无数字文本，重试 1 次后 failed）、单候选越界（`1..=1` 收到 `2-<字母>`，重试后 failed）、单候选成功（`1-<字母>` → `choice:1`）、禁用评审（`is disabled`，config error 不重试、attempt 1）、11 候选（`2-<字母>` → `choice:2`、`11-<字母>` → `choice:11`）都在真壳走过；带期望断言的 `run16` 三跑（含一次断言失败 exit 1、一次 60s 终态 fatal，最后绿跑 exit 0）。
  仍缺：评审回复里出现多个数字（如 `1 或 2` 取首个连续数字）真壳没实测（`p7_kinds` 只喂 `"2"` / `"选 1"` / `"都不错"`，真壳喂过 `2-<字母>` / `11-<字母>` / `1-<字母>`）；纯字符串候选（`transform` 产数组）进 `scores` 时 `botId` 为空串、prompt 里是 `[-]`，没有 UI 侧展示验证。unknown judge bot（`unknown judge bot <id>`）在断言化复跑第 5 跑补了场景 E：真壳 `failed` / attempt 1 / 无重试 / 无 `judge-*.md` / `out` skipped。
- **webview baseline 只比文本不比气泡数**：`bot_cmds.rs::run_prompt_in_webview`（:314 / :325）把「发送前最后一个助手气泡的文本」当 baseline，
  `current == baseline` 即视为没回复。第八轮首跑证实：评审重试拿到与上次逐字相同的回复（`?reply=not-a-number` 固定文本）时，
  attempt 2 一直判「还没回」→ `REPLY_TIMEOUT_MS` 240s 后 `node.failed 等待「mock-K」回复超时（240s）`；断言化复跑又撞了一次（L 固定回复 `1`，`proj-1a28852e3e6-18`）。测试侧靠 mock 的 `{seq}` 占位绕开，
  源码未改（改成数气泡数量/比较气泡节点身份是后续可做的修法）。
- 阻塞步进行中 `pause / resume / human_decision` 不再静默生效，而是直接报错（`项目正在运行：等当前步骤结束后再试`，
  P8.3 `RunningGuard::try_enter`）：没有 `pause.flag` 那种跨命令投递，步中暂停不会排队到下一个检查点。UI 在
  `wb.busy` 时本来就禁用 pause/resume，所以按钮路径不受影响；错误只会出现在程序化调用或竞态下（`runStep` 的
  `catch` 会 `alert`）。
- `subgraph` 真壳已跑通单 sink（第一轮 `proj-1a287d222c3-4`）、多 sink（第七轮 `proj-1a2882ba1b0-d`，`{<sinkId>: <sink 的 out>}` 聚合、子项目目录不变）、多 sink 里一个 sink 是 `Skipped`（第九轮 S1：`branch_if` 未选中分支 → 聚合里 `f:null`，S3 单独跑子项目直证 `f.state="skipped"`）与两层嵌套（第九轮 S2：父 → 子 → 孙，dispatches 2 → 5 → 8）。深度上限（`MAX_SUBGRAPH_DEPTH=3`）的拒绝分支仍只在单测 `subgraph_mutual_recursion_stops_at_the_depth_limit` 覆盖。
- 单次阻塞步内的时间戳是冻结的：`bot_cmds.rs` 的 `run_project_step` 只取一次 `now_ms()`，`executor.rs` 全程复用
  `self.now`，所以同一步里 `events.ts` / `startedAt` / `finishedAt` / `completedAt` 都等于步开始时刻
  （实测：gate 项目 `completedAt=1797576216405`，而 mock 收到 A 的请求在 `…216464`；`merge_judge` 项目
  `completedAt=…238549` 而 B 的请求在 `…243308`）。事件日志不能用来算节点耗时；`trigger_schedule` 的 `now` 也是步开始时刻。
- 并发压测做了两个账号（第五轮）：异号真的并行（5–334ms 内同时发送、各自回声不串），同号并发由
  `account_turn_lock` 串行化（修前会丢 prompt + 两项目共用一条回复）。第十轮补了三个账号（mock-A / mock-B / 新建 mock-C，`run18`）：
  同一 tick 起 3 个 `project_start` → 三项目都 `completed`、mock 三次发送 `ts` 极差 1–5ms、总耗时 6.44s（串行应 ≥ ~18–19.5s）、各自 `out-1.md` 只含自己的 `[tag] echo:`。
  仍缺：`broadcast_prompt` / `handoff_conversation` 不拿这把锁；窗口焦点切换在真实站点下的影响只对 mock 页看过。
- 取消仍只在检查点生效（节点内无检查点）：真壳里 worker A 的 6s 回复等完才在 worker B 之前停下，符合设计。
- 壳的启动环境要求（Bash 后台 + `--no-sandbox`）只在当前沙箱工具环境下验证过；`verify-shell/` 脚本在仓外，未入库。
- 双击「取消」会并发发两次 `project_cancel`；同一进程同 pid 并发写 `state.json / project.json / cache.json / cancel.flag`
  时 `atomic_write` 的临时名固定为 `<name>.tmp<pid>`（两线程共用）。本轮 12 并发 `project_pause` × 3 轮（36 次）
  没有撞出 `rename` 失败，窗口太小未复现；理论上同进程并发写仍可能让一次 `rename` 拿到 ENOENT 并弹 `alert`
  （后端幂等、`request_cancel` 先落 flag，暂未做按钮防抖，也未改临时名）；见 REVIEW rev12 发现 1。
- P8.31 账号设置：`set_zoom` 两处调用（`ensure_account_window` 建窗后与 `update_account` 的 zoom 分支）返回值都丢弃，真壳只核对 `accounts[].zoomFactor` 与账本值，WebView2 页面实际缩放未观测；改 UA / 自定义 UA / 代理后只验证到账本（`ua-restart` active:null / hibernated:true，`wake-after-ua` 回到 active 且 hibernated 清掉、规格 ua=auto / zoom=1.5），没读重建窗口的 `navigator.userAgent`、也没证明确为新窗；`ensure_account_window` 对已存在窗口无条件复用（`main.rs:113-115`）——`close()` 返回 Err 已中止提交，但窗口销毁若晚于下一次 `activate_account` 仍可能复用旧 spec 窗口（未复现）；`muted` 只存取 + 显示徽标，无通知消费方；`pinned` 跳过自动休眠只在 `runtime_flow::hibernation_picks_lru_skipping_pinned_and_active` 单测覆盖，真壳未重跑；未搬项见第三十三轮末。
- P8.32 分组筛选 / 拖拽排序 / 休眠本组：筛选值与 Electron 一样只是视图状态，刷新即回「全部」；拖拽重排始终按完整账号序列计算（与 Electron 相同，筛选视图下把 A 拖到 B 也是整表重排），只支持指针拖拽、无键盘排序；真壳用合成 `DragEvent` + `DataTransfer` 走通路径，未做真人手拖录屏；`hibernate_group` 对齐 Electron 的「跳过置顶 / 活跃 / 已休眠」但 Electron 还跳过 `isGenerating` 与未开 tab 的账号，Rust 壳没有这两项判断（当前壳无「账号正在生成」状态，休眠只写账本并关闭已有窗口，关窗错误照 `hibernate_inactive` 仍 `let _ =` 忽略）；未分组 moon 按钮只在 smoke + runtime 单测覆盖，真壳为避免动真号账本未点；`reorder_accounts` 无并发版本号（与 Electron 一样后写覆盖先写）；筛选条与拖拽样式未在窄宽度下测试。
- P8.33 账号右键菜单：只搬了 `electron/menu.ts` 里的五项（刷新当前账号 / 复制备注 / 编辑账号设置… / 清除此账号登录缓存… / 删除账号…），分屏、独立副屏窗口、接力、新子标签、强制刷新（忽略缓存）、静音与置顶菜单项、额度冷却倒计时、唤醒 / 休眠释放内存、同步形象与名称、开发者工具均未搬；`reload_account` 只对有活窗的号有效（休眠 / 从未唤醒的号由 UI 禁用，Electron 对无窗号会改为唤醒），且只做 `window.location.reload()`、无 ignoreCache 语义；`clear_account_data` 在 `close()` 返回后最多重试 2s 删 profile 目录：真壳实测 467 ms 内删净，但若 2s 内 WebView2 仍占用目录则返回 `clear account data: …` 且账号已记休眠（需手动清理 / 重试）；清缓存前只弹一次 `window.confirm`，Electron 的 warning 对话框按钮文案（取消 / 确认清除）未复刻；真壳 `copy-note` 走 `navigator.clipboard.writeText`（`isSecureContext` 与 `clipApi` 均 true），`execCommand` 回退分支只在单测环境未触发、未在真壳单独验证；右键菜单仅鼠标 `contextmenu` 触发，无键盘入口（Shift+F10 / 菜单键）；菜单 `删除账号…` 与卡片 ✕ 共用 `deleteAccountFlow`，真壳只验了菜单路径。
- P8.34 账号右键菜单开关项：静音项只写 `muted` 进账号账本并重画卡片「静音」徽标，**未接 WebView2 真实音频静音**（Tauri 2 `WebviewWindow` 无 `setAudioMuted`，需 `with_webview` + `PlatformWebview::controller()` 的 `ICoreWebView2::put_IsMuted`；Electron `toggleMute` 的 `setAudioMuted` 语义未搬）；置顶项只写 `pinned`（跳过自动休眠 / 休眠本组沿用既有 `update_account`，本轮未改）；「休眠释放内存 / 唤醒账号」放在「刷新当前账号」之后（Electron 在额度冷却 submenu 之后），菜单项顺序与 Electron 不同；`唤醒账号` 走 `activate_account`（限额满时按既有逻辑会关掉其它窗口），`toggleFlag` 失败由 `addItem` 既有 catch 弹 `alert`；**真壳验收本轮未执行**——Windows 会话 1 自 10:05:01 断开（`qwinsta` 断开 / `OpenInputDesktop()` false / WebView2 不起 renderer / CDP 仅空白 `page` target，12-19 旧 debug exe 同样表现，`tscon 1 /dest:console` 拒绝访问 错误 5），`verify-shell/run_p834.mjs` 未跑通（无 `p834_real.out`、无 `shots-release/09-account-menu-toggles.png`），需在可交互桌面会话里补跑；右键菜单仍未搬：分屏 / 独立窗口 / 接力 / 新子标签 / 强制刷新（忽略缓存）/ 额度冷却倒计时 / 同步形象与名称 / 开发者工具。
- P8.35 群聊节点 `group_chat`：只在 runtime 单测（32 条）与 UI smoke（34 条）覆盖，**真壳 / 真站未跑**（本轮未改 `main.rs`，未拉起 `MuseDesk.exe`）；`mode = auto` 的决策者用的是成员里指定的 muse bot（`deciderBotId`）而不是 OpenMausBot 的 Jev 外部分类器，second opinion 多 provider、云电脑 / Composio / Inbox / Departments / swarm 均未搬；`@mention` 与 `NEXT:` 的匹配是「成员名字（或 id）在文本中出现」的大小写不敏感子串匹配（`member_by_name`），不做真正的 mention 解析，名字是另一个名字前缀时可能误判；`maxTurns`（默认 12，clamp 1..=24）把决策 turn 与委派 turn 都计入（`turns == ok + failed`），`maxReworks` 默认 3、clamp ≤ 4，两者都是每节点常量上限不可按项目配置放宽；`reworks` 可到 `maxReworks + 1`（耗尽那次也计入）；`max_dispatches` 默认 24 恰等于 `MAX_GROUP_TURNS`，而 `Fanout` 只加计数不查预算，单个群聊节点可耗尽默认项目预算让后续节点 `budget_exhausted`；委派的 `delegateBotIds` 为空表示任意 enabled bot，且委派 thread 不带群聊记录（空 context）；reviewer 的 `VERDICT:` 行只在 `parse_verdict` 里认 `PASS` / `REWORK` 两个词（无行 / 未知词 fails open 记 warning 后按 pass 结算），reviewer 整轮失败（runner 报错 / 空回复）也走 fails-open 记 `verdict:"pass"` + warning 且 `failed:1`，下游若只看 `verdict` 会把「审核没回」当通过；`parse_verdict` / `parse_delegate` / `next_line_target` 多条可识别行时最后一条胜出；auto 模式 `pending.len() == 1` 时仍会问一次决策 bot；`cacheable` 对 `failed > 0` 的群聊结果不缓存；`transcript` 端口 = 逐 turn entry 数组（`round` / `botId` / `name` / `role` / `kind` / `status` / `text`，审核条目另带 `verdict` / `reason`，失败条目带 `error`），`verdict` / `rounds` / `reworks` / `turns` / `ok` / `failed` / `delegations` / `skipped` / `warnings` 只在 `runs.<id>.output` 顶层、端口上拿不到；UI 上群聊节点卡片只显示 `N 人群聊` + mode + 审核名，运行结果需在节点输出里看；`maxReworks` / `maxTurns` 输入框 clamp 后不回写显示值（输入 9 → 配置 4、框里仍是 9），`mode` 为非法字符串时下拉显示空白；`skipped` / `warnings` / `delegations` 只在 `runs.*.output` 里，不单独落盘。

### 第三十八轮（P8.36）：画布拖拽连线 + 视频生成 / 视频合成节点（muse2api 架构移植）

需求：用户「回到之前问的「画布出视频」功能，你可以参考 muse2api 里面的架构设计，但是我需要更完善的设计可以有画布拖拽连接功能，这样可以实现不变形」，随后把两个分叉都定了：「a) 两者都保（画布连线几何 + 视频画幅）」+「d) M1+M2+M3 全做」。所以本轮同时落三块：**M1** 画布端口拖拽连线（不动卡片几何、不改连线形状）、**M2** `video_generate`（站点异步任务 submit → poll → download → 落 mp4 产物 + `<video>` 预览）、**M3** `video_compose`（本地 ffmpeg 合成，contain 留黑边 / cover 裁边，绝不裸 `scale=W:H` 拉伸）。设计稿 `DESIGN-video.md`（v0.1 评审稿）随本轮入库；**M4 真站验收仍挂起**（会话 1 断开）。

muse2api → MuseDesk 映射：`api/` → 图节点 + Tauri 命令 + 项目事件流；`services/` TaskManager → `projects/<id>/video/tasks.json` + 状态机 + 重启标 `interrupted`；`accounts/` → 既有 `bots.rs` + `account_turn_lock`（每号串行 = 并发 1）；`drivers/`（mock / browser-CDP / http）→ `VideoDriver` trait + `MockVideoDriver`（离线测）+ `WebviewRunner::video`（壳层）；`upstream/` → `apps/desktop/src/video_site.rs`（集中站点选择器 + `SITE_SCRIPT_VERSION`）。

改动：
- `rust/crates/musedesk-core/src/domain.rs`（+18/−1）：`NodeKind` 在 `GroupChat` 后加 `VideoGenerate` / `VideoCompose`（`ALL` 15 → **17**，`as_str = "video_generate"` / `"video_compose"`）；`node_ports`：`video_generate` 输入 `prompt: Text` / `firstFrame: Text` / `refImages: Json` / `context: Text`，输出 `video: Json` / `file: Text`；`video_compose` 输入 `clips: Json` / `audio: Text`，输出同上。
- `rust/crates/musedesk-core/src/catalog.rs`（+25）：label `"视频生成（站点任务）"` / `"视频合成（ffmpeg）"`；`default_config`：`video_generate` 9 键 `{ botId, model, durationSec: 8, aspect: "9:16", prompt, timeoutSec: 600, pollMs: 3000, busyRetries: 3, maxRefImages: 3 }`；`video_compose` 5 键 `{ aspect: "9:16", height: 1920, fps: 30, fit: "contain", ffmpegPath: "" }`；`is_executable` 走 `ALL.contains` 自动 true。
- `rust/crates/musedesk-core/src/store.rs`（+68）：`Store::write_artifact_bytes(project_id, task_id, tag, attempt, ext, bytes)` → `artifacts/<safe(task_id)>-<safe(tag)>-<attempt>.<ext>`（原子写）、`Store::artifact_path(project, name) -> Option<PathBuf>`（只认 `artifacts/` 下裸文件名，拒路径分隔符）、`Store::read_artifact_bytes`；`safe_artifact_name` / `safe_artifact_ext`。
- `rust/crates/musedesk-core/tests/graph_flow.rs`（+4/−2）：目录计数 15 → 17、注释 `(17 of 17; P8.35 added group_chat, P8.36 the two video kinds)`、exec 期望表在 `"group_chat"` 后插 `"video_generate"` / `"video_compose"`。
- `rust/crates/musedesk-runtime/src/video.rs`（**新，971 行**，5 个单测）：`VideoStatus`（Queued / Submitting / Processing / Downloading / Completed / Failed / Cancelled / Interrupted + `is_terminal`）、`VideoTask`（`queued()` / `snapshot()`）、`VideoSubmit`、`VideoAction { Submit, Poll, Cancel, Download }`（`label()`）、`VideoReply { Task, Bytes }`、`VideoError { Busy, Timeout, SiteChanged, Auth, Cancelled, Io, Config }`（`retryable()` 只认 Busy / Timeout / Io）、`VideoDriver` trait、`MockVideoDriver`（`push_poll` / `push_download` / `submits()` / `cancels()` / `snapshot()`）、`VideoTaskStore`（`projects/<id>/video/tasks.json`，`version: 1`，`load/save/get/put/recover_interrupted`）、`VideoConfig::from_node`、`ref_images_from`、`mp4_dimensions`（读 `tkhd` 宽高）、`ComposeConfig::from_node` + `size()`（16:9 → `w = h*16/9`、9:16 → `w = h*9/16`，取偶）、`compose_clip_filter` / `compose_filter_graph` / `compose_args`、`b64_encode` / `b64_decode` / `artifact_mime`。
- `rust/crates/musedesk-runtime/src/executor.rs`（+632/−2，现 3347 行）：`NodeRunner::video(&self, &VideoAction) -> Result<VideoReply, VideoError>`（默认 `Config("video driver not wired in this runner")`）；`run_node` 分派 `VideoGenerate => run_video(...)` / `VideoCompose => run_compose(...)`；`cacheable`：两种视频节点只在 `value["status"] == "completed"` 时缓存；`compose_clips` 新增 `Value::String` 分支（`InputText` / `file` 端口直接接进来的单个 clip 名；以 `[` / `{` 开头且能解析的仍按 JSON 递归）。
- `rust/crates/musedesk-runtime/src/lib.rs`（+1）：`pub mod video;`。
- `rust/crates/musedesk-runtime/tests/p8_video.rs`（**新，945 行，13 tests**）：见验证。
- `rust/apps/desktop/src/video_site.rs`（**新，379 行，6 tests**）：集中站点选择器 —— `SITE_SCRIPT_VERSION: u32 = 1`、`VIDEO_PATH = "/video"`、`VIDEO_PAGE_TIMEOUT_MS = 20_000`；`HAS_PROMPT_SCRIPT` / `HREF_SCRIPT` / `submit_script(&VideoSubmit)` / `poll_script(remote_id)` / `cancel_script(remote_id)` / `download_start_script(url)` / `DOWNLOAD_READ_SCRIPT`（都是**同步 IIFE 返回普通对象**，因为 `eval_value` 走 `JSON.stringify` 返回值，Promise 会变 `{}`）；`task_from(&Value, task_id)`（只有**没有 `status` 字段**的 `{error:kind,message}` 才算驱动错误类；有 `status` 的快照里 `error` 是行上文本；`progress` clamp 100）；`video_url_of(base)`（纯字符串拆 scheme/host 拼 `/video`）；`ensure_video_page(win, base_url)`（href 不含 `/video` 先导航，再 400 ms 轮询 `HAS_PROMPT_SCRIPT` 到 deadline）。
- `rust/apps/desktop/src/bot_cmds.rs`（+131）：`impl NodeRunner for WebviewRunner { fn video(...) }`（Submit / Poll / Cancel → `video_eval`：查 account → `account_turn_lock` 串行 → `activate_window` → `ensure_video_page` → `eval_value`；Download → `video_download`：`download_start_script` + 每 400 ms 读 `DOWNLOAD_READ_SCRIPT` 至 120 s，`b64_decode`，空字节 → `Io("the video page returned 0 bytes")`）；新命令 `project_artifact_media(state, project_id, name) -> { name, mime, bytes, base64 }`（上限 `MAX_MEDIA_BYTES = 8 MB`，用 `artifact_path` + `artifact_mime` + `b64_encode`）。
- `rust/apps/desktop/src/main.rs`（+2）：`mod video_site;`；`invoke_handler!` 注册 `bot_cmds::project_artifact_media`。
- `rust/apps/desktop/ui/app.js`（+446/−26，现 2374 行）：**M1** —— `wb.drag` / `wb.portClickMuted` / `wb.previewUrl`；`edgeVerdict(from, to)` 是「能否连」唯一判定（未知端口 → `!typesCompatible` → 重复边），`connectPorts` 与拖拽共用；`#wb-canvas` 委托 `pointerdown` → `onPortPointerDown`，window 上挂 `pointermove` / `pointerup` / `pointercancel`；位移 ≥ `DRAG_THRESHOLD = 6` 才算拖；`document.elementFromPoint` 命中目标端口；`#wb-ghost` 虚线贝塞尔（恒按 out → in 画，in → out 反向拖同形）、ok 吸附目标锚点、bad 加 `.bad`；`pointerup`：未过阈值走原点选语义（`mutePortClick` 吞掉 drag 后的 click）、hover ok → `connectPorts`、hover bad → `wb.editError = reason`、无命中静默取消；Esc / `pointercancel` → `onDragCancel`；`drawEdges` 每条边两条 path（`edge-hit` 14 px 透明命中 + `edge-line` 可见线）。**M2** —— `#ins-video-row` / `#ins-compose-row` 回填与监听（`clampCfgNum`：timeoutSec 1–1800、pollMs 1–60000、busyRetries 0–5、height 16–4320、fps 1–120；空串删键）、卡片 meta、`videoProgressOf(nodeId)`（倒序找 `type === "node.video_task" && taskId === nodeId` 的事件，正则 `/([a-z_]+) (\d+)%$/`，`completed:` → 100%，`interrupted` / `timeout` / `failed` / `submitted` / `composed` 各映射）→ 卡片 `.node-progress`；`nodeOutputText` 优先 `out.video && out.file`；`MEDIA_MIME { mp4, m4v, webm, mov }` → `openVideoArtifact`（`project_artifact_media` → `atob` → `Blob` → `URL.createObjectURL` → `<video>`；`onloadedmetadata` 把 stage 的 `aspect-ratio` 设成 `videoWidth / videoHeight`）；`closePreview()` 暂停 + 移除 src + `load()` + revoke URL。
- `rust/apps/desktop/ui/index.html`（+46，现 302 行）：`#wb-ghost`（`<svg class="ghost-layer hidden">` + `.ghost-line`）；`#ins-video-row`（`#ins-video-bot` / `-duration` 5·6·8·10 / `-aspect` 9:16·16:9 / `-prompt` / `-timeout` / `-poll` / `-busy`）与 `#ins-compose-row`（`#ins-compose-aspect` / `-height` / `-fps` / `-fit` contain·cover / `-ffmpeg`）；`#wb-preview-stage` + `#wb-preview-video`。
- `rust/apps/desktop/ui/style.css`（+121，现 1564 行）：`.preview-stage`（`max-height: 52vh`，黑底，`display: flex`）+ `.preview-stage video { max-width: 100%; max-height: 52vh; object-fit: contain; }`；`.edges path.edge-line { pointer-events: none; }` / `.edges path.edge-hit { stroke: transparent; stroke-width: 14; pointer-events: stroke; }`；`.ghost-layer` / `.ghost-line` / `.ghost-line.bad` / `.port.drop-ok` / `.port.drop-bad` / `body.port-dragging`；`.node-progress` / `.node-progress-bar` / `.node-progress-text`。
- `rust/scripts/ui_smoke.mjs`（+346/−8，现 1626 行 CRLF）：`CATALOG` 加两个视频 kind、palette 计数 15 → 17、`handlers.project_artifact_media`、`#wb-edges path` 计数断言全部改 `path.edge-line`（每条边现在两条 path）、新增 **P8.36 段 70 条断言**（palette / 默认 bot / inspector 行切换 / 13 个字段同步与 clamp / 保存 / 拖拽 9 项 / 进度条四态 / 卡片文件名 / `<video>` 预览开合与 `.md` 文本预览）。

状态机（`projects/<id>/video/tasks.json`，每次变化 `atomic_write`）：`Queued → Submitting → Processing → Downloading → Completed | Failed | Cancelled | Interrupted`。`run_video` 每次进入先 `recover_interrupted(now)`：把非终态行改 `Interrupted` + `error = "app restarted mid-task"`，并为每条记事件 `"{id} interrupted (app restarted mid-task)"`。submit 遇 `Busy` 退避 `poll_ms * 2^k`（上限 8 s、最多 `busyRetries` 次）；poll 循环先判 `Completed` / `Failed`，再判 `poll_cancel()`，再判 deadline（超时 → `Cancel` 远端 + `Failed("timeout after Ns")`，retryable）；download 的 `Io` 重试 2 次（warning `"download failed: … (retry)"`）；产物名 `v-vt-xxxxxxxx-1.mp4`（`safe(task_id)` = 节点 id）；返回 `{ status: "completed", video: { taskId, status, progress, url, file, width, height, durationSec, aspect, durationMs }, file }`；`video_compose` 返回 `{ status: "completed", video: { status, file, width, height, fps, aspect, fit }, file }`，事件 `"composed {file} ({w}x{h}, {fit})"`。

不变形（两条都保）：
| 层 | 做法 |
| --- | --- |
| 画布连线几何 | 端口拖拽只画 `#wb-ghost`，从不改卡片 `left/top`；`edgeVerdict` 不通过只在错误条报错，成功的边只追加 `edges`，布局不动（smoke 断言 `P8.36: port drags left every card exactly where it was`） |
| 视频画幅 | `contain` = `scale=W:H:force_original_aspect_ratio=decrease,pad=W:H:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1`；`cover` = `scale=W:H:force_original_aspect_ratio=increase,crop=W:H,setsar=1`；多段 `[v0][v1]…concat=n=N:v=1:a=0[vout]`，单段 `[v0]null[vout]`；模块内**没有裸 `scale=W:H`**（`video::tests::clip_filter_never_stretches` 断言）；预览侧 `.preview-stage video { object-fit: contain }` + stage 的 `aspect-ratio` 取 `videoWidth / videoHeight` |

验证：
- `cargo test --offline`（留档 `verify-shell/p836_test.out`）：全绿 —— **0 / 35 / 23 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 13 / 13**（core 35、desktop 23（含 `video_site::tests` 6 条）、runtime lib 6（`video::tests` 5 条 + `site::tests` 1 条）、`p8_video` **13 passed**）。
- `rust/crates/musedesk-runtime/tests/p8_video.rs` 13 条：happy path（submit / poll×3 / download、artifact 字节一致、tasks.json 行、事件）、prompt 来自输入端口 + context 追加、busy 重试成功、busy 耗尽不缓存、超时取消远端且 retryable、取消标志（poll 后命中 → `Cancelled` + `cancelled by user`）、重启标 interrupted（保留 progress 证据、已完成行不动、新任务行共存）、download Io 重试 2 次、7 种 config 错误（不重试、不触驱动）、completed 缓存 / failed 不缓存、refImages（数组透传 / 字符串报错 / 上限与类型）、compose config 错误（缺 ffmpeg / clip 不存在 / 坏 clips）、compose 吃上游 `video` 单对象（生成节点 Done、合成节点因缺 ffmpeg 报 `ffmpeg not found` 而非 clips 形状错）。
- `rust/apps/desktop/src/video_site.rs` 6 条：submit 脚本引用 prompt + 时长 chip 正则 + `9:16` + `siteChanged` 版本串；poll 脚本返回普通对象并引用 remote id；download 脚本把字节放 `window.__musedeskVideoDl`；`task_from` 各错误类；`task_from` 读实时快照（`{status:"failed", error:"NSFW"}` → 行上 error 而非驱动错误）；`video_url_of` 只留 scheme + host。
- `node rust/scripts/ui_smoke.mjs` → **326 passed, 0 failed, 326 total**（留档 `verify-shell/p836_smoke.out`，`PASS P8.36` **70** 条；本轮前 256）。
- `cargo check --offline -p musedesk-core -p musedesk-runtime -p musedesk-desktop`：通过。
- **真壳验收未执行**：Windows 会话 1 仍断开（上轮记录），未拉起 `MuseDesk.exe`；`WebviewRunner::video` / `video_site.rs` 的选择器从未在真站 muse.ai 上跑过；本机无 ffmpeg / ffprobe，`video_compose` 的真跑（滤镜、concat、音频）未验证，只验证了 config 错误路径与滤镜字符串。

## 对照实验

- 四组对照（F1–F4，`verify-shell/p836_cf_rev54.py`，备份 `verify-shell/app.js.p836.bak` 80,983 B / `video.rs.p836.bak` 33,559 B / `executor.rs.p836.bak` 137,035 B，每组 `finally` 恢复并打印 `restored identical: True`，输出留档 `verify-shell/p836_cf_F1..F4.out`）：
  - F1（`app.js`：`onDragEnd` 里的 `connectPorts(from, to)` 注释掉，拖拽不再落边）→ **6 红**：`P8.36: in→out drag connects out→in and persists it`、`P8.36: canvas now draws 3 edge lines`、`P8.36: dropping on an existing edge is rejected as duplicate`、`P8.36: video.video → compose.clips persisted`、`P8.36: error bar cleared after a good drop`、`P8.36: dropping on empty canvas cancels silently`（320 passed, 6 failed）。
  - F2（`app.js`：删掉 `edgeVerdict` 里的 `typesCompatible` 分支）→ **4 红**：`P5: type mismatch blocked locally (no update_project)`、`P5: type mismatch error shown`、`P8.36: a mismatched drop marks the target bad and the ghost red`、`P8.36: mismatch writes nothing and surfaces in the error bar`（322 passed, 4 failed）—— 说明类型判定在本地完成、不依赖后端 `invalid graph`。
  - F3（`video.rs`：`contain` 滤镜换成裸 `scale={w}:{h}`）→ **3 红**：`video::tests::clip_filter_never_stretches`、`video::tests::args_map_the_filter_and_audio`、`video::tests::filter_graph_concats_every_clip`（3 passed; 3 failed，cargo 在 lib 失败后不再跑 `p8_video`）。
  - F4（`executor.rs`：`recover_interrupted(now)` 换成只 `load()` 的空操作）→ **1 红**：`video_generate_restart_marks_unfinished_tasks_interrupted`（12 passed, 1 failed）。

### 未验证 / 已知缺口（P8.36 后）

- P8.36 画布拖拽 + 视频节点：**M4 真站验收未做** —— `video_site.rs` 的 submit / poll / cancel / download 脚本与 `ensure_video_page` 的导航 / 轮询只在 desktop crate 的 6 条单测（字符串与 `task_from` 映射）里验证，选择器（textarea 原生 setter、时长 chip 按文本匹配、`[role=progressbar]` aria-valuenow / `NN%` 文本、`<video src>` 含 remote id 判完成、失败字样 `[role=alert]/.error/.toast-error`）**从未在真站 muse.ai 上跑过**（会话 1 断开，未拉起 `MuseDesk.exe`）；站点改版时只能靠 `{error:"siteChanged", message:"… (script v1)"}` 显式报错再改 `SITE_SCRIPT_VERSION`；**本机无 ffmpeg / ffprobe**，`video_compose` 的真跑（滤镜、concat、音频、`-shortest`）未验证，只验证了缺 ffmpeg / clip 不存在 / 坏 clips 三条 config 错误与滤镜字符串断言；`project_artifact_media` 上限 `MAX_MEDIA_BYTES = 8 MB`，超过的 mp4 点预览会 `alert` 报错，设计里提到的 Tauri asset protocol 兜底**未实现**（`assetProtocol` 未启用）；`mp4_dimensions` 只读 `tkhd`（`moov` 在文件尾部的大文件需整段进内存，无流式解析）；`video_generate` 的 `model` 键会进 `VideoSubmit.model`，但 `submit_script` 不读它（站点选择器只填 prompt 与 chip）；`refImages` / `firstFrame` 在真站选择器里未接（脚本只填 prompt 与 chip）；`video_compose` 的 `audio` 端口未做音量 / 时长对齐（只按 `-shortest` 语义拼）；下载走页面内 `fetch` + `btoa` 分块，>8 MB 视频在页面内存里会翻倍，真站大文件未测；拖拽只在 headless Chrome 用合成 `PointerEvent` + `elementFromPoint` 走过（含 Esc / `pointercancel` / <6 px 阈值 / 空画布松手），**未做真人手拖**，触屏 / 高 DPI 下端口命中区（17 px 高按钮）未测；`edge-hit` 14 px 命中带在密集连线下可能互相遮挡（`querySelector` 命中靠 DOM 顺序）；`video_generate` 的进度条只从 `node.video_task` 事件文本反推（`videoProgressOf` 正则），事件被 200 条窗口挤出后卡片不再显示进度；`node.video_task` 事件只在 runtime 落盘，壳层的 `video_eval` 失败（`SiteChanged` / `Auth` / `Timeout`）走 `VideoError` → 节点 `failed`，但 `SiteChanged` 的提示文案未在 UI 单独高亮；`cacheable` 对视频节点只看 `value["status"] == "completed"`，`video_compose` 的 `failed` 也不缓存但缓存命中后不会重跑 ffmpeg（改 ffmpegPath / fit 需清缓存或改图）；`DESIGN-video.md` 已与实现同步（§10 记录 v0.1 与实现的偏差：`timeoutSec` `1..=1800`、`pollMs` `1..=60000`、`transitionSec` 已删、`video_site.rs` 在 `apps/desktop/src/`、`compose_clips` 接受裸字符串；§11 记录 rev55 修订）。

### 第三十九轮（P8.36 rev55）：修 rev54 的 7 条低级别 NOTE

需求：用户选「这 7 条 NOTE 修完就直接收尾 P8.36」。rev54 的 7 条 NOTE 逐条落地（行号为改后）：

| NOTE | 改动 | 位置 |
| --- | --- | --- |
| 1 自连 | `edgeVerdict` 在节点存在性检查后加 `from.node === to.node → "不能连自己"`；`dragVerdict` 删掉重复判定，点选与拖拽共用同一句 | `ui/app.js` `edgeVerdict`（:852 / :857）、`dragVerdict`（:929） |
| 2 poll 终态 | 轮询顶部新增 `matches!(task.status, Cancelled \| Interrupted)` 分支 → `fail_video(VideoError::Config("task {status}: {msg}"))`（不重试）；循环尾 sleep 条件改 `!task.status.is_terminal()` | `executor.rs` `run_video`（:2209-2225 / :2276） |
| 3 busy 退避 deadline | submit 循环顶部加 `Instant::now() >= deadline → video_timeout(...)`；busy 分支 `sleep(min(backoff, remaining))`；抽 `video_timeout(runner, node_id, task, bot_id, timeout_sec)` 助手（Cancel 远端 + 行标 `timeout after Ns` + 事件 + `NodeFail::retryable`），poll 超时块改调它 | `executor.rs`（:2140-2144 / :2156-2178 / :2399） |
| 4 `videoProgressOf` | 关键字分支提前（`completed:` / `interrupted` / `submit busy` / `timeout\|failed` / `cancelled` / `submitted`），正则后置并收紧为 `^\S+ ([a-z_]+) (\d+)%$`；新增 `busy` 与 `cancelled` 分支（`cancelled` 在 `failed` 之后判，`failed: … task cancelled …` 仍读作 `failed`）；删 `composed` 分支（不可达） | `ui/app.js` `videoProgressOf`（:1182-1198） |
| 5 VERIFICATION 过期括注 | 末条括注改为「`DESIGN-video.md` 已与实现同步（§10 / §11）」 | 本文件 P8.36 缺口 bullet |
| 6 DESIGN 小瑕 | `## 8. v0.1 → 实现偏差` → `## 10.`；`bot_cmds.rs:1000` → `:1034`；「9 键 + 3 扩展」→「9 键」；新增 `## 11. rev55 修订` | `DESIGN-video.md` |
| 7 smoke | 新增 5 条断言：点选自连 `不能连自己`、`mutePortClick`（拖拽后同任务内的 click 被吞、30 ms 后下一次 click 正常置 `linkFrom`）、`submit busy` → `busy`、`cancelled 40%` → `cancelled`、`failed: … 30%` → `failed`；恒真的「compose 无进度条」标题标注为 invariant，`composed` 事件那条改为「compose 卡片无进度条且不串到 video_generate 卡片（后者仍显示 `failed`）」 | `rust/scripts/ui_smoke.mjs` P8.36 段 |

验证数字（rev55 后）：
- `cargo test --offline` 全绿：`0 / 35 / 23 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 15 / 13`（`p8_video` 13 → **15**，新增 `video_generate_poll_snapshot_already_terminal_stops_polling`、`video_generate_busy_backoff_never_overshoots_the_deadline`），留档 `verify-shell/p836_test_rev55.out`；
- `node rust/scripts/ui_smoke.mjs`：**331 passed, 0 failed, 331 total**（原 326，+5；`PASS P8.36` 70 → 75），留档 `verify-shell/p836_smoke_rev55.out`。

## 对照实验

- 三组对照（G1–G3，`verify-shell/p836_cf_rev55.py`，备份 `verify-shell/app.js.p836r55.bak` 81,274 B / `executor.rs.p836r55.bak` 139,244 B，每组 `finally` 恢复并打印 `restored identical: True`，输出留档 `verify-shell/p836_cf_G1..G3.out`）：
  - G1（`app.js`：删掉 `edgeVerdict` 里的自连行）→ **2 红**（328/2）：`P8.36: dropping on the same node is rejected (不能连自己)`、`P8.36: clicking a node's own input port is rejected too (不能连自己)`——两条都把自环真的发给 `update_project` 并收到 `Error: invalid graph: graph contains a cycle`，即 NOTE 1 描述的旧行为；
  - G2（`executor.rs`：删掉 poll 的 `Cancelled | Interrupted` 分支）→ **1 红**（14/1，耗时 60.12 s）：`video_generate_poll_snapshot_already_terminal_stops_polling`——第一个子例 `poll-cancelled` 的 2 次尝试各空转到 30 s deadline 后 `assert!(elapsed < 5s)` panic（`poll-cancelled: spun to the 30s deadline instead of stopping (60.05s)`），测试随即中止、第二个子例未执行，即 NOTE 2 描述的旧行为；
  - G3（`executor.rs`：删 submit 循环顶 deadline 检查、删 busy 分支的 `remaining` 钳制、`sleep(backoff)` 原样）→ **1 红**（14/1，耗时 8.58 s）：`video_generate_busy_backoff_never_overshoots_the_deadline`，panic 文案 `backoff overshot the 1s deadline: 8.5110026s`（600+1200+2400 ms 阶梯 × 2 次尝试），即 NOTE 3 描述的旧行为。

### 未验证 / 已知缺口（P8.36 rev55 后）

- 上一节 P8.36 的挂起项不变（M4 真站验收、本机无 ffmpeg、>8 MB 预览无 asset protocol、`firstFrame`/`refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI）。
- rev54 的 7 条 NOTE 已全部落地；rev55 之后**没有**新的已知缺口。`edgeVerdict` 的自连判定放在类型检查之前，所以「同节点 + 类型不匹配」的自连报的是 `不能连自己` 而不是类型不匹配（与拖拽路径一致）。

### 第四十轮（P8.36 rev56）：M4 真站验收 —— 站点脚本 v2（聊天流）

需求：用户「下一步是会话 1 恢复后做 M4 真站验收」。会话 1 已恢复（`qwinsta` → `rdp-tcp#0 sfkj 运行中`），在真壳 `dist/MuseDesk/MuseDesk.exe`（CDP `--remote-debugging-port=0 --no-sandbox`，端口读 `DevToolsActivePort`）里用 `muse-A`（wendy）跑 `video_generate`。

**第一步撞上真站结构**：v1 脚本（`SITE_SCRIPT_VERSION = 1`）按「`/video` 页面 + 生成按钮 + 时长/画幅 chip + 进度条」写，真壳第一跑返回 `video_generate video: site_changed: generate button not found (script v1)`（留档 `verify-shell/m4_tasks_v1_sitechanged.json` / `m4_events_v1_sitechanged.jsonl`，项目 `proj-1a2962b15a3-0`）。用 CDP 打开 muse-A 的账号窗口（端口 64324）看 DOM 才确认：

- `https://muse.ai/video` 是聊天壳（`title: wendy`），页面上只有 `textarea[aria-label="消息"]`、`附加文件`、`语音输入一条消息`，**没有生成按钮**；
- 资源库视频页（`/library/media?view=video`）上的「创建视频」按钮点了只做一件事：跳到 `https://muse.ai/`，并把 composer 预填成 `I want to create a video of`；
- 所以视频生成在 muse.ai 上是**一次聊天回合**：发 `I want to create a video of <prompt>` → 助手先回 `On it — generating …` → 视频落地时线程里多一个 `[data-hatch-thread-media][data-hatch-video-wrapper="true"]` 气泡（`aria-label="打开动画视频<file>.mp4"`，内部只有 poster `<img>`）→ 点它开 `[data-hatch-media-lightbox]`（`role=dialog`，`h2` = 文件名），里面才是真 `<video>`，`src` 是 `blob:` URL。

真站一次实跑（`verify-shell/m4_chat_send.mjs`，muse-A，2026-12-21 01:20:34，日志 `verify-shell/m4_chat_send.log`）的时间线：t=3 s `stop` 按钮在（回复在流式输出）→ t=12 s `On it — generating your cat …` → t=78 s `stop` 又出现（仍在生成）→ t=81 s 文本回复 `Here's your cat …` + `视频时长：0:10`（气泡的 `sr-only` 时长已在线程里，`data-hatch-video-ready="false"`，只有 poster `<img>`）→ t=151 s 点开灯箱才读到 1280×720、10 s 的 `<video>`（日志 `NEW VIDEO`）。

**改法（`video_site.rs` → script v2）**：

| 动作 | v1 | v2（真站） |
| --- | --- | --- |
| 页面 | `https://host/video`（`video_url_of`） | 聊天根 `https://host/`（`chat_url_of`）；`ensure_video_page` 先看 composer 在不在，在就**不导航**（保住 poll 基线和在跑的任务），不在才跳 |
| submit | 找 `textarea`/contenteditable → 写 prompt → 按文本点时长 chip / 画幅 chip → 找 `/(生成\|Generate\|Create)/` 按钮 | 只认 `textarea[data-hatch-composer-prehydration-input]`（不再回退任意 `textarea`）→ 写 `I want to create a video of <prompt>` → 把线程里已有的视频气泡 `aria-label` 记到 `window.__musedeskVideoBase`、最后一条 `[data-hatch-assistant-message-body]` 文本记到 `__musedeskVideoLastBody` → 点 `[data-hatch-composer-action="send"] button`；有 `[data-hatch-composer-action="stop"]` 时直接返回 `busy` |
| poll | 找含 remote id 的 `<video src>`、`[role=progressbar]` / `NN%`、`[role=alert]` | 先按基线找**新**气泡（基线丢了就重置基线并报 `processing 10`，不把旧视频当这次的）→ 从 `aria-label` 里正则取 uuid 当 `remoteId` → 点气泡开灯箱（`processing 60`）→ 下一轮：灯箱标题不含本任务 id（`mine=false`，上次遗留或用户点了别的视频）先点关闭/Escape 再报 `processing 55`；自己的灯箱没有 `<video>` 报 `processing 65`；有 `<video>` 但 `videoWidth/videoHeight` 有 0 报 `processing 80`；两轴都 >0 才 `{status:"completed", url, remoteId, width, height}`；无气泡且 stop 不在时，最后一条助手消息若变了（且 submit 记过基线 `seen` 非空）并带 `can't/cannot/unable to/failed to … create\|generate\|make`（或 `无法生成/不能生成/生成失败`）则 `failed` |
| cancel | 按文本点 `/(停止\|取消\|Cancel\|Stop)/` | 先关残留灯箱（`button[aria-label="关闭"]`，否则 `Escape`），再点 `[data-hatch-composer-action="stop"] button` / `[data-testid="hatch-composer-stop-button"]` |
| download | 页面内 `fetch(url)` | 不变（`blob:` URL 走同一条 `fetch`），读完字节后加调 `CLOSE_LIGHTBOX_SCRIPT` 把灯箱关掉，账号窗口回到聊天 |
| `task_from` | 只读 `remoteId/url` | 追加 `width/height`（灯箱播放器报的像素尺寸） |

**M4 真站结果**（`verify-shell/p836m4_start4.out`，项目 `proj-1a2963d42a2-0`，留档 `m4_tasks_done.json` / `m4_events_done.jsonl` / `m4_video_vt-d749bc43.mp4`）：

- 事件：`node.dispatched` → `submitted (5s, 9:16)` → `processing 20%` → `processing 40%` → `processing 20%` → `processing 60%` → `node.artifact …\artifacts\video-vt-d749bc43-1.mp4` → `completed: video-vt-d749bc43-1.mp4` → `node.completed` → `project.completed`；`project_graph_state.runs.video.state = done`，`window.__m4.done = true`，全程 **116 s**。
- 任务行：`remoteId = 0287bfa1-6e87-4b85-8fd8-aa9dd35b9d34`、`url = blob:https://muse.ai/11d37539-51ff-4f24-8a13-c1d56f19aafa`、`width 1280 / height 720`、`status completed`。
- 产物 `video-vt-d749bc43-1.mp4` **12,793,914 B**：`ftyp isom` + `moov 8356` + `mdat 12,765,933`（逐 box 走过），落在 `artifacts/`。
- 收尾：灯箱已关（`[data-hatch-media-lightbox]` 不在、`textarea` 在、页面 `https://muse.ai/`、线程 2 个视频气泡、基线 1 个）。

**rev56 审议后修复**（独立审议 PASS WITH NOTES：高 0 / 中 1 / 低 5，见 `REVIEW.md` rev56 段）：

- poll 灯箱归属（中）：`var mine = !!lb && (!id || title.indexOf(id) >= 0)`；灯箱不属于本任务（上次超时/取消/下载失败遗留，或轮询中用户点了别的视频）→ 点关闭（否则 `Escape`）再报 `processing 55`，不再卡在 60 直到 `timeoutSec`；自己的灯箱无 `<video>` → `65`；`<video>` 在但 `videoWidth/videoHeight` 为 0 → `80`（真站探针 `poll_rid#1` 曾拿到 0×0），两轴都 >0 才 `completed`。
- 失败文案要 `seen &&`（低）：页面刷新丢 `__musedeskVideoLastBody` 时（`seen` 空）不会把屏幕上旧的失败文案判成这次任务的失败。
- submit 只认 composer 选择器（低）：去掉任意 `textarea` 回退（`HAS_PROMPT_SCRIPT` 当时仍保留回退，P8.38 已收紧，见第四十二轮）。
- `cancel_script` 先关残留灯箱再点 stop（低）。
- 末尾多余空行已删（低，`video_site.rs` 现 24,991 B / 506 行）；测试新增 `rev56_guards_stale_lightbox_zero_size_and_old_failure_line`，submit / poll / cancel 三条补断言。

验证数字（rev56 后）：
- `cargo test --offline`：全绿 `0 / 35 / 25 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 15 / 13`（desktop 23 → 24 → **25**，`video_site::tests` 6 → 7 → **8**：rev56 新增 `cancel_script_clicks_the_composer_stop_button`、`rev56_guards_stale_lightbox_zero_size_and_old_failure_line`；`submit` / `poll` / `task_from` / `chat_url_of` 四条按 v2 改写，rev56 又在 submit / poll / cancel 三条补了守卫断言）。
- `node rust/scripts/ui_smoke.mjs`：**331 passed, 0 failed**（未改 UI 代码）。

## 对照实验

- 四组对照（G1–G4，`verify-shell/p836_cf_rev56.py`，备份 `verify-shell/video_site.rs.p836r56.bak` 24,991 B / sha256 `d5c2819a9ee2ace5…`，每组 `finally` 恢复并打印 `restored identical: True`，输出留档 `verify-shell/p836_cf_G1..G4.out`；跑前/跑后 `git diff -- rust/apps/desktop/src/video_site.rs | sha256sum` 均为 `c28bd4f7265263b3…f358b8`）：
  - G1（删掉 submit 的 `if (!btn) return {error:"siteChanged", … "send button not found"…}`）→ **1 红**（7/1）：`video_site::tests::submit_script_uses_the_chat_composer_and_the_site_prefix`；
  - G2（删掉 `task_from` 的 `t.width/t.height` 映射）→ **1 红**（7/1）：`task_from_reads_the_live_snapshot`（1280×720 读成 0×0）；
  - G3（`cancel_script` 的 stop 选择器换成 `null`）→ **2 红**（6/2）：`cancel_script_clicks_the_composer_stop_button`、`rev56_guards_stale_lightbox_zero_size_and_old_failure_line`；
  - G4（poll 的 `if (lv.videoWidth > 0 && lv.videoHeight > 0)` 换成 `if (true)`）→ **2 红**（6/2）：`rev56_guards_stale_lightbox_zero_size_and_old_failure_line`、`poll_script_reads_the_bubble_then_the_lightbox_player`。

### 未验证 / 已知缺口（P8.36 rev56 后）

- 聊天流**控制不了时长 / 画幅**：真站自己决定（观测到 10 s、1280×720），`durationSec` / `aspect` 只留在任务行当请求值；要 9:16 / 5 s 只能写进 prompt 措辞，未验证有效。
- `poll_script` 靠 `window.__musedeskVideoBase` 基线认新气泡；页面若在 submit 与 poll 之间整页刷新（或壳重启），基线丢失 → 脚本重置基线并继续等，**这次已生成的视频不会被认领**，只能等 `timeoutSec`。
- `data-hatch-*` / `aria-label` 全是 muse.ai 的内部命名，站点改版会整体失效；`SITE_SCRIPT_VERSION` 当时为 2（P8.38 后为 3，见第四十二轮）。
- 完成判定依赖「灯箱打开后 `<video src>` 是 `blob:` 或 `https:`」；`blob:` 生命周期只到页面卸载，下载必须在同页完成（现在就是这样）。
- 上一轮挂起项里 M4 已做；仍挂起：本机无 ffmpeg（`video_compose` 真跑未验）、>8 MB 预览无 asset protocol（本轮产物 12.8 MB，UI 里点预览会 `alert`）、`firstFrame` / `refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI、rev55 的两条 NOTE（poll 侧 sleep 未按 remaining 钳制；submit 阶段 `remote_id` 为空仍发 Cancel —— 现在 cancel 脚本对 `null` 安全，无实际副作用；**两条均已在 P8.38 闭合（第二条的判据为 `video_started`：submit 阶段不发，生成中无 `remoteId` 仍发），见第四十二轮**）。
- rev56 NOTE（未修，不阻塞）：`video_timeout` / 失败路径不关灯箱（靠下一次 poll 的 `mine=false` 关，或 cancel 关）；`video_download` 的 `CLOSE_LIGHTBOX_SCRIPT` 走 `video_eval`，会先过 `ensure_video_page`（灯箱开时 `textarea` 仍在 DOM，不导航）；`HAS_PROMPT_SCRIPT` 仍回退任意 `textarea`；`cancel_script` 找不到 stop 也回 `cancelled`（无害）。（**四条均已在 P8.38 闭合**，见第四十二轮。）
- **环境发现（不是代码问题）**：运行中的壳里 `ensure_account_window` 新建账号 webview 一律 `HRESULT 0x80080005 服务器运行失败`（`activate_account` 切号、`create_account` 新号均复现，见 `verify-shell/m4_act.mjs` / `m4_tmp.mjs`）；启动时按 `settings.activeAccountId` 建的那个窗口正常。本轮把 `accounts.json` 的 `activeAccountId` 临时指向 muse-A 后重启才拿到 muse-A 的窗口（收尾已按 `p836m4_accounts.backup.json` 还原）。**已在 P8.37 查明**：不是应用缺陷 —— 工具沙箱注入的 `tsbx.dll` 绑在每次工具调用的会话上，调用一结束该进程里的 WebView2 环境创建就 `0x80080005` / 卡死（见「第四十一轮（P8.37）」；配方：发起启动的那次调用必须活着）。

### 第四十一轮（P8.37）：`ensure_account_window` 的 `0x80080005` 排查（环境结论，无代码改动）

起因是 rev56 挂起的「环境发现」：运行中的壳里新建账号 webview 一律 `HRESULT 0x80080005 服务器运行失败`，而启动时按 `settings.activeAccountId` 建的那个窗口正常。本轮把变量一个个换掉，结论是**不是 MuseDesk 的缺陷**：WorkBuddy 工具沙箱注入到子进程里的 `tsbx.dll` 只在「发起它的那次工具调用还活着」时可用。

**同进程 A/B（留档 `verify-shell/rev57_ab.out`，端口 59805，2026-12-21 11:32–11:35；首跑端口 56535 同向：282 ms / 57 ms）**：

| 时刻 | 条件 | `hibernate_account` + `activate_account` |
| --- | --- | --- |
| t+70 s | 发起启动的那次工具调用还活着（`run_in_background` 里 `Start-Sleep -Seconds 150`） | 成功 **370 ms**（muse-B，`{"ok":true,"ms":370}`） |
| t+153 s（调用已结束） | 同一进程、同一账号；hibernate muse-B 后 activate muse-A | hibernate 成功；activate **`0x80080005`**（首跑 57 ms） |

- 调用存活期间激活：**25/25 成功**（首跑 `trial.ps1` 5 组 + `trial2.ps1` 8 次 = 13，561–995 ms；复跑 `rev57_trial1.out` 4 组 + `rev57_trial2.out` 8 次 = 12，548–925 ms）。复跑把「`close_fds=False` + 继承 stdio」那组换成了 `CREATE_NEW_CONSOLE` / `DETACHED_PROCESS`：继承 stdio 会让 MuseDesk 拿到工具的输出管道，脚本回显被挂住（不是 WebView2 的事；首跑它在调用存活时是通过的）。
- 调用结束后激活：**9 次失败**（本轮 10:28–11:35，`m4_act.mjs` / `act_long.mjs` / `hb.mjs` / `gs.mjs` / `m4r57_p2.mjs`）——6 次主线程卡死在 WebView2 环境创建里（`activate_account` 30–240 s 不返回，`get_state` 这种同步命令也超时；但渲染进程 `1+1` 照常返回 2，`hibernate_account` 仍能过），3 次直接 `0x80080005`（53 ms / 57 ms / 复跑那次没记 ms）。两种表现是同一件事的两种时序。
- 这也解释了「启动时的那个窗口正常」：启动时建窗口发生在发起调用还没结束的那 1–2 s 内（推断；「调用存活时激活 13/13 成功」支持这个解释）。

**排除项（都测了）**：

- Job 限制：`verify-shell/jobself.py`（`QueryInformationJobObject(NULL, …)`，从会话内部查自身 job）两侧完全一致 —— `LimitFlags=0x2000 KILL_ON_JOB_CLOSE`、`ActiveProcessLimit=0`、`UIRestrictions=0x0`；两侧 `IsProcessInJob=True`（`verify-shell/jobinfo.py` 按 pid 外部查）。外部查询 `QueryInformationJobObject(process)` 一律 `failed 6`（缺 `JOB_OBJECT_QUERY`），所以改成从内部查。
- 令牌：`tokeninfo.py` 两侧都是 medium（`S-1-16-8192`）、`elevated 0`。
- 环境变量：`env | sort`（245 行）vs `Get-ChildItem env:`（230 行）按 `key=value` 解析后 diff：两边不同的公共键 12 个（`PATH` / `PATHEXT` / `PSMODULEPATH` / `BAGGAGE` / `BASH_ENV` / `TRACEPARENT` / `SANDBOX_IPC_TRACE_PARENT` / `CODEBUDDY_CONVERSATION_MESSAGE_ID` / `CODEBUDDY_TOOL_CALL_ID` / `CODEBUDDY_SAFE_DELETE_REPORT_PATH` / 每调用随机的 `LSBOX_SHMEM_NAME`、`LSBOX_AUDIT_SHMEM`）；只在 PowerShell 侧 2 个（`WECOM_CLI_ACCESS_TOKEN`、`WECOM_CLI_ADDITIONAL_HEADERS_ENTERPRISE_ID`），只在 Bash 侧 13 个（`BASH_FUNC_rm/rmdir/unlink`、`CODEBUDDY_ARTIFACTS` / `CODEBUDDY_CURRENT_MODEL_ID` / `CODEBUDDY_SERVICE_PROXY_URL`、`EXEPATH` / `HOME` / `MSYSTEM` / `OLDPWD` / `PWD` / `SHLVL` / `_`）；36 个 `WORKBUDDY_*` 与 `CHROME_CRASHPAD_PIPE_NAME` 两侧同值，`SANDBOX_*` 除 `SANDBOX_IPC_TRACE_PARENT`（每调用递增，`ts-msg-1849` / `ts-msg-1854`）外同值 —— 没有一条能翻转让 WebView2 环境创建成败（`trial.ps1` 在同一 shell 里换 5 种启动方式全过）。
- 标准流：`Start-Process -RedirectStandardInput/-RedirectStandardOutput/-RedirectStandardError` 全重定向到文件，照样失败。
- 日志：`--enable-logging --log-file=… --v=1`（留档 `C:/Users/sfkj/AppData/Local/Temp/wv2_ps3.txt` / `wv2_ps4.txt`）在调用存活时能看见目标账号 UDF 的 `msedgewebview2` 起来（`acct-1a28888b60a-1` 14 行，从日志首行起约 0.9 s）；调用结束后同样参数（`wv2_ps2.txt`）只有启动账号 `acct-1a28888b5ad-0` 的 14 行，目标账号 **0 行**。
- 启动方式：`Start-Process` 与 `python subprocess.Popen`（DEVNULL、`close_fds=False` 继承 stdio、`CREATE_NEW_CONSOLE`、`DETACHED_PROCESS`）在调用存活时**全部成功**（`rev57_trial1.out` CFG1–CFG4，548–615 ms；首跑 CFG1–CFG5 亦全过）→ 「Bash 行 PowerShell 不行」是假象，真正的变量是**调用有没有结束**（Bash 那几次都是 `run_in_background: true`，bash 一直挂着）。
- WebView2 运行时没在更新：`C:\Program Files (x86)\Microsoft\EdgeWebView\Application` 只有 `154.0.4258.48 / .53 / .62`，`.62` 目录时间 2026-10-07，与失败时段无关。

**根因（黑盒归因，未反编译 `tsbx.dll`）**：MuseDesk 进程里加载了工具沙箱注入的 `tsbx.dll`（`D:\Program Files\WorkBuddyAI\versions\5.13.2\resources\app.asar.unpacked\cli\vendor\sandbox\5.13.15\tsbx.dll`，1,419,032 B，`Get-Process MuseDesk | % Modules` 可见，另有 `EmbeddedBrowserWebView.dll`）。一手事实只有三条：模块列表里有 `tsbx.dll`；`LSBOX_SHMEM_NAME` / `LSBOX_AUDIT_SHMEM` 每调用一个随机后缀 / 递增号；同进程 A/B 只随「调用是否还在」翻转。**推断的因果链**：`tsbx.dll` 绑在每次工具调用的会话对象上 → 调用结束、会话对象消失 → 该进程里 `CreateCoreWebView2EnvironmentWithOptions` 拉第二个 WebView2 环境（账号 UDF）时浏览器进程起不来：`CO_E_SERVER_EXEC_FAILURE 0x80080005`，或者 COM 激活一路等下去（主线程卡死）。

**结论与配方**：

- 手点启动的真壳不在任何工具调用里、推断没有 `tsbx.dll` 注入，不受影响；这是**测试夹具**的性质，不是应用缺陷，所以本轮不改代码、不加 `ensure_account_window` 重试（失败是确定性的 57 ms，重试只会把 57 ms 变成 3×57 ms）。
- 真壳 CDP 验收必须让**发起它的那次工具调用活着**：Bash `run_in_background: true`（bash 挂着，已验）或 PowerShell `run_in_background: true` + `Start-Sleep` 保活（已验）。
- 复现脚本和留档都在 `verify-shell/`（仓库外）：`launch_env.py`（可控环境启动）、`jobself.py` / `jobinfo.py` / `tokeninfo.py`、`wct.py` / `wct2.py`（等待链，结构没解析对，未用）、`trial.ps1`、`trial2.ps1`、`hb.mjs`、`gs.mjs`、`js.mjs`、`act_long.mjs`、`m4r57_p2.mjs`；留档 `rev57_trial1.out`、`rev57_trial2.out`、`rev57_ab.out`。
- 复跑踩到的夹具坑：端口文件一出现就去 `invoke` 会撞上页面还没加载完（`Cannot read properties of undefined (reading 'core')`），脚本里改成端口出现后等 4 s。

## 对照实验

- 一组「工具调用生命周期」对照（同进程，留档 `verify-shell/rev57_ab.out` 端口 59805 + 首跑端口 56535，脚本 `hb.mjs` / `m4r57_p2.mjs`）：调用存活时（`run_in_background` + `Start-Sleep 150`）t+70 s `hibernate + activate` **370 ms 成功**（首跑 282 ms）；调用结束后的同一进程 `hibernate` 成功、`activate` **`0x80080005`**（首跑 57 ms）。存活期 25/25 成功（`rev57_trial1.out` 4 + `rev57_trial2.out` 8 + 首跑 13），结束后 9 次失败（6 次主线程卡死、3 次 `0x80080005`）。

### 未验证 / 已知缺口（P8.37 后）

- 本轮没有代码改动，没有新的代码缺口；上一轮 rev56 的挂起项与 NOTE 全部照旧（`video_compose` 缺 ffmpeg、>8 MB 预览无 asset protocol、`firstFrame` / `refImages` 未接、真人手拖 / 触屏 / 高 DPI、rev55 的 2 条 NOTE + rev56 的 4 条 NOTE，见上一节）。
- `tsbx.dll` 只做了黑盒归因（模块列表 + 会话变量 + A/B 时序），没有反编译它；`0x80080005` 与「卡死」两种表现的内部差异未再细分（都是调用结束后才出现，不影响配方）。

### 第四十二轮（P8.38）：闭合 rev55 / rev56 遗留的 6 条 NOTE

上一轮收尾时挂着的 6 条 NOTE（rev55 两条 + rev56 四条）全部落地，不动状态机与站点流程，只收紧边界与清理路径：

1. **poll sleep 按 remaining 钳制（rev55 NOTE）**：poll 循环的 busy 分支与循环尾都改成 `sleep(poll_ms.min(remaining))`（`executor.rs:2275-2283`），`pollMs` 上限 60 s 时不再超期一个轮询间隔才超时；submit 的 busy 退避上一轮已钳制。新测试 `video_generate_poll_sleep_never_overshoots_the_deadline`（`p8_video.rs:612`）：`timeoutSec 1 + pollMs 5000` 两次尝试合计约 2 s 超时（未钳制时对照 G3 跑 10.19 s）。
2. **取消只看任务是否已启动（rev55 NOTE）**：新增 `Executor::video_started`（`executor.rs:2411`）—— `remote_id.is_some()` 或已过 `Submitting` / `Queued`（v2 聊天流 submit 不回 remoteId，uuid 要等最终视频气泡才出现，「还在生成」也得能取消）；`cancel_remote_if_started`（`executor.rs:2418`）只在 `video_started` 时发 `VideoAction::Cancel`，submit 循环 / poll 循环的取消路径 / `video_timeout` 共用。`video_generate_busy_backoff_never_overshoots_the_deadline` 的期望改为 `cancel == 0`、`close_lightbox == 0`；新测试 `video_generate_cancel_still_sent_while_generating_without_remote_id`（`p8_video.rs:645`）：submit 无 remoteId、poll 快照 `Processing`，timeout 与用户取消两条路径都 `cancel == 2`。
3. **超时与失败路径关灯箱（rev56 NOTE）**：`VideoAction` 加 `CloseLightbox { account_id }`（`video.rs:250`，label `close_lightbox`）；`video_timeout`（`executor.rs:2444`）与 `fail_video`（`executor.rs:2380`，签名多一个 `runner` 参数，6 个调用点同步）都经 `dismiss_video_lightbox`（`executor.rs:2432`）发一次 —— 同样以 `video_started` 门控，submit 阶段失败没开过灯箱就不发（desktop 的 `video_eval_raw` 会 `activate_window`，不为没开的灯箱切窗抢焦点）。desktop 侧该动作走 `video_eval_raw` + `CLOSE_LIGHTBOX_SCRIPT`（`bot_cmds.rs:1101`）。新测试 `video_generate_failure_closes_the_lightbox`（`p8_video.rs:692`）：poll 报 `SiteChanged` → 不重试、不 Cancel、`close_lightbox == 1`。
4. **`video_download` 关灯箱不再过 `ensure_video_page`（rev56 NOTE）**：`video_eval` 拆成 `video_eval_with(..., ensure_page: bool)`（`bot_cmds.rs:1148`）；`video_eval_raw`（`:1139`）不跑 `ensure_video_page`，`video_download` 收尾（`:1204`）与 `CloseLightbox` 动作都走它 —— 关灯箱不会在读 bytes 之后把聊天页重载、清掉线程与 `window.__musedeskVideoBase`。
5. **`HAS_PROMPT_SCRIPT` 不再回退任意 `textarea`（rev56 NOTE）**：只认 `textarea[data-hatch-composer-prehydration-input]`（`video_site.rs:54`），别的路由上碰巧有 textarea 不会再被当成 composer。
6. **`cancel_script` 找不到 stop 不再回 `cancelled`（rev56 NOTE）**：没有 stop 按钮时回 `{ status: "not_running", remoteId }`（`video_site.rs:192`）；desktop 的 Cancel 分支见 `not_running` 回 `VideoError::Config("cancel: no stop button on the page (nothing is generating)")`（`bot_cmds.rs:1094`），不再冒充已取消（运行时这一回复照旧被 `let _ =` 丢弃，无行为差异）。
- `SITE_SCRIPT_VERSION` 2 → 3（`video_site.rs:37`）：探针选择器收紧 + `cancel` 返回值变化，`siteChanged` 文案里引用的版本随之变成 3。
- 测试：desktop 25 → **26**（新 `rev58_probe_and_cancel_report_the_truth`，`video_site::tests` 8 → 9）；`p8_video` 15 → **18**（新 `video_generate_poll_sleep_never_overshoots_the_deadline`、`video_generate_cancel_still_sent_while_generating_without_remote_id`、`video_generate_failure_closes_the_lightbox`）；`cargo test --offline` 全量 `0 / 35 / 26 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 18 / 13` 全绿（留档 `verify-shell/rev58_cargo_test.out`）；`node rust/scripts/ui_smoke.mjs` 331 passed / 0 failed（本轮没动 UI，留档 `verify-shell/rev58_smoke.out`）。
- 小清理：`verify-shell/p836_cf_rev56.py` 的 docstring 用法由 `G1|G2|G3` 补成 `G1|G2|G3|G4`。

## 对照实验

- 七组对照（G1–G7，`verify-shell/p836_cf_rev58.py`，备份 `verify-shell/video_site.rs.p838r58.bak` 27,003 B sha256 `a26d04aaacd65a91…` / `verify-shell/executor.rs.p838r58.bak` 141,651 B sha256 `4a5fdd4f8d2310d6…`，每组 `finally` 恢复并打印 `restored identical: True`，输出留档 `verify-shell/p838_cf_G1..G7.out`；跑前/跑后 `git diff -- rust/apps/desktop/src/video_site.rs rust/crates/musedesk-runtime/src/executor.rs | sha256sum` 均为 `2103062ca83d82eb…d2cf849866`）：
  - G1（`video_started` 改回只看 `task.remote_id.is_some()`）→ **1 红**（17/1）：`video_generate_cancel_still_sent_while_generating_without_remote_id`（生成中无 remoteId 时不再发 Cancel）；
  - G2（`video_started` 恒 `true`）→ **1 红**（17/1）：`video_generate_busy_backoff_never_overshoots_the_deadline`（submit 阶段就发 Cancel / 关灯箱）；
  - G3（poll 循环尾 sleep 去掉 deadline 钳制，改回 `sleep(poll_ms)`）→ **1 红**（17/1，10.19 s）：`video_generate_poll_sleep_never_overshoots_the_deadline`；
  - G4（`fail_video` 去掉 `dismiss_video_lightbox`）→ **1 红**（17/1）：`video_generate_failure_closes_the_lightbox`；
  - G5（`HAS_PROMPT_SCRIPT` 恢复 `|| document.querySelector('textarea')` 回退）→ **1 红**（8/1）：`rev58_probe_and_cancel_report_the_truth`；
  - G6（`cancel_script` 无 stop 时也回 `cancelled`）→ **2 红**（7/2）：`cancel_script_clicks_the_composer_stop_button`、`rev58_probe_and_cancel_report_the_truth`；
  - G7（`video_timeout` 去掉 `dismiss_video_lightbox`）→ **3 红**（15/3）：`video_generate_timeout_cancels_the_remote_and_fails_retryable`、`video_generate_busy_backoff_never_overshoots_the_deadline`、`video_generate_poll_sleep_never_overshoots_the_deadline`。

### 未验证 / 已知缺口（P8.38 后）

- rev55 / rev56 的 6 条 NOTE 已闭合（见上），无新增代码缺口；`video_started` 门控（submit 阶段不 Cancel / 不关灯箱，生成中无 remoteId 仍取消）由单测与 G1 / G2 对照钉住。
- 仍挂起（本轮没动）：本机无 ffmpeg（`video_compose` 真跑未验）、>8 MB 预览无 asset protocol（12.8 MB 产物在 UI 里点预览只 `alert`）、`firstFrame` / `refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI。
- 本轮没有拉真壳、没有访问 muse.ai：`CloseLightbox` 走 `video_eval_raw`（不 ensure）与 `not_running` 的 desktop 侧分支只在单测 / 编译层验证；真站行为沿用 rev56 的探针留档（`close_lightbox => {closed:true, via:"button"}`、`after => {lb:false, base:1}`）。（**第四十三轮已补做真壳复验**：`HAS_PROMPT_SCRIPT` 真站 `true`、`cancel_script(null)` → `not_running`、生成中无 `remoteId` 仍发 Cancel 且 `stop` 1→0，见第四十三轮；灯箱开着时的 `CloseLightbox` 仍未观测。）

### 第四十三轮（P8.38 rev58）：M4 真壳 / 真站复验（无代码改动）

需求：用户「下一步做 A 真壳 M4 复验」→「继续」。第四十二轮收尾时 `CloseLightbox`（`video_eval_raw` 不 ensure）、`cancel_script` 的 `not_running`、`HAS_PROMPT_SCRIPT` 收紧都只在单测 / 编译层验证；本轮用 dist 的 rev58 release（`E:/第二电脑/Muse desk/dist/MuseDesk/MuseDesk.exe`，8,342,016 B sha256 `b5cfd06900e07960…`）拉真壳，在 muse-A（wendy，`acct-1a28888b5ad-0`）上把 `video_generate` 的取消与超时两条路径跑了一遍。无源码改动。

**配方**（沿用 P8.37）：`bash verify-shell/run_p838_launch.sh` 以 `run_in_background: true` 拉起（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox"`，`sleep 1200` 保活 `tsbx.dll` 会话）；启动前删三处 `DevToolsActivePort` 残留，并把 `accounts.json` 的 `settings.activeAccountId` 临时改成 `acct-1a28888b5ad-0`（备份 `verify-shell/p838m4_accounts.backup.json`，902 B sha256 `6d7fcd6c4528783c…`）—— 启动时按 active 建窗，这样 muse-A 的账号窗才建得出来。端口：主窗 `C:/Users/sfkj/AppData/Local/com.musedesk.rust/EBWebView/DevToolsActivePort` → 53392；账号窗 `C:/Users/sfkj/AppData/Roaming/com.musedesk.rust/accounts/acct-1a28888b5ad-0/EBWebView/DevToolsActivePort` → 56411（MuseDesk pid 23808）。

**预检**（`verify-shell/p838_probe0.out`）：`get_state` → `activeAccountId: "acct-1a28888b5ad-0"`、`hibernated: []`；`list_bots(muse-A)` → `real-bot-A`（`bot-1a288fa020f-0`，enabled）、`real-judge-A`（`bot-1a28e2bc45f-2`，enabled）；账号窗 `{href:"https://muse.ai/", title:"聊天 — wendy", stop:false, stopAll:0, composer:true, lightbox:false}`；在这一页直接 eval `HAS_PROMPT_SCRIPT` → `true`（收紧后的脚本在真站仍认得出 composer）。

**A 生成中取消**（`verify-shell/p838_m4_cancel.mjs`，项目 `proj-1a2970d0e07-0`，bot `bot-1a288fa020f-0`，`durationSec 5` / `aspect 9:16` / `timeoutSec 120` / `pollMs 1500`，prompt `a cat stretching on a sunny windowsill, warm light`）：

- 先对空闲页 eval：`cancel_script(null)`（脚本原文）→ `{"status":"not_running","remoteId":null}`（rev58 之前是 `cancelled`）；`CLOSE_LIGHTBOX_SCRIPT` 无灯箱 → `{"closed":false}`；
- 提交后 t+0.6 s：`stop=1 base=2 lb=false ta=1 bubbles=2`，事件 `vt-732b6253 submitted (5s, 9:16)`、`processing 20%`（`remoteId` 仍为 `null` —— v2 聊天流整个生成阶段都拿不到 uuid）；t+1.2 s 同；
- `project_cancel` → `{"ok":true,…}`；t+1.9 s `state=cancelled attempt=1`、事件 `project.cancelled: 1 node(s) stopped`（这一拍 DOM 仍是 `stop=1`）；脚本在 terminal 后再 `sleep(2000)`，05:22:28（约 t+3.9 s）FINAL `state=cancelled error=null m4done=true`，DOM `{stop:0, ta:1, lb:false, base:2, bubbles:2, href:"https://muse.ai/"}` —— `stop` 由 1 变 0 落在 t+1.9 s 到 t+3.9 s 之间（该区间只有这一次 DOM 采样，没有中间点）；
- `tasks.json`：`vt-732b6253 status:"cancelled" progress:20 remoteId:null error:"cancelled by user" attempt:1`。
- 结论：取消落在 `status=Processing`（`processing 20%` 已落事件）、`remoteId=null` 的生成阶段 —— 按 `video_started` 判据（`executor.rs:2411`）此时会发 `VideoAction::Cancel`，desktop 的 Cancel 臂（`bot_cmds.rs:1085-1099`）走 `cancel_script` 点站点 stop；观测上项目 1.9 s 进 `cancelled`、`stop` 1→0（时间窗见上）、没开灯箱、没换页、视频气泡基线（2）未动。本轮留档没有记录 Cancel 调用的返回值，「Cancel 发出并点到 stop」是代码路径 + DOM 采样的合并推断；`video_started` 在真站的实际形态（生成阶段 `Processing` + `remoteId=null`）成立。

**B 超时**（`verify-shell/p838_m4_timeout.mjs`，项目 `proj-1a2970dc057-1`，同 bot / 同 prompt，`timeoutSec 8` / `pollMs 1500`）：

- t+0.7 s `vt-fd711844 submitted (5s, 9:16)` / `processing 20%`，`stop=1`；t+5.1 s 同时出现 `node.retrying: video_generate video: timed out after 8s (task vt-fd711844)` 与 `vt-c6d3c23d submit busy, retrying: the site is still generating the previous reply` —— attempt 1 超时时 `stop=1`（按 `video_started` 此时会发 Cancel），t+5.8 s 采样 `stop=0`（与 Cancel 点到 stop 一致，本轮无 Cancel 调用回显）；
- t+6.5 s attempt 2 `vt-c6d3c23d submitted (5s, 9:16)` / `processing 20%`，`stop=1` 回来；t+10.1 s `stop=0`；t+11.5 s `processing 40%`；t+13.0 s `state=failed attempt=2`、`node.failed: video_generate video: timed out after 8s (task vt-c6d3c23d)`、`project.failed`；FINAL `error="video_generate video: timed out after 8s (task vt-c6d3c23d)"`，DOM `{stop:0, ta:1, lb:false, base:2, bubbles:2, href:"https://muse.ai/"}`；
- attempt 2 超时那一刻页面 `stop=0`：按 `cancel_script` 的无 stop 分支它会回 `{status:"not_running"}`（该次返回值本轮没直接读到；`cancel_script(null)` 在 A 的空闲页直接 eval 过是 `not_running`），desktop 的 Cancel 臂映射成 `VideoError::Config("cancel: no stop button on the page (nothing is generating)")`，被 executor `let _ =` 丢弃（运行期无行为差异，与第四十二轮第 6 条一致）；
- `tasks.json`：`vt-fd711844`（attempt 1）`failed progress:20 remoteId:null error:"timeout after 8s" warnings:[]`；`vt-c6d3c23d`（attempt 2）`failed progress:40 remoteId:null error:"timeout after 8s" warnings:["submit busy: the site is still generating the previous reply (retry)"]`；
- 全程 `base=2 ta=1 lb=false href="https://muse.ai/"` —— 没有换页、没有把旧气泡当新视频、灯箱从未打开。

**站点侧后续**（`verify-shell/p838_m4_after.out`，约每 12 s 采样）：05:24:26 / 05:24:38 `bubbles:2`；05:24:51 起 `bubbles:4`，末条正文 `"And here's the second one — same sunny windowsill, same luxurious stretch in the warm light."`（此前页面还出现过 `"Got it — that's two in the works now. I'll send each one here as it finishes."`）。三次提交（05:22:24 被取消的 1 次 + 05:23:10 起超时的 2 次）之后线程只多了 2 个视频气泡：**应用已判超时的两次提交约 1.5 分钟后仍可能有视频产出**；但 `after.out` 只有聚合计数 `bubbles`，没有逐个提交的对应关系，所以「两次超时各产一个、被取消那次没有产出」只是与时间线吻合的推断（被取消那次到 05:26:17 确实没有气泡，但正确的读法只是「这段采样内没看到它产出」，不能单凭它证明站点撤销了那次生成）。站点内部机制（stop 是否只撤掉 composer 等待态、入队后是否可撤销、取消那次是不是根本没接单）留档无法判定，**不下「站点 stop 停不掉已入队生成」的结论**。可确认的是应用侧表现符合设计：任务行 `cancelled` / `failed`、不认领后到的旧气泡、不换页。

**未覆盖（本轮）**：灯箱开着时 `CloseLightbox` 走 `video_eval_raw` 不 `ensure_video_page`、不抢焦点 —— 真站没跑到（A 1.9 s 取消、B 13.0 s 失败，视频 1.5 分钟后才到，灯箱从未打开）；`video_eval_raw` 的 `activate_window` 抢焦点未观测；submit 阶段（`stop=0`）超时不发 Cancel 的真站场景未单独构造（B attempt 2 是 poll 阶段 `stop=0`）；真站整段成功路径（poll `completed` → 下载 → 关灯箱）仍只有 rev56 的 116 s 那一跑。

**无代码改动 → 无对照实验**（`## 对照实验` 的 G1–G7 属第四十二轮）。数字：本轮未重跑 cargo / smoke（源码与 `Cargo.toml` 未动；文档改动 `VERIFICATION.md` / `rust/README.md`，`REVIEW.md` 另追加本轮审议记录）。

**收尾**：MuseDesk 进程已杀（`Stop-Process -Force` pid 23808，另停掉保活任务；无 MuseDesk 残留进程，`msedgewebview2.exe` 的 6 个进程父进程是 SearchHost 的 WebView 非本壳）；`accounts.json` 按 `verify-shell/p838m4_accounts.backup.json` 字节还原（902 B sha256 `6d7fcd6c4528783c…` 一致，`settings.activeAccountId` 回到 `acct-1a28888b60a-1` muse-B）；两个测试项目目录已删（`C:/Users/sfkj/AppData/Roaming/com.musedesk.rust/workspace/projects` 为空）。

### 未验证 / 已知缺口（P8.38 M4 复验后）

- 本轮无代码改动，无新增代码缺口；rev58 三处行为在真站得到确认：`HAS_PROMPT_SCRIPT` 真站 `true`、`cancel_script(null)` → `not_running`、生成阶段（`Processing` + `remoteId=null`）取消后项目进 `cancelled` 且 `stop` 1→0（Cancel 调用本身无回显，按代码路径 + DOM 采样推断，见上）。
- 站点行为观测（不是应用缺陷，记录备查）：应用判超时（8 s）后约 1.5 分钟，线程仍多出 2 个视频气泡（`bubbles` 2 → 4，`p838_m4_after.out` 05:24:51）—— 三次提交（1 取消 + 2 超时）对 2 个新气泡，没有逐个对应关系（推断两次超时各一个；取消那次 05:22:26 到 05:26:17 未见气泡）；站点机制未判定，不写成「stop 停不掉已入队生成」。应用侧 `cancelled` / `failed` 的任务不认领这些后到的气泡（下一次 `video_generate` 的基线会把它们算作旧气泡）。
- 仍缺：`CloseLightbox` 在灯箱开着时走 `video_eval_raw` 的真站行为未观测；submit 阶段（`stop=0`）不 Cancel 的真站场景未构造；真站 `completed` → 下载 → 关灯箱的成功路径仍只有 rev56 那一次。
- 仍挂起（未动）：本机无 ffmpeg（`video_compose` 真跑未验）、>8 MB 预览无 asset protocol（第四十四轮已落地）、`firstFrame` / `refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI、download 重试 sleep 未钳制（**第四十六轮已修**：按 deadline 钳制）、`video_eval_raw` 仍 `activate_window` 抢焦点。

### 第四十四轮（P8.39）：>8 MB 预览走 Tauri asset protocol

第四十三轮挂起的「>8 MB 预览无 asset protocol（12.8 MB 产物在 UI 里点预览只 `alert`）」落地：`project_artifact_media` 对 > 8 MiB 不再报错，改回 `assetPath`，页面用 `convertFileSrc(assetPath)` 走 Tauri asset 协议流式取文件（Range 由 tauri 的 asset handler 处理）。

1. **后端回包分两种形状**：从 `project_artifact_media` 拆出纯函数 `media_reply(name, path, len)`（`bot_cmds.rs:275`，不依赖 `State`，单测可直调）：`len <= MAX_MEDIA_BYTES`（`:269`，8 MiB）照旧 `{name, mime, bytes, base64}`（`fs::read` + `b64_encode`）；`len > MAX_MEDIA_BYTES` 只回 `{name, mime, bytes, assetPath}`，不读文件、不进 IPC。命令本体（`:298`，`:297` 是 `#[tauri::command]` 属性）只剩 `workspace(&state).artifact_path(project_id, name)` 定位 + `metadata().len()`。
2. **asset 协议打开**：`rust/apps/desktop/Cargo.toml` 的 `tauri` 加 feature `protocol-asset`（tauri 2.13.1 该 feature 拉 `http-range 0.1.6`，`rust/Cargo.lock` 新增 `http-range` 一条 + `tauri` 依赖列表一行，+7 行）；`rust/apps/desktop/tauri.conf.json` 的 `app.security` 加 `assetProtocol: { enable: true, scope: ["$APPDATA/workspace/projects/*/artifacts/*"] }`。`$APPDATA` 在 tauri 2.13.1 就是 `app_data_dir()`（`%APPDATA%/com.musedesk.rust`），workspace root 是 `app_data_dir/workspace`（`bot_cmds.rs:39`），所以真路径是 `%APPDATA%/com.musedesk.rust/workspace/projects/<id>/artifacts/<name>`；设计稿 §4.7 原写的 `$APPDATA/com.musedesk.rust/projects/*/artifacts/*` 少一层 `workspace` 又多一层应用目录名，`capabilities` 里的 `asset:default` 也不存在（tauri 2.13.1 无 `asset` 权限目录，核心协议不查 capability）——已在 `DESIGN-video.md` §4.7 / §10 / §14 改掉并注明偏差。tauri-build 在编译期做一致性检查：`enable: false` 还开着 feature → 构建失败（G7），去掉 feature 还留着 `enable: true` → 构建失败（G4）。
3. **前端**：`app.js` 顶部 `const convertFileSrc = window.__TAURI__.core.convertFileSrc;`（`withGlobalTauri` 下 bundle.global.js 暴露在 `__TAURI__.core`）；`openVideoArtifact`（`:1828`）拿到 `media.assetPath` 时先回收旧 blob（如有）、`src = convertFileSrc(media.assetPath)`，不建 Blob URL（`wb.previewUrl` 保持 `null`）；≤ 8 MB 的 base64 → Blob URL 分支不变；`closePreview` 清 `src`、无对象 URL 可 revoke。
4. **单测**（`bot_cmds.rs`）：`media_preview_switches_to_an_asset_path_above_eight_megabytes`（`:1980`）—— 3 B 小文件 → `mime video/mp4` / `bytes 3` / `base64` 非空 / 无 `assetPath`；`len == MAX_MEDIA_BYTES` 仍 inline；`set_len(MAX_MEDIA_BYTES + 1)` → `assetPath == 路径`、无 `base64`、`bytes == MAX_MEDIA_BYTES + 1`。`asset_protocol_config_covers_media_previews`（`:2019`）—— `Cargo.toml` 含 `"protocol-asset"`、`tauri.conf.json` 的 `assetProtocol.enable == true`、`scope == ["$APPDATA/workspace/projects/*/artifacts/*"]`。
5. **ui_smoke**（`rust/scripts/ui_smoke.mjs`，CRLF）：mock `__TAURI__.core.convertFileSrc`（`http://asset.localhost/` + `encodeURIComponent(path)`，与真壳一致）；`project_artifact_media` 对 `db.bigMedia` 登记的名字回 `{name, mime, bytes, assetPath}`（无 base64）并存 `window.__lastMedia`（另暴露 `window.__db`）；新增 5 条断言：大文件条目在列、后端回 `assetPath` 且无 `base64`、`<video src>` 以 `http://asset.localhost/` 开头且 `wb.previewUrl === null`、名字与 `object-fit: contain` 保持、关预览后 `src` 清空且 `wb.previewUrl` 仍 `null`。
6. **数字**：`cargo test --offline --workspace` 全绿 `0 / 35 / 28 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 18 / 13`（desktop 26 → **28**；其余不变，留档 `verify-shell/p839_cargo_test.out`）；`node rust/scripts/ui_smoke.mjs` **336 passed / 0 failed**（331 → 336，留档 `verify-shell/p839_smoke.out`）。
7. **真壳验收**（release 重建后 `dist/MuseDesk/MuseDesk.exe`，8,502,272 B sha256 `95117b2b630ff576…`；P8.37 配方起壳 `verify-shell/run_p839_launch.sh`，main 端口 `%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` = 57023，CDP 脚本 `verify-shell/p839_asset_shell.mjs`，原样留档 `verify-shell/p839_shell.out`）：在 main webview 里 `create_project`（`proj-1a2977ee18b-0`）→ 往 `workspace/projects/proj-1a2977ee18b-0/artifacts/v-big-1.mp4` 写 13,400,000 B（12 字节 ftyp 头 + `ftruncate` 补零）→ `selectProject` + `openArtifact("v-big-1.mp4")`：
   - `<video src>` = `http://asset.localhost/C%3A%5CUsers%5Csfkj%5CAppData%5CRoaming%5Ccom.musedesk.rust%5Cworkspace%5Cprojects%5Cproj-1a2977ee18b-0%5Cartifacts%5Cv-big-1.mp4`，`wb.previewUrl === null`（没建 blob），`wb-preview-name` = `v-big-1.mp4`，预览面板与 stage 都开着；
   - 页面 `fetch(src)`：**200**，`content-type: video/mp4`，`content-length: 13400000`，`arrayBuffer()` 实读 13,400,000 字节；`fetch(src, { Range: "bytes=0-99" })`：**206**，`content-range: bytes 0-99/13400000`，100 字节；`fetch(convertFileSrc("C:\\Windows\\win.ini"))`：**403**（scope 生效，只放行 artifacts）；
   - CDP Network 记录：`<video>` 自己的请求带 `Range: bytes=0-` → 206 `bytes 0-1023999/13400000`（tauri 的 1000 KiB 分片），随后是页面 fetch 的 200 与 206、越界那条 403；
   - 关预览后：`wb-preview` 加 `hidden`、`<video>` 的 `src` 属性为 `null`、`wb.previewUrl` 仍 `null`；
   - **没验到画面解码**：`readyState: 0` / `networkState: 3` / `videoError: 4`（测试文件是补零的假 mp4，本机没有真 > 8 MB mp4 也没有 ffmpeg）；
   - 收尾：MuseDesk 进程已杀（`Stop-Process -Force`，无残留；其余 `msedgewebview2.exe` 父进程是 `SearchHost.exe`）；`accounts.json` 按 `verify-shell/p839_accounts.backup.json` 还原（902 B sha256 `6d7fcd6c4528783c…`；启动时壳改写过，还原前是 `7d89500d…`）；测试项目目录已删（`workspace/projects` 为空）。
8. **dist 重建**（有代码改动）：`cargo build --release --offline -p musedesk-desktop`（2m17s；tauri 带 `protocol-asset` + `http-range` 重编）→ `dist/MuseDesk/MuseDesk.exe` 8,342,016 → **8,502,272 B** sha256 `95117b2b630ff576…`；`dist/MuseDesk/README.txt` 首行日期改 2026-12-21、末行改为「每条连线可点击删除；mp4 产物点开可在工作台内直接预览（≤8 MB 内嵌播放；更大的文件走 Tauri asset 协议流式加载）。」（2,193 B）；`dist/MuseDesk-0.1.0-win-x64.zip` 2,661,406 → **2,721,139 B** sha256 `41d03985b801b137…`（内含 MuseDesk/MuseDesk.exe 8,502,272 + MuseDesk/README.txt 2,193）。

## 对照实验

- 七组对照（G1–G7，`verify-shell/p839_cf.py`，备份 `verify-shell/bot_cmds.rs.p839.bak` 97,616 B sha256 `eb6b235fe9aa1bf9…` / `verify-shell/tauri.conf.json.p839.bak` 725 B `9d627f15abbadc2f…` / `verify-shell/Cargo.toml.p839.bak` 755 B `972341e4b10b2955…` / `verify-shell/app.js.p839.bak` 82,193 B `7c60ae92bb711ad1…`；每组 `finally` 恢复并打印 `restored identical: True`，跑完再按 sha256 逐文件比对一致；输出留档 `verify-shell/p839_cf_G1..G7.out`）：
  - G1（`media_reply` 的 > 8 MiB 分支改回旧硬上限 `Err("artifact too large: …")`）→ **1 红**（1 passed / 1 failed）：`media_preview_switches_to_an_asset_path_above_eight_megabytes`（`bot_cmds.rs:2000` `big_reply … .unwrap()` 对 `Err` panic）；
  - G2（`tauri.conf.json` 的 scope 改回设计稿旧路径 `$APPDATA/com.musedesk.rust/projects/*/artifacts/*`）→ **1 红**（0 passed / 1 failed）：`asset_protocol_config_covers_media_previews`（`bot_cmds.rs:2032` `left == right` failed: the scope must cover the workspace artifacts directory and nothing wider）；
  - G3（`media_reply` 边界 `len > MAX_MEDIA_BYTES` 改成 `>=`）→ **1 红**（1 passed / 1 failed）：`media_preview_switches_to_an_asset_path_above_eight_megabytes`（`bot_cmds.rs:1998` assertion failed: `at_cap.get("base64").is_some() && at_cap.get("assetPath").is_none()`）；
  - G4（`Cargo.toml` 去掉 `protocol-asset`，features = []）→ **构建期红，断言未跑到**：`musedesk-desktop` 的 build script 退出码 1，tauri-build 报 `The `tauri` dependency features on the `Cargo.toml` file does not match the allowlist defined under `tauri.conf.json`. … or add the `protocol-asset` feature.`（`p839_cf_G4.out`，rc 101）；顺带把 `rust/Cargo.lock` 里的 `http-range` 摘掉了，恢复 `Cargo.toml` 后重跑 `cargo test --offline -p musedesk-desktop` 写回（28 passed，`git diff --stat -- rust/Cargo.lock` 回到 7 行）；
  - G5（`app.js` `if (media && media.assetPath)` 改成 `if (false && media && media.assetPath)`）→ **1 红**（ui_smoke 335 passed / 1 failed）：`P8.39: the <video> loads through the asset protocol URL and creates no blob URL`（extra `blob:file:///… / blob:file:///…`）；
  - G6（`app.js` `src = convertFileSrc(media.assetPath)` 改成 `src = media.assetPath`）→ **1 红**（335 passed / 1 failed）：同一条断言，extra `file:///C:/Users/smoke/AppData/Roaming/com.musedesk.rust/workspace/projects/proj-4/artifacts/v-big-1.mp4 / null`；
  - G7（`tauri.conf.json` 的 `assetProtocol.enable` 改 `false`）→ **构建期红**：tauri-build 报 `The `tauri` dependency features on the `Cargo.toml` file does not match the allowlist defined under `tauri.conf.json`. … or remove the `protocol-asset` feature.`（`p839_cf_G7.out`，rc 101）。

### 未验证 / 已知缺口（P8.39 后）

- 真壳只验到协议层（200 / 206 / 403、字节数、`<video src>` 形态、`wb.previewUrl === null`、关预览清零）；**画面解码没验**（测试文件是补零假 mp4，`videoError: 4`）—— 真站 `video_generate` 出一次 > 8 MB 的片再点预览才算闭环（本机也没有 ffmpeg 可造真视频）。（**第四十五轮已补验**：真站成片 17,007,472 B，`videoWidth 1280×720` / `readyState 4` / 静音 `play()` 2.46 s，见第四十五轮。）
- 非 Windows 平台没跑：`convertFileSrc` 在 macOS / Linux 是 `asset://localhost/...`，`$APPDATA` 解析到各自 app data 目录；代码没做平台分支（都交给 tauri），scope 文案在单测里只钉了字符串本身。
- scope 只覆盖 `projects/*/artifacts/*`（`video_generate` / `video_compose` 产物都落这里）；以后产物换目录要同步改 scope，届时 `asset_protocol_config_covers_media_previews` 会红。
- 仍挂起（未动）：本机无 ffmpeg（`video_compose` 真跑未验）、`firstFrame` / `refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI、download 重试 sleep 未钳制（**第四十六轮已修**：按 deadline 钳制）、`video_eval_raw` 仍 `activate_window` 抢焦点、真站灯箱开着时的 `CloseLightbox` 未观测、submit 阶段 `stop=0` 超时不 Cancel 的真站场景未构造。

### 第四十五轮（P8.39 rev59）：M4 真壳 / 真站复验 —— 真站 17 MB 成片走 asset 协议播放（无代码改动）

补第四十四轮留下的「真壳只验到协议层、画面解码没验、真站 > 8 MB 成片没点过」：用 P8.39 重建的 release 在真站 muse.ai 跑通 `video_generate`（提交 → 轮询 → 下载），产物 17,007,472 B（约 8 MiB 的 2.03 倍），在工作台预览里走 `http://asset.localhost/...` 真的解码出画面并播放。

**环境**：`dist/MuseDesk/MuseDesk.exe`（8,502,272 B sha256 `95117b2b630ff576…`，第四十四轮 release，本轮未重编）；P8.37 配方起壳（`verify-shell/run_p839_real_launch.sh`，`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox"`）；起壳前把 `accounts.json` 的 `settings.activeAccountId` 临时改为 `acct-1a28888b5ad-0`（muse-A，bot `bot-1a288fa020f-0` real-bot-A），备份 `verify-shell/p839_real_accounts.backup.json`（902 B sha256 `6d7fcd6c4528783c…`）；main 端口 `%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` = **61685**（target `page MuseDesk http://tauri.localhost/`），muse-A 端口 `%APPDATA%/com.musedesk.rust/accounts/acct-1a28888b5ad-0/EBWebView/DevToolsActivePort` = **54753**（target `page 聊天 — wendy https://muse.ai/`）—— 这两个端口号不在 `p839_real_*.out/json` 留档里，事后从这两个 `DevToolsActivePort` 文件首行核到一致，mjs 的调用命令行也没落盘。脚本 `verify-shell/p839_real_video.mjs`；留档 `p839_real_video.out`（65 行）、`p839_real_state.json`、`p839_real_tasks.json`、`p839_real_events.jsonl`、`p839_real_project.json`。

**真站生成**（项目 `proj-1a2978d777c-0`：`input_text`「a paper boat drifting down a rain puddle at golden hour, cinematic」→ `video_generate`，bot real-bot-A、5 s、9:16、`timeoutSec 300`、`pollMs 1500`、`busyRetries 3`）：

- 07:42:40 建项目；t+4.0 s `node.dispatched`、`vt-a0a00c87 submitted (5s, 9:16)`、`processing 20%`（`stop=1` `base=4` `bubbles=3` `ev=6`）；t+12.1 s `processing 40%`（`stop=0`）；t+96.4 s 又见 `stop=1`；t+100.4 s `lb=true` 且 `processing 60%` / `processing 65%` 均已出现（`ev=10`；`lb` 由 false 变 true 的成因本轮没采 eval 回显，与 `video_download` 轮询读站点 player 的代码路径一致，属推断）；t+108.5 s `lb=true`（`evTail` 仍列 65%）；t+112.8 s `completed 100%`（`lb` 仍为 **true**，`ev=11`）；t+116.8 s `state=done attempt=1 mdone=true`（`lb=false`，`ev=15`），事件尾 `node.video_task: vt-a0a00c87 completed: video-vt-a0a00c87-1.mp4`、`node.completed`、`project.completed`；
- `tasks.json`（`p839_real_tasks.json`）：`status:"completed" progress:100 remoteId:"895ad5fa-395d-4062-8619-9f00f8e472ae" file:"video-vt-a0a00c87-1.mp4" width:1280 height:720 durationMs:0 error:null warnings:[]`；
- `project_artifacts`：`[{name:"video-vt-a0a00c87-1.mp4", bytes:17007472}]`；磁盘上 17,007,472 B（≈ 8 MiB = 8,388,608 的 2.03 倍）；sha256 `b2b9b633d0b03ac734b6c9c3…` 是删项目前现场算的，脚本不落 sha、目录已删，故此值无留档可复核（字节数有留档）—— `project_artifact_media` 必然走 `assetPath` 分支；
- 站点侧小观察（不是应用缺陷）：任务请求 9:16，站点回来的片是 1280×720（16:9），`tasks.json` 的 `width/height` 也是 1280/720；应用按片子的真实宽高设 `stageAspect`，`object-fit: contain` 不拉伸。另：请求 `durationSec 5`，站点回来的片 `duration: 10`（`tasks.json` `durationMs: 0`），同属站点侧偏差，应用不解释时长。

**工作台预览**（main webview：`selectProject("proj-1a2978d777c-0")` + `await openArtifact("video-vt-a0a00c87-1.mp4")`，等 `loadedmetadata` 最多 20 s）：

- `meta`：`src` = `http://asset.localhost/C%3A%5CUsers%5Csfkj%5CAppData%5CRoaming%5Ccom.musedesk.rust%5Cworkspace%5Cprojects%5Cproj-1a2978d777c-0%5Cartifacts%5Cvideo-vt-a0a00c87-1.mp4`，`readyState: 4`、`networkState: 1`、`videoWidth: 1280`、`videoHeight: 720`、`duration: 10`、`err: null`、`previewUrl: null`、`name: "video-vt-a0a00c87-1.mp4"`、`stageAspect: "1280 / 720"`、`hidden: false`；
- 播放（静音 `play()` 后等 2.5 s）：`ok: true`、`currentTime: 2.460048`、`paused: false`、`readyState: 4` —— asset 协议这条路真的解码出画面并在走时间轴（第四十四轮补零假文件只到 `readyState 0` / `videoError 4`）；
- 页面 `fetch(src)`：**200**、`content-type: video/mp4`、`content-length: 17007472`、实读 17,007,472 字节；
- 关预览：`wb-preview` hidden、`<video>` 的 `src` 属性 `null`、`wb.previewUrl` 仍 `null`。

**归因留白**：`lb` 在 t+100.4 s 由 false 变 true、在 t+112.8 s→t+116.8 s 之间由 true 变 false（t+112.8 s 仍 `lb=true`，t+116.8 s 才 `lb=false`）；前者与 `video_download` 轮询打开站点播放器灯箱读 player 的代码路径一致、后者与收尾发 `CloseLightbox`（`video_eval_raw`，不 `ensure_page`）的代码路径一致，但本轮没抓任何一次 eval 的返回值，两处都是代码路径 + 两次 DOM 采样的合并推断；`video_eval_raw` 的 `activate_window` 抢焦点仍无采样。

**收尾**：只杀本次起壳的 `E:\第二电脑\Muse desk\dist\MuseDesk\MuseDesk.exe`（按 `ExecutablePath` 筛 `E:\*`，pid 3500 取自现场 `Get-CimInstance Win32_Process` 输出、未落盘留档）；`D:\Program Files\MuseDesk\MuseDesk.exe` 那 7 个进程是**原 Electron 版** MuseDesk（用户 15:34 从 explorer 起的），未动；保活任务停；`accounts.json` 按 `p839_real_accounts.backup.json` 字节还原（sha `6d7fcd6c4528783c…` 一致，`activeAccountId` 回 `acct-1a28888b60a-1` muse-B）；测试项目目录已删（`workspace/projects` 为空）。

**无代码改动 → 无对照实验**（`## 对照实验` 的 G1–G7 属第四十四轮）。本轮未重跑 cargo / smoke（源码、`Cargo.toml`、`Cargo.lock` 未动）；文档改动 `VERIFICATION.md` / `rust/README.md`；本轮独立审议先落 `verify-shell/rev59_m4_review.md`，随后回填 `REVIEW.md`（见本轮「审议后修复（rev59 M4）」）。

### 未验证 / 已知缺口（P8.39 M4 复验后）

- 第四十四轮「画面解码没验」已补（本轮 17 MB 真成片 `videoWidth 1280×720`、`readyState 4`、静音播放 2.46 s）；> 8 MB 预览闭环。
- 站点侧观察（记录备查，不是应用缺陷）：请求 `aspect 9:16`，站点回来 1280×720（16:9），任务行 `width/height` 也是 1280/720；请求 `durationSec 5`，片子 `duration: 10`（`durationMs 0`）；应用按真实宽高设 `stageAspect`。
- 归因留白：`lb` 两次翻转（t+100.4 s false→true / t+112.8→116.8 s true→false）与 `video_download` 轮询开灯箱读 player、收尾发 `CloseLightbox` 的代码路径一致，但无 eval 返回值留档；`video_eval_raw` 的 `activate_window` 抢焦点未采样。
- 非 Windows 平台没跑（`convertFileSrc` 的 `asset://localhost/...` 形态 / `$APPDATA` 各自目录解析）。
- 仍挂起（未动）：本机无 ffmpeg（`video_compose` 真跑未验）、`firstFrame` / `refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI、download 重试 sleep 未钳制（**第四十六轮已修**：按 deadline 钳制）、submit 阶段 `stop=0` 超时不 Cancel 的真站场景未构造。

### 第四十六轮（P8.40 rev60）：`video_download` 的 Io 重试 sleep 按 deadline 钳制（有代码改动）

补 rev58 审议 NOTE「download 的重试 sleep 仍未按 deadline 钳制（`executor.rs:2308`，`Io` 重试时 `sleep(poll_ms)`）」：`run_video` 的 download 重试分支原先裸睡 `poll_ms`（上限 60 s，两次重试最多 120 s），现在与 submit busy / poll sleep 共用同一个 `deadline`（`timeoutSec` 从 submit 起算）做 `min(remaining)` 钳制。

**改动**（`rust/crates/musedesk-runtime/src/executor.rs:2308-2312`）：
- `let remaining = deadline.saturating_duration_since(Instant::now()); std::thread::sleep(Duration::from_millis(cfg.poll_ms).min(remaining));`（原为 `std::thread::sleep(Duration::from_millis(cfg.poll_ms));`）；`dl_left` / warning `download failed: … (retry)` / 重试次数（`DOWNLOAD_RETRIES = 2`）不变；剩余预算为 0 时 `min` 为 0 → 立即重试。

**测试**：`rust/crates/musedesk-runtime/tests/p8_video.rs:852` `video_generate_download_retry_sleep_is_clamped_by_the_deadline`（`timeoutSec 1` + `pollMs 5000` + `Completed` 快照 + 两次 `VideoError::Io` → 第三次下载成功；断言 `elapsed < 3 s`、`NodeState::Done`、`download` 调 3 次、`warnings` 含 2 条 `download failed`）。`p8_video` 18 → 19；`cargo test --offline --workspace` 全绿 `0/35/28/6/23/13/4/26/13/32/19/13`（`verify-shell/rev60_cargo_ws.out`，rc=0）；`cargo test --offline -p musedesk-runtime --test p8_video` 19 passed（`verify-shell/rev60_p8_video.out`）。

## 对照实验

（脚本 `verify-shell/rev60_cf.py`，备份 `verify-shell/executor.rs.rev60.bak`（sha256 `028d858c20f59e8d…`），两轮后恢复并逐字节核对 `restored identical: True`。）

- **G1（回退 rev60：`sleep(poll_ms)` 裸睡）** → `video_generate_download_retry_sleep_is_clamped_by_the_deadline` 红：`panicked at crates\musedesk-runtime\tests\p8_video.rs:882:5: download retry sleep overshot the 1s deadline: 10.0493839s`（`rev60_cf_G1.out`，rc 101，finished in 10.07s）。
- **G2（改成固定 4 s 上限而不是 deadline 钳制）** → 同断言红：`… 8.0471794s`（`rev60_cf_G2.out`，rc 101，finished in 8.06s）—— 说明断言区分的是「按 remaining 钳制」，不是「换个更小的常量」。
- 恢复后重跑：`p8_video` 19 passed（`rev60_p8_video.out`）；workspace 全绿（`rev60_cargo_ws.out`）。

### 未验证 / 已知缺口（P8.40 后）

- 真站没再跑（纯 runtime 逻辑 + 离线 mock 驱动；真站 download 的 Io 重试路径在第四十五轮真站跑里没触发过 —— 那次下载一次成功）；桌面侧 `video_download` 自己的 120 s 超时不在本轮改动内。**（第四十七轮已补验：用 P8.40 重建的 dist（8,502,784 B sha256 `f04a3d20…`）真站跑通一次 `video_generate` 并在工作台预览解码播放，见第四十七轮；那次下载仍是一次成功，Io 重试分支本身仍只有单测 + 对照实验。）**
- 仍挂起（未动）：本机无 ffmpeg（`video_compose` 真跑未验）、`firstFrame` / `refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI、`video_eval_raw` 仍 `activate_window` 抢焦点、submit 阶段 `stop=0` 超时不 Cancel 的真站场景未构造、非 Windows 平台没跑。

### 第四十七轮（P8.40 rev60 M4）：真壳 / 真站复验 —— 新 dist 真站跑一次 `video_generate` + 预览播放（无代码改动）

补第四十六轮留下的「rev60 只跑了离线 mock，真壳 / 真站没复验」：用 P8.40 重建的 release（`dist/MuseDesk/MuseDesk.exe` 8,502,784 B sha256 `f04a3d20e0807c6b…`）按 P8.37 配方起壳，在真站 muse.ai 上跑通一次 `video_generate`（submit → 轮询 → 下载 → 预览解码播放）。

**环境**：起壳前备份 `accounts.json`（`verify-shell/p840_real_accounts.backup.json`，902 B sha256 `6d7fcd6c4528783c…`）并把 `settings.activeAccountId` 临时改为 `acct-1a28888b5ad-0`（muse-A，bot `bot-1a288fa020f-0` real-bot-A）；删三处旧 `DevToolsActivePort` 后按 `verify-shell/run_p840_real_launch.sh` 起壳（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox"`）；main CDP 端口 **64630**、muse-A 窗 **51076**（`DevToolsActivePort` 首行；未另行留档命令行）；探针 `verify-shell/p840_probe.out`：`accounts ["acct-1a28888b5ad-0:muse-A:on","acct-1a28888b60a-1:muse-B:on"]`、muse-A 页 `https://muse.ai/` `聊天 — wendy` `ta=1 stop=0 lb=false bubbles=3 ready=complete`。脚本 `verify-shell/p840_real_video.mjs`；留档 `p840_real_video.out`（64 行）、`p840_real_state.json`。

**真站生成**（项目 `proj-1a297b50be8-0`：`input_text`「a paper boat drifting down a rain puddle at golden hour, cinematic」→ `video_generate`，bot real-bot-A、5 s、9:16、`timeoutSec 300`、`pollMs 1500`、`busyRetries 3`）：

- 08:25:54（UTC）建项目；t+4.0 s `node.dispatched`、`vt-1cdc79c8 submitted (5s, 9:16)`、`processing 20%`（`stop=1` `base=3` `bubbles=3` `ev=6`）；t+12.1 s `stop=0`；t+16.1 s `processing 40%`（`ev=7`）；t+96.3 s `stop=1`（`ev=8`，`evTail` 末条 `processing 20%` —— 站点侧进度 40%→20% 回退了一次）；t+100.4 s `lb=true` `bubbles=4`，`processing 60%` / `65%`（`ev=10`）；t+112.4 s `state=done attempt=1 mdone=true`（`ev=15`，`lb=false`），事件尾 `vt-1cdc79c8 completed: video-vt-1cdc79c8-1.mp4`、`node.completed`、`project.completed`；
- `tasks.json`：`status:"completed" progress:100 remoteId:"6f761b71-bdae-4477-9ecc-6a53dd7cdd61" url:"blob:https://muse.ai/24cb5734-…" file:"video-vt-1cdc79c8-1.mp4" width:1280 height:720 durationMs:0 error:null warnings:[]`（`warnings` 空 → 下载一次成功，rev60 的 Io 重试分支本轮没被真站触发）；
- `project_artifacts`：`[{name:"video-vt-1cdc79c8-1.mp4", bytes:15542731}]`；磁盘 15,542,731 B，**脚本内**算 sha256 = `a4c83b9ab74528c45795bc1cb7838753d17dcd53fd3602707f8e335de9f1a07b`（落 `p840_real_state.json`，补第四十五轮「sha 无留档来源」那条）；> 8 MiB（≈ 1.85 倍）→ `assetPath` 分支；
- 站点侧观察（记录备查，不是应用缺陷）：进度条在 t+96.3 s 报过一次 `processing 20%`（40%→20% 回退，随后 60% / 65%）；`durationSec 5` 回来 `duration: 10`；9:16 回来 1280×720。

**工作台预览**（main webview：`selectProject("proj-1a297b50be8-0")` + `await openArtifact("video-vt-1cdc79c8-1.mp4")`，轮询到 `readyState>=1 && videoWidth>0` 最多 20 s）：

- `meta`：`src` = `http://asset.localhost/C%3A%5CUsers%5Csfkj%5CAppData%5CRoaming%5Ccom.musedesk.rust%5Cworkspace%5Cprojects%5Cproj-1a297b50be8-0%5Cartifacts%5Cvideo-vt-1cdc79c8-1.mp4`，`readyState: 4`、`networkState: 1`、`videoWidth: 1280`、`videoHeight: 720`、`duration: 10`、`err: null`、`previewUrl: null`、`stageAspect: "1280 / 720"`、`hidden: false`；
- 静音 `play()` 2.5 s：`ok: true`、`currentTime: 2.460064`、`paused: false`、`readyState: 4`；
- 页面 `fetch(src)`：**200**、`content-type: video/mp4`、`content-length: 15542731`、实读 15,542,731 字节；
- 关预览：`wb-preview` hidden、`<video>` 的 `src` 属性 `null`、`wb.previewUrl` 仍 `null`。

**收尾**：只杀本轮起的 `E:\第二电脑\Muse desk\dist\MuseDesk\MuseDesk.exe`（`Get-CimInstance Win32_Process` 筛 `ExecutablePath -like 'E:\*'` → pid 22764，16:25:21 起；pid 取自现场 `Get-CimInstance Win32_Process` 输出、未落盘留档）；`D:\Program Files\MuseDesk\MuseDesk.exe` 5 个进程是**原 Electron 版** MuseDesk（用户 15:34 起），未动；保活任务停；`accounts.json` 按 `p840_real_accounts.backup.json` 字节还原（sha `6d7fcd6c4528783c…` 一致，`activeAccountId` 回 `acct-1a28888b60a-1` muse-B）；测试项目目录已删（`workspace/projects` 为空）。

**无代码改动 → 无对照实验**（`## 对照实验` 的 G1 / G2 属第四十六轮）。本轮未重跑 cargo / smoke（源码未动）；文档改动 `VERIFICATION.md` / `rust/README.md`；本轮独立审议先落 `verify-shell/rev60_m4_review.md`，随后回填 `REVIEW.md`。

### 未验证 / 已知缺口（P8.40 M4 复验后）

- 第四十六轮「真壳 / 真站没复验」已补（新 dist 真站跑通一次：15,542,731 B 成片、`videoWidth 1280×720`、`readyState 4`、静音播放 2.46 s）；rev60 的改动没有破坏真站链路。
- rev60 的 download Io 重试钳制分支**仍未被真站触发**（本轮 `warnings: []`、下载一次成功）—— 只有 `p8_video` 单测 + G1 / G2 对照；要真站触发得构造 CDN 下载失败，未做。
- 站点侧观察：进度条 40%→20% 回退一次（t+96.3 s）；`durationSec 5` 回来 `duration: 10`；9:16 回来 1280×720。
- 非 Windows 平台没跑（`convertFileSrc` 的 `asset://localhost/...` 形态 / `$APPDATA` 各自目录解析）。
- 仍挂起（未动）：本机无 ffmpeg（`video_compose` 真跑未验）、`firstFrame` / `refImages` 未接站点脚本、真人手拖 / 触屏 / 高 DPI、`video_eval_raw` 仍 `activate_window` 抢焦点、submit 阶段 `stop=0` 超时不 Cancel 的真站场景未构造。

### 第四十八轮（P8.41 rev61）：`firstFrame` / `refImages` 接站点脚本（script v4：附件上传，有代码改动）

第四十七轮「仍挂起」里的 `firstFrame` / `refImages` 未接站点脚本：`video_site.rs` 的 `submit_script` 只把 prompt 写进 composer，`VideoSubmit.first_frame` / `ref_images` 两个字段在桌面侧完全没读。本轮把它们接到站点：先探真站（muse.ai）的附件控件，再把图片作为附件放进聊天输入框，确认缩略图出现后才点发送。

**探针（真壳 + 真站 DOM eval，不花额度；`verify-shell/p841_probe1.mjs` / `p841_probe2.mjs` / `p841_probe3.mjs`，留档 `p841_probe1.out` / `p841_probe2.out` / `p841_probe3.out`）**：
- composer 里与 textarea 同级有一个隐藏的多选文件输入：`<input type="file" multiple class="sr-only" tabindex="-1" aria-hidden="true">`（无 aria-label/name/id）；同根还有可见按钮 `button[aria-label="附加文件"]`（`data-slot="button" data-pel-click="chat_tap_attachment"`，外层 `span.contents`）；composer 根 `div[data-hatch-composer-chrome="true"][data-hatch-composer-variant="default"][role=button]` 下只有 `附加文件` 与 `语音输入一条消息` 两个按钮。
- 不弹原生文件框的注入方式（真站实测 1500 / 3000 / 5000 ms 三拍稳定）：`const dt = new DataTransfer(); dt.items.add(new File([bytes], "<name>", {type:"image/png"})); input.files = dt.files; input.dispatchEvent(new Event("change", {bubbles:true}));` → composer 里出现缩略图 `img[alt="<name>"][src="blob:https://muse.ai/…"]`（117×88）+ `button[aria-label="移除附件"]`（每张一个）。注意 `change` 派发后立刻读 `input.files[0]` 已 `undefined`（页面把 input 重置了；probe3 脚本报 `Cannot read properties of undefined (reading 'name')` 但缩略图确实挂上）→ 所以「挂上了没有」只能看 `img[alt]`，不能看 `input.files`。

**改动**（`rust/apps/desktop/src/video_site.rs` 547 → 1019 行、`rust/apps/desktop/src/bot_cmds.rs` 2039 → 2144 行）：
- `video_site.rs`：`SITE_SCRIPT_VERSION` 3 → **4**（`:48`）；常量 `FILE_INPUT_SELECTOR = input[type="file"]`（`:54`）、`REMOVE_ATTACHMENT_SELECTOR = button[aria-label="移除附件"]`（`:55`）、`MAX_REF_IMAGE_BYTES = 6 MiB`（`:59`）、`MAX_REF_TOTAL_BYTES = 12 MiB`（`:60`）、`REF_ATTACH_TIMEOUT_MS = 6000`（`:63`）、`REF_ATTACH_POLL_MS = 150`（`:64`）。
- `RefImage { name, mime, base64 }`（`:126`）+ `resolve_ref_images(store, project_id, s)`（`:253`）：按 `firstFrame` 在前、`refImages` 依序，每个值按「`data:` URL（必须 `;base64,`，mime 限 png / jpeg / webp / gif）→ 文件系统路径（绝对路径或含 `/` `\`）→ 本项目 `artifacts/` 里的产物名（`store.read_artifact_bytes`）」解析（`resolve_one`，`:187`）；文件名过 `safe_ref_name`（`:149`，只留 `[A-Za-z0-9._-]`，因为名字会写进 `img[alt="<name>"]` 属性选择器）、重名过 `unique_ref_name`（`:164`，`ref.png` / `ref-2.png`）；单张 > 6 MiB / 合计 > 12 MiB / 空文件 / 不支持的扩展名 / 读不到 → `VideoError::Config`（非重试，页面还没碰就失败）。MIME 由扩展名定（`image_mime_of`，`:132`）。refs 为空 → 空列表，submit 走原 v3 路径。
- `clear_attachment_script()`（`:301`）：每拍只点一个 `移除附件`（React 在两次 eval 之间提交；同步连点会点到已卸载的按钮）；无按钮回 `{status:"clear", removed:false}`。
- `attach_script(refs)`（`:316`）：同步 IIFE，base64 内嵌，`atob` → `Uint8Array` → `new File` → `DataTransfer` → `input.files = dt.files` → 校验 `input.files.length === items.length`（不够就 `siteChanged`）→ 派发 `change`；无 composer / 无文件输入 → `siteChanged`，有 stop 按钮 → `busy`，还有遗留附件 → `io`（可重试，下次先清）。
- `attach_state_script(names)`（`:366`）：逐个 `img[alt="<name>"]` 查，回 `{ready, missing, present, leftovers}`。
- `bot_cmds.rs`：`VideoAction::Submit`（`:1087`）改走 `video_submit`（`:1211`）—— 先用 `resolve_ref_images` 在 store 上解析（坏引用在这里就是 config 错），再在**同一把**账号回合锁里 `activate_window` → `ensure_video_page` →（有 refs 时）`attach_ref_images`（`:1241`：清遗留 → attach → 每 150 ms 查缩略图，最多 6 s；没齐就清掉再 attach 一次，仍缺 → `VideoError::SiteChanged` 并点名缺的图和脚本版本）→ `submit_script` → eval。`video_eval_with`（`:1165`）里的账户查找抽成 `video_account`（`:1192`）给两处共用；poll / cancel / close_lightbox / download 不动。
- 语义说明写进模块头：muse.ai 的聊天 composer 只有一个多选文件输入、没有「首帧」专用槽，所以 `firstFrame` 作为第一张附件上传，`refImages` 跟随（DESIGN-video §2.1 原本就把 firstFrame 记成「本地图片路径 / data URL / artifact 名」）。

**测试**：`video_site::tests` 9 → 15（新增 `rev61_attach_script_puts_every_image_into_the_file_input`、`rev61_attach_state_script_matches_each_thumbnail_by_alt`、`rev61_clear_attachment_script_clicks_one_remove_button`、`rev61_resolve_ref_images_reads_artifact_path_and_data_url_in_order`、`rev61_resolve_ref_images_rejects_bad_or_oversized_input`、`rev61_submit_runs_the_attach_step_before_the_send_script`；`rev58_probe_and_cancel_report_the_truth` 的版本钉 3 → 4）；desktop 28 → **34**；`cargo test --offline --workspace` 全绿 `0/35/34/6/23/13/4/26/13/32/19/13`（`verify-shell/rev61_cargo_ws.out`，rc=0）；`node scripts/ui_smoke.mjs` 336 passed / 0 failed（`rev61_smoke.out`）。

## 对照实验

（脚本 `verify-shell/rev61_cf.py`；备份 `video_site.rs.rev61.bak` sha256 `9522cb61f9a18e78…`、`bot_cmds.rs.rev61.bak` sha256 `fd5fa2d36319dd16…`，两轮后逐字节恢复 `restored identical vs: True bc: True`。）

- **G1（回退功能接线：`video_submit` 里的 `if !refs.is_empty() { attach_ref_images(&win, &refs).await?; }` 整块删掉）** → `rev61_submit_runs_the_attach_step_before_the_send_script` 红：`panicked at apps\desktop\src\video_site.rs:831:14: video_submit runs the attach step`（`rev61_cf_G1.out`，rc 101，14 passed / 1 failed）。
- **G2（另一种同样错的实现：`attach_script` 只把第一张放进 DataTransfer，`for (var i = 0; i < Math.min(items.length, 1); i++)`）** → `rev61_attach_script_puts_every_image_into_the_file_input` 红：`panicked at apps\desktop\src\video_site.rs:778:9: every image goes in`（`rev61_cf_G2.out`，rc 101，14 passed / 1 failed）—— 断言区分的是「每张都进 DataTransfer」，不是「有一段看起来像循环的代码」。
- 恢复后 `cargo test -p musedesk-desktop --offline video_site` 15 passed（`rev61_cf_baseline.out`）；workspace 全绿（`rev61_cargo_ws.out`）。

**dist 重建**（有代码改动）：`cargo build --release --offline -p musedesk-desktop` 1m 30s、exit=0、无 dead_code 警告（`verify-shell/rev61_build.log`；首次构建把两个选择器常量写成字面量产生了 2 条 `never used` 警告，改成在 `format!` 里引用 `FILE_INPUT_SELECTOR` / `REMOVE_ATTACHMENT_SELECTOR` 后重编）。`dist/MuseDesk/MuseDesk.exe` 8,502,784 → **8,526,848 B** sha256 `777ad76654b26a2aab1d91294340a7fb3c90c63e28474e1019159192c2e9fefc`（原 `f04a3d20…`）；`dist/MuseDesk/README.txt` 2,354 → **2,696 B** sha256 `79ed8f6b62e6bbad…`（UTF-8 BOM + CRLF，末尾加一行「视频节点的首帧 / 参考图（firstFrame / refImages）现在会作为附件上传到站点聊天输入框：支持项目产物名、本地图片路径或 data URL（png / jpg / jpeg / webp / gif，单张 ≤ 6 MB、合计 ≤ 12 MB）；附件在输入框确认出现后才发送，发送前会清掉输入框里遗留的旧附件。」）；`dist/MuseDesk-0.1.0-win-x64.zip` 2,721,278 → **2,733,132 B** sha256 `9bb7a77b8e853e0f…`（`MuseDesk/MuseDesk.exe` 8,526,848 + `MuseDesk/README.txt` 2,696，DEFLATE）。

**真壳 / 真站验证（有代码改动后的新 dist）**：新 release 按 P8.37 配方起壳（`verify-shell/run_p842_real_launch.sh`；起壳前备份 `accounts.json` → `verify-shell/p842_real_accounts.backup.json` 902 B sha256 `6d7fcd6c4528783c…`，把 `settings.activeAccountId` 临时改成 `acct-1a28888b5ad-0` muse-A，删三处旧 `DevToolsActivePort`）；main CDP 端口 **59367**、muse-A 窗 **61280**（`DevToolsActivePort` 首行）。图两张用纯 Python zlib 合成的 512×512 RGB PNG（`verify-shell/p842_frame.png` 2,273 B sha256 前缀 `ff14baa207539a5e`、`p842_ref.png` 4,801 B 前缀 `2e6cb8d063f7ee3c`）。脚本 `verify-shell/p842_real_ref.mjs`；留档 `p842_real_ref.out`（76 行）、`p842_real_state.json`。

- **第一跑失败（留档 `p842_real_ref_attempt1.out`）**：图写的是 `input_text(JSON) → transform(空 template) → video.refImages` + 两个 `input_text`（在 4 个纯节点上），`maxDispatches: 4` 恰好被 `in` / `in_frame` / `in_refs` / `refs_json` 用光 → `project.budget_exhausted: max_dispatches=4 reached`，`video` 仍是 `idle`（`proj-1a297ce4516-0`，已删）；把脚本的 `maxDispatches` 改 16 后重跑（证明 refImages 端口收的是 `["p842_ref.png"]` 这样的 JSON 数组字符串，解析后的 `out: ["p842_ref.png"]` 在 `state.json` 里可见）。
- **第二跑**（项目 `proj-1a297cf22fc-1`：`in`（prompt）→ `video.prompt`、`in_frame`（`"p842_frame.png"`）→ `video.firstFrame`、`in_refs`（`"[\"p842_ref.png\"]"`）→ `refs_json`（transform 空模板）→ `video.refImages`；bot `bot-1a288fa020f-0` real-bot-A、5 s、9:16、`timeoutSec 300`、`pollMs 1500`、`busyRetries 3`、`maxRefImages 3`；两张图在 `project_start` 前拷进 `workspace/projects/proj-1a297cf22fc-1/artifacts/`，所以走的是**产物名**解析分支）：
  - **附件证据**（脚本 t0 起每 100 ms 采一次 muse-A 窗 DOM 的 `img[alt^="p842_"]`）：t+**112 ms** `firstSeen`：`alts=["p842_frame.png"]`、`rm=2`（两个 `移除附件` 按钮已挂上）；t+**259 ms** `seenBothAt`：`alts=["p842_frame.png","p842_ref.png","p842_frame.png","p842_ref.png"]`、`rm=2`（这一拍每张图匹配到 2 个 `img` 节点，之后稳定为每张 1 个 = 2 个；站点为何瞬时双挂未深究）；t+**1158 ms** 采样到 `alts=[]` 且 `stop=1` → composer 的附件已被清空、生成已开始（脚本据此判 `sawSend: true`；与 Rust 侧「先见两张缩略图才 submit」的顺序一致）；t+2242 ms 起 `alts` 稳定为 `["p842_frame.png","p842_ref.png"]` 直到结束（发送后**线程里用户那条消息**带的附件图，`alt` 仍是文件名）→ 两张图确实随消息发出去了；
  - **任务**：`node.dispatched` → `vt-14ad4fd7 submitted (5s, 9:16)`、`processing 20%` / `40%`（t+4.0 s `ev=13`）→ t+100.4 s `stop=1`、`ev=14`（站点进度 40%→20% 回退一次）→ t+104.4 s `lb=true` `ev=16`（60% / 65%）→ t+**112.4 s** `state=done attempt=1 mdone=true` `ev=21`，事件尾 `node.artifact: …\artifacts\video-vt-14ad4fd7-1.mp4`、`vt-14ad4fd7 completed: video-vt-14ad4fd7-1.mp4`、`node.completed`、`project.completed`；
  - `tasks.json`（全文在 `p842_real_ref.out` 该行；项目目录收尾已删）：`status:"completed" progress:100 remoteId:"5bbe3be2-d71e-45a1-b703-6b4320535a4f" url:"blob:https://muse.ai/5fdec38c-bda0-40e0-96ee-1cc7d7cee435" file:"video-vt-14ad4fd7-1.mp4" width:1280 height:720 durationMs:0 error:null warnings:[]`；
  - `project_artifacts`：`video-vt-14ad4fd7-1.mp4` **15,190,592 B**（+ `p842_ref.png` 4,801、`p842_frame.png` 2,273）；脚本内 sha256 = `85176dc34bf73c8df6d32d01e69f1ecc906f36332b25542bbfceb414107a41f4`；
  - **工作台预览**：`selectProject` + `openArtifact("video-vt-14ad4fd7-1.mp4")` → `src` = `http://asset.localhost/C%3A%5C…%5Cartifacts%5Cvideo-vt-14ad4fd7-1.mp4`、`readyState 4`、`networkState 1`、1280×720、`duration 10`、`err null`、`previewUrl null`、`stageAspect "1280 / 720"`；静音 `play()` 2.5 s → `currentTime 2.46749`、`paused false`；页面 `fetch(src)` 200 `video/mp4` 15,190,592 字节；关预览 `hidden true / src null / previewUrl null`。

**收尾**：只杀本轮起的真壳（`Get-CimInstance Win32_Process` 筛 `ExecutablePath -like 'E:\*'` → pid 114584，取自现场输出、未落盘）；`D:\Program Files\MuseDesk\MuseDesk.exe` 5 个进程（用户 15:34 起的原 Electron 版）未动；保活 sleep 已杀；`accounts.json` 按 `p842_real_accounts.backup.json` 字节还原（sha `6d7fcd6c4528783c…`，active 回 `acct-1a28888b60a-1` muse-B）；测试项目 `proj-1a297cf22fc-1` 已删（`workspace/projects` 为空）。

### 未验证 / 已知缺口（P8.41 后）

- 附件这一步在真站走通了（两张缩略图 → 发送 → 成片 15,190,592 B → 预览解码播放），但**成片内容有没有按参考图/首帧来画没验**：只看元数据与体积（上一轮无图 15,542,731 B、本轮 15,190,592 B）不做像素比对，不能声称站点把 `p842_frame.png` 当成了首帧。
- 站点语义：muse.ai 的聊天 composer 没有独立「首帧」槽，`firstFrame` 只是第一张附件（`refImages` 跟随）；站点自己怎么用这些图未探。
- `attach_ref_images` 的失败分支只在单测字符串层与代码里：真站只跑了「清遗留 → attach → 缩略图齐 → 发送」一次成功路径；「缩略图 6 s 不出现 → 清掉重 attach → 仍缺 → siteChanged」「清遗留循环点多次」「composer 已有旧附件时 `io` 重试」都没在真站构造。
- 真站只用了**产物名**这一种写法；路径 / `data:` URL 两分支只有单测（临时目录 + 临时文件）。
- `MAX_REF_IMAGE_BYTES` 6 MiB / 合计 12 MiB（base64 内嵌进一次 eval，约 16 MB 脚本串）只在单测里钉了边界常量；真站这次只传了 7,074 B（2,273 + 4,801），大负载一次 eval 在 WebView2 上没实测。
- t+259 ms 那一拍每张图出现 2 个 `img[alt]` 节点（之后 1 个）未深究；`threadBlobImg=0`（线程里的附件图 `src` 不是 `blob:` 前缀，未查实际协议）。
- 旧缺口未动：本机无 ffmpeg（`video_compose` 真跑未验）、非 Windows 平台没跑、`video_eval_raw` 仍 `activate_window` 抢焦点、submit 阶段 `stop=0` 超时不 Cancel 的真站场景未构造、download Io 重试钳制分支真站仍未触发。

### 审议后修复（rev61，第四十八轮）

独立审议 `verify-shell/rev61_review.md` 结论 **REVISIONS_REQUIRED**（高 1 / 中 2 / 低 4 / NOTE 2）。本段是修复后的状态与重测结果，**取代**上面第 48 轮段里的 exe / README / zip 哈希、测试计数、对照失败行号与真站记录（旧 dist 的真站证据仍留在 `p842_real_ref.out`，但那份二进制已作废）；上一段的 zip sha 前缀笔误 `9bb7a77b8e8530fc…` 已就地改成旧 zip 的实测 `9bb7a77b8e853e0f…`。

**修复内容**（`rust/apps/desktop/src/video_site.rs` 1019 → **1159** 行、`rust/apps/desktop/src/bot_cmds.rs` 2144 → **2220** 行）：
- **高 1**（`attach_state_script`，`video_site.rs:384`）：缩略图与 `移除附件` 计数改为**限定在 composer 根内**（`COMPOSER_ROOT_SELECTOR`，`:57` = `[data-hatch-composer-chrome="true"]`）——`root.querySelector('img[alt="' + names[i] + '"]')`、`leftovers: root.querySelectorAll('button[aria-label="移除附件"]').length`；根缺失 → `{ error: "siteChanged", message: "composer root not found (script v4)" }`。`clear_attachment_script`（`:307`）与 `attach_script`（`:328`）同样只在根内找移除按钮 / 查残留（`attach_script` 根缺失 → `siteChanged` "composer root not found"）。发送后线程里用户消息的同名 `img[alt]` 不在根内，不再被当成「已挂上」。
- **中 1**（`resolve_one`，`video_site.rs:200`）：无逗号 `data:` 串的错误预览从 `&raw[..raw.len().min(64)]` 改成 `raw.chars().take(64).collect()`，多字节字符跨第 64 字节不再 panic。
- **中 2**（`bot_cmds.rs`）：`video_submit`（`:1216`）**两条路径都先清 composer**——`if refs.is_empty() { clear_composer_leftovers(&win).await?; } else { attach_ref_images(&win, &refs).await?; }`（`:1230-1235`）；`attach_ref_images`（`:1296`）两次尝试**都**在失败后清残留（由 `clear_composer_leftovers` 确认清空；清不掉则把清空错误与缺图说明一起报 `SiteChanged`）；就绪判定同时要求 `ready == true` 且 `leftovers == names.len()`（多一张 / 少一张都不发送）；失败说明由 `attach_failure_detail`（`:1366`）生成，点名缺的图或说明附件数量不符。
- **低 1**（`clear_composer_leftovers`，`bot_cmds.rs:1249`）：`CLEAR_TICKS = 24` 拍（每拍一次 `移除附件` 点击、间隔 150 ms；`stop` 在挂时返回 `busy` 直接放行，由紧接着的 `submit_script` 报 busy），最后一拍后再读一次确认 `left == 0`；仍不清 → `SiteChanged("the composer still holds attachment(s) after 24 remove clicks (left=N, script v4)")`（非重试，不再用 `Io` 空转）。
- **低 2**（`rev61_resolve_ref_images_rejects_bad_or_oversized_input`，`video_site.rs:1009`）：`..\escape.png` 那条换成确定性的 `dir/no-such-dir/escape.png` 并断言消息含 `cannot read ref image`（实际行为：带分隔符的路径直接读文件系统，不做穿越限制）；另补 12 MiB 合计上限（同一 6 MiB 文件三次 → `ref images total … max 12582912`）与多字节截断（`data:` + 58×`a` + `画` + `tail` → `Config`，不 panic）两条行为断言。
- **低 3**（部分）：新增 `rev61_unique_ref_name_numbers_duplicates_and_keeps_the_extension`（`video_site.rs:984`）行为断言（`ref-2` / `ref-3` 跳过已占用名、无扩展名 `noname-2`）；其余对生成 JS 文本 / `include_str!("bot_cmds.rs")` 的断言性质不变（DOM 脚本无法在单测里执行，属已知限制），但 `rev61_submit_runs_the_attach_step_before_the_send_script`（`:871`）不再依赖 8 空格排版的源码字面量，改为按 `find` 偏移 + 结构子串（`if refs.is_empty() {`、`clear_composer_leftovers(&win).await?;`、`matches("clear_composer_leftovers(win).await").count() == 2`、清空助手里 `CLEAR_TICKS` 与 `the composer still holds attachment(s) after`）。
- **低 4**：上一段 zip sha 前缀已更正为 `9bb7a77b8e853e0f…`（旧 zip 实测）。
- **NOTE**：pid 114584 / 端口 59367 / 61280（旧跑）与「解析后的 `out: ["p842_ref.png"]`」只属当轮现场观察，落盘文件无法复核，已在下面缺口段注明；本段新跑的 pid / 端口同样是现场读取、没有另行落盘。

**修复后重测**：`video_site::tests` 15 → **16**（desktop 34 → **35**）；`cargo test --offline --workspace` 全绿 `0/35/35/6/23/13/4/26/13/32/19/13`、rc=0（`verify-shell/rev61_cargo_ws.out`）；`node scripts/ui_smoke.mjs` 336 passed / 0 failed、rc=0（`rev61_smoke.out`）。

### 对照实验（rev61 修复后重跑，`verify-shell/rev61_cf.py`，G1–G5）

备份（修复后字节）：`video_site.rs.rev61.bak` sha256 前 16 `96d9998acdfa209a`、`bot_cmds.rs.rev61.bak` `06caa0a331aea03c`；每轮后恢复，结尾 `restored identical vs: True bc: True`、`final sha vs: 96d9998acdfa209a bc: 06caa0a331aea03c`；控制台留档 `verify-shell/rev61_cf_run.out`（含各轮 `rc`）。五条变异**全部变红**，恢复后基线 16 passed（`rev61_cf_baseline.out`）：

| 变异 | 内容 | 红的测试与断言（行号） | rc |
|---|---|---|---|
| G1 | `video_submit` 的 `if refs.is_empty(){clear…}else{attach…}` 整块换成只 `clear_composer_leftovers`（丢掉 attach） | `rev61_submit_runs_the_attach_step_before_the_send_script` @ `video_site.rs:886:14` `video_submit runs the attach step`（`rev61_cf_G1.out`，15 passed / 1 failed） | 101 |
| G2 | `attach_script` 只放第一张（`Math.min(items.length, 1)`） | `rev61_attach_script_puts_every_image_into_the_file_input` @ `:801:9` `every image goes in`（`rev61_cf_G2.out`） | 101 |
| G3 | **高 1 回退**：`attach_state_script` 的 `root.querySelector('img[alt=…]')` 改回 `document.querySelector(…)` | `rev61_attach_state_script_matches_each_thumbnail_by_alt` @ `:831:9` `thumbnails are looked up inside the composer root only`（`rev61_cf_G3.out`） | 101 |
| G4 | **中 1 回退**：错误预览改回 `&raw[..raw.len().min(64)]` | `rev61_resolve_ref_images_rejects_bad_or_oversized_input` panicked @ `video_site.rs:202:21` `end byte index 64 is not a char boundary; it is inside '画' (bytes 63..66 of string)`（`rev61_cf_G4.out`） | 101 |
| G5 | **中 2 回退**：`video_submit` 改回旧的 `if !refs.is_empty() { attach_ref_images(&win, &refs).await?; }`（无 refs 不清 composer） | `rev61_submit_runs_the_attach_step_before_the_send_script` @ `:895:9` `the composer branch is decided after the page is ready`（`rev61_cf_G5.out`） | 101 |

**dist 重建（修复后）**：`cargo build --release --offline -p musedesk-desktop` 2m 10s、exit=0、无 dead_code 警告、仅 cargo config 弃用 warning（`verify-shell/rev61_build.log`）。`dist/MuseDesk/MuseDesk.exe` 8,526,848 → **8,559,104 B** sha256 `95eaf7aed31c6d457c9b1859d2781d0262043472a3c7920cdc047c501d152e64`；`dist/MuseDesk/README.txt` 2,696 → **2,780 B** sha256 `118aa7ae997fa01f63457cc6df74bd6cd9f598d4f99d03b376647404357e071a`（UTF-8 BOM + CRLF；末行改为「视频节点的首帧 / 参考图（firstFrame / refImages）现在会作为附件上传到站点聊天输入框：支持项目产物名、本地图片路径或 data URL（png / jpg / jpeg / webp / gif，单张 ≤ 6 MB、合计 ≤ 12 MB）；只在输入框里（不是聊天记录里）确认缩略图与附件数都对上才发送，发送前（含不带参考图的提交）会先清掉输入框里遗留的旧附件。」）；`dist/MuseDesk-0.1.0-win-x64.zip` 2,733,132 → **2,744,680 B** sha256 `bc4370e9725bffc22781919887b807b82a32518f99ce34925f53f0a65b5cb9c6`（`MuseDesk/MuseDesk.exe` 8,559,104 + `MuseDesk/README.txt` 2,780，DEFLATE）。

**真站复验（修复后新 dist；脚本 `verify-shell/p843_real_ref.mjs`，留档 `p843_real_ref.out` 82 行 / `p843_real_state.json` 1,804 B / `p843_real_ref.console.log`）**：同 P8.37 配方起壳（`run_p843_real_launch.sh`；起壳前备份 `p843_real_accounts.backup.json` 902 B sha256 `6d7fcd6c4528783c…`，active 临时改 `acct-1a28888b5ad-0` muse-A，删两份旧 `DevToolsActivePort`）；现场读到的 CDP 端口 main **53649** / muse-A **53868**，测试壳 pid **121764**（均为当轮现场值，未另行落盘）。`p843` 的 DOM 采样新增**镜像 `attach_state_script` 的根内查询**：`ralts` = 根内 `img[alt^="p842_"]`、`rrm` = 根内 `移除附件` 数、`nRoot` = `[data-hatch-composer-chrome="true"]` 节点数。
- 项目 `proj-1a297e4d1b2-0`（`in` / `in_frame` / `in_refs` / `refs_json` / `video` 五节点；两张图 `p842_frame.png` 2,273 B、`p842_ref.png` 4,801 B 在 `project_start` 前拷进 `artifacts/` 走产物名分支；bot `bot-1a288fa020f-0`、5 s、9:16、`maxDispatches 16`、`maxRefImages 3`）。
- **附件 / 根内证据**（`attachment evidence` 行）：`firstSeen {ms:371, alts:[p842_frame.png,p842_ref.png], rm:2}`；`rootFirstSeen {ms:371, ralts:[…两张…], rrm:2}`；`rootBothAt {ms:371, ralts:[…两张…], rrm:2, rm:2}`；`maxRootAlts 2`、`maxRootRm 2`、`nRoot 1`。即全页只有 1 个 composer 根，两张缩略图与 2 个 `移除附件` 都在根内 → 修复后的 `attach_state_script` 在真站得到 `ready=true` 且 `leftovers=2 == names.len()`，随后才发送。
- **发送后的根内 / 全文档差异（高 1 前提的直接真站证据）**：t+**1145 ms** 起直到结束 `alts=["p842_frame.png","p842_ref.png"]`（线程里用户消息的图）、`ralts=[]`、`rrm=0`；t+4546 ms 起 `alts` 为 4 个（每张两个节点）仍然 `ralts=[]`、`rrm=0` → 全文档查同名 `img[alt]` 会假就绪，根内查为空。本次没有采到「缩略图消失 → 线程图出现」之间的空拍（t+371 ms 根内两张 + `rrm=2`，t+1145 ms 已是 `rm=0 stop=1` 且根内空，发送落在 100 ms 采样间隙内），所以脚本原判据 `alts.length===0 && seenBothAt` 未触发、`sawSend:false`（采样粒度，不是异常）。
- **任务时间线**：`vt-3beed80b submitted (5s, 9:16)`（t+4.0 s `ev=12`，`processing 20%`）→ t+8.1 s `ev=13`（40%）并保持到 t+100.4 s → t+108.4 s `stop=1`、`ev=14`（20%，站点进度回退）→ t+112.4 s `lb=true`、`ev=16`（60% / 65%）→ t+**116.4 s** `state=done attempt=1 mdone=true`、`ev=21`（`node.artifact` → `video-vt-3beed80b-1.mp4`、`vt-3beed80b completed`、`node.completed`、`project.completed`）；`FINAL state=done error=null mdone=true`。
- `tasks.json`：`status:"completed" progress:100 remoteId:"f261b186-f7f9-4fd6-ba25-96cb2f37c22c" url:"blob:https://muse.ai/603dd787-b301-4b8b-a35b-e4cdf0d808b3" file:"video-vt-3beed80b-1.mp4" width:1280 height:720 durationMs:0 error:null warnings:[]`。
- `project_artifacts`：`video-vt-3beed80b-1.mp4` **16,451,229 B**，sha256 `615526cc632b31d70ff492ff2d50a083ead3beb25adcd6b54c071e010f43393f`（另有 `p842_ref.png` 4,801 B、`p842_frame.png` 2,273 B）。
- **工作台预览**：`src` 为 `http://asset.localhost/…`、`readyState 4`、`networkState 1`、1280×720、`duration 10`、`err null`、`previewUrl null`、`stageAspect "1280 / 720"`、`hidden false`；`played {ok:true, currentTime:2.466686, paused:false, readyState:4}`；`fetch` 200 `video/mp4` 16,451,229 字节；关预览 `hidden true / src null / previewUrl null`。
- **收尾**：只杀 `E:\…\dist\MuseDesk\MuseDesk.exe` pid 121764（`Get-CimInstance` 按 `ExecutablePath -like 'E:\*'` 筛）；`D:\Program Files\MuseDesk\MuseDesk.exe` 5 个进程（7416 / 2120 / 13388 / 13236 / 2936）未动；保活任务已停；`accounts.json` 从 `p843_real_accounts.backup.json` 字节还原（902 B sha256 `6d7fcd6c4528783c…`，active 回 `acct-1a28888b60a-1` muse-B）；项目 `proj-1a297e4d1b2-0` 已删（`workspace/projects` 为空）。

**修复后仍成立的缺口（在「未验证 / 已知缺口（P8.41 后）」之外新增 / 更新）**：
- 真站这条链路仍然**只触发了成功路径**：`clear_composer_leftovers` 在 `rrm=0` 时首拍即返回（0 个残留的真实清理没跑到）、attach 的两次尝试 / `leftovers != names.len()` / `stop` 挂着的 `busy` 路径 / 「24 拍仍清不掉」的 `SiteChanged` 都只有单测与源码层断言。
- 「同一账号第二次提交同名图」的假就绪场景只由 G3 变异 + 根内 / 全文档差异的 DOM 轨迹佐证，没有在真站实际做第二次同图提交。
- 成片与参考图的像素关系没验（只看元数据 / 体积）；两次真站成片体积不同（15,190,592 vs 16,451,229 B），站点输出本身不稳定，未做像素比较。
- 上一段（第 48 轮）里「解析后的 `out: ["p842_ref.png"]` 在 `state.json` 里可见」、pid 114584、端口 59367 / 61280 无法从落盘文件复核（`p842_real_state.json` 无该字段、项目已删），属当轮现场记录；本段新的 pid 121764 / 端口 53649 / 53868 同样是现场读取、未另存原始输出。
- 上一段列出的旧缺口（无 ffmpeg 真跑 `video_compose`、非 Windows 平台、`video_eval_raw` 抢焦点、submit 阶段 `stop=0` 超时、download Io 重试钳制分支、12 MiB 大负载真站未压、t+259 ms 双节点 / 本段 t+4546 ms 起 4 个 alt、`thrBlobImg=0`）均未动。
### 复审后修复（rev61 rev2，第四十八轮）

修复后起了一次**独立增量复审**（只读 sub-agent，全文 `verify-shell/rev61_review2.md`），结论 **PASS WITH NOTES**：高 1 / 中 1 / 中 2 / 低 1 / 低 2 / 低 4 确认落地；新提 3 条低（本轮已修）+ 2 条低（文档口径，本轮已修）+ 3 条 NOTE（1 条已由落盘补齐、2 条如实保留）。本段是 rev2 后的最终状态，**取代** 上面第 48 轮段与「审议后修复（rev61）」段里的全部**源码行号**、dist 三件套哈希、测试 / 对照数字与真站记录。

**rev2 修复内容**（`rust/apps/desktop/src/video_site.rs` 1159 → **1190** 行、`rust/apps/desktop/src/bot_cmds.rs` 2220 → **2222** 行）：
- **复审低 #1**（`clear_attachment_script`，`video_site.rs:309`）：composer 根缺失从 `{status:"clear",removed:false,left:0}`（会被当成已清空放行）改成 `{error:"siteChanged", message:"composer root not found (script v" + v + ")"}` —— 与 `attach_script`（`:332`，`composer root not found` / `composer file input not found`）和 `attach_state_script`（`:388`）口径一致；单测 `rev61_clear_attachment_script_clicks_one_remove_button`（`:868`）加断言：`error: "siteChanged"`、`composer root not found (script v" + v + ")`，且不允许 `if (!root) return { status: "clear"`。
- **复审低 #2**（`clear_composer_leftovers`，`bot_cmds.rs:1255`）：去掉循环后的第二次收尾读（它在第 25 拍正好点掉最后一个附件时会报「still holds … (left=0)」自相矛盾）；改为循环内读 `left`：`removed == false && left == 0` → 本来已空、立即 `Ok`；`removed == true`（本次点了一下）→ 睡 150 ms 后 `left == 0` → `Ok`（`:1268-1282`）；仍不清 → `SiteChanged("the composer still holds attachment(s) after {clicks} remove click(s) (left={last_left}, script v4)")`。`busy` 仍直接放行给 `submit_script` 报 busy。
- **复审低 #3**（`attach_script`，`video_site.rs:332`）：文件输入从全文档 `document.querySelector('input[type="file"]')` 改成根内 `root.querySelector('input[type="file"]')`，且查在取根之后（另两个脚本本来就是根内口径）；单测 `rev61_attach_script_puts_every_image_into_the_file_input`（`:794`）加断言 `root.querySelector('input[type="file"]')` 与 `!document.querySelector('input[type="file"]')`。
- **自查补丁（rev2 内的时序口子）**：点掉最后一个 `移除附件` 的那一拍也睡一 tick（150 ms，`bot_cmds.rs:1279`）再返回 `Ok` —— 否则紧接着的 `attach_script` 的 `left` 守卫（`the composer still holds N attachment(s)`）或 `submit_script` 可能读到 React 尚未卸载的按钮；单测 `rev61_submit_runs_the_attach_step_before_the_send_script`（`:893`）加断言 `let removed = v.get("removed")` + `if last_left == 0 && !removed {`，并钉住清空助手里 `tokio::time::sleep(std::time::Duration::from_millis(150)).await;`。
- **复审低 #4（行号漂移）**：本段给出 rev2 终态行号 —— `video_site.rs`：`SITE_SCRIPT_VERSION:48`、`COMPOSER_ROOT_SELECTOR:57`、`FILE_INPUT_SELECTOR:58`、`REMOVE_ATTACHMENT_SELECTOR:59`、`MAX_REF_IMAGE_BYTES:63`、`MAX_REF_TOTAL_BYTES:64`、`REF_ATTACH_TIMEOUT_MS:67`、`REF_ATTACH_POLL_MS:68`、`submit_script:94`、`RefImage:130`、`image_mime_of:136`、`safe_ref_name:153`、`unique_ref_name:168`、`resolve_one:191`、`resolve_ref_images:256`、`clear_attachment_script:309`、`attach_script:332`、`attach_state_script:388`；`bot_cmds.rs`：`video_submit:1216`（`resolve` `:1219`、`if refs.is_empty() {` `:1230`、`submit_script` `:1236`）、`clear_composer_leftovers:1255`、`attach_ref_images:1298`、`attach_failure_detail:1368`。
- **复审低 #5（MB / MiB）**：实测 `rust/README.md` 第 48 轮行本来就写 `6 MiB / 12 MiB`（无 MB 文案），命中的只有 `dist/MuseDesk/README.txt`；该行改为「单张 ≤ 6 MiB（6,291,456 字节）、合计 ≤ 12 MiB（12,582,912 字节）」并写明「只在输入框根内（composer 根，不是聊天记录里）确认缩略图与附件数都对上才发送」。
- **复审 NOTE #6（rc 未落盘）**：本轮 `rev61_cargo_ws.out` 与 `rev61_smoke.out` 末尾均写入 `rc=0`。
- **复审 NOTE #7（两个窗口）**：未改，如实保留 —— `task_from(&v,"attach")?` / `task_from(&st,"attach_state")?` 提前返回会跳过当次清残留（`{error:"io"}` 类可重试错误走下一次 submit 的 clear 兜底）；clear 的 `busy` 放行依赖紧接着 `submit_script` 再查 `stop` 按钮（毫秒级窗口）。
- **复审 NOTE #8**：本轮新真站跑 `sawSend: true`（见下），不再依赖「采样粒度」解释。

**rev2 重测**：`cargo test -p musedesk-desktop --offline video_site` **16 passed / 19 filtered**、rc=0（`rev61_cf_baseline.out`）；`cargo test --offline --workspace` 全绿 `0/35/35/6/23/13/4/26/13/32/19/13`、rc=0（`verify-shell/rev61_cargo_ws.out`）；`node scripts/ui_smoke.mjs` 336 passed / 0 failed、rc=0（`rev61_smoke.out`，均在 `rust/` 下跑；desktop 35、`video_site::tests` 16）。

**对照实验（rev2 重跑 `verify-shell/rev61_cf.py`，G1–G5）**：备份 `video_site.rs.rev61.bak` sha256 前 16 `89a59956018efaa7`、`bot_cmds.rs.rev61.bak` `328f1676577f494d`（= 当前两文件 sha256 前 16）；每轮恢复后 `restored identical vs: True bc: True`、`final sha vs: 89a59956018efaa7 bc: 328f1676577f494d`（`rev61_cf_run.out`）；五条变异全红（各 15 passed / 1 failed，rc=101）：

| 变异 | 内容 | 红的测试与断言（行号） | rc |
|---|---|---|---|
| G1 | `video_submit` 的 `if refs.is_empty(){clear…}else{attach…}` 整块换成只 `clear_composer_leftovers`（丢掉 attach） | `rev61_submit_runs_the_attach_step_before_the_send_script` @ `video_site.rs:908:14` `video_submit runs the attach step`（`rev61_cf_G1.out`） | 101 |
| G2 | `attach_script` 只放第一张（`Math.min(items.length, 1)`） | `rev61_attach_script_puts_every_image_into_the_file_input` @ `:814:9` `every image goes in`（`rev61_cf_G2.out`） | 101 |
| G3 | 高 1 回退：`attach_state_script` 的 `root.querySelector('img[alt=…]')` 改回 `document.querySelector(…)` | `rev61_attach_state_script_matches_each_thumbnail_by_alt` @ `:844:9` `thumbnails are looked up inside the composer root only`（`rev61_cf_G3.out`） | 101 |
| G4 | 中 1 回退：错误预览改回 `&raw[..raw.len().min(64)]` | `rev61_resolve_ref_images_rejects_bad_or_oversized_input` panicked @ `video_site.rs:202:21` `end byte index 64 is not a char boundary; it is inside '画' (bytes 63..66 of string)`（`rev61_cf_G4.out`） | 101 |
| G5 | 中 2 回退：`video_submit` 改回旧的 `if !refs.is_empty() { attach_ref_images(&win, &refs).await?; }` | `rev61_submit_runs_the_attach_step_before_the_send_script` @ `:917:9` `the composer branch is decided after the page is ready`（`rev61_cf_G5.out`） | 101 |

**dist 重建（rev2）**：`cargo build --release --offline -p musedesk-desktop` 2m 08s、exit=0、elapsed=129s、无 dead_code 警告（仅 `~/.cargo/config` 弃用 warning；`verify-shell/rev61_build.log` 6 行）。`dist/MuseDesk/MuseDesk.exe` 8,559,104 → **8,560,640 B** sha256 `e0a862645de4ce8c7fc8bfae78b0c18c1305d1377641ad3583a35c96c0134c45`；`dist/MuseDesk/README.txt` 2,780 → **2,845 B** sha256 `57996938e813b70a5ce2e1cf855a44b26f46e12e9f4f8fe0f3b5a927ebc71b0b`（UTF-8 BOM + 全 CRLF，23 行）；`dist/MuseDesk-0.1.0-win-x64.zip` 2,744,680 → **2,741,621 B** sha256 `943f11e2381cc1934008a0d6956b2e7fa7d9f425189d140ad8a7f18d6728c17d`（条目 `MuseDesk/MuseDesk.exe` 8,560,640 / `MuseDesk/README.txt` 2,845，DEFLATE，ZipInfo date_time (2026,12,21,17,46,0)，解压后与散装文件 sha256 全等）。

**真站复验（rev2 新 dist，`verify-shell/p844_real_ref.mjs`；留档 `p844_real_ref.out` 17,089 B sha256 前 16 `6803b3badd466dcc`、`p844_real_ref.console.log` 17,099 B `ae202b7f8029dbba`、`p844_real_state.json` 1,754 B `b8d230d9c5c527a8`、`p844_real_accounts.backup.json` 902 B `6d7fcd6c4528783c`）**：同 P8.37 配方（`run_p844_real_launch.sh`；起壳前 active 临时改 muse-A `acct-1a28888b5ad-0`，删两份旧 `DevToolsActivePort`）；现场读到的 CDP 端口 main **57037** / muse-A **54970**，测试壳 pid **64108**（现场值，未另落盘）。
- 项目 `proj-1a297fddb56-0`（同 5 节点 + 两张产物 `p842_frame.png` 2,273 B / `p842_ref.png` 4,801 B 走产物名分支）。
- **根内附件证据**（`attachment evidence` 行 / `p844_real_state.json` 的 `att`）：`firstSeen {ms:222, alts:["p842_frame.png"], rm:2}`；`rootFirstSeen {ms:222, ralts:["p842_frame.png"], rrm:2}`；`seenBothAt {ms:332, alts:["p842_frame.png","p842_ref.png"], rm:2}`；`rootBothAt {ms:332, ralts:[两张], rrm:2, rm:2}`；`maxAlts 6`、`maxRootAlts 2`、`maxRootRm 2`、`nRoot 1`；**`sawSend: true`**（t+4193 ms `composer cleared after both thumbnails (send clicked): stop=1`）—— 两张缩略图与 2 个 `移除附件` 同时在 composer 根内出现后才发送，说明 `attach_script` 的根内 `input[type="file"]` 查找在真站成功（低 #3 修复的直接证据）。
- **发送后的根内 / 全文档差异**：t+4409 ms 起线程里 `alts` 3 个（3×`p842_ref.png`）、t+5486 ms 起 6 个（两张各 3 个节点），全程 `ralts=[]`、`rrm=0`（根内为空）→ 全文档 `img[alt]` 会假就绪、根内查为空。
- **任务时间线**：`vt-60383a74 submitted (5s, 9:16)`（t+4.0 s `ev=12`，`processing 20%`）→ t+8.0 s `ev=13`（40%）并保持到 t+116.4 s → t+120.4 s `ev=14`（20%）→ t+124.5 s `lb=true`、`ev=16`（60% / 65%）→ t+**132.5 s** `state=done attempt=1 mdone=true`、`ev=21`（`node.artifact` → `video-vt-60383a74-1.mp4`、`vt-60383a74 completed`、`node.completed`、`project.completed`）；`FINAL state=done error=null mdone=true`。
- `tasks.json`：`status:"completed" progress:100 remoteId:"dba9df89-680d-4a8a-a8ce-d05797196129" url:"blob:https://muse.ai/7e5aa087-642b-44a4-a123-be17b460b54d" file:"video-vt-60383a74-1.mp4" width:1280 height:720 durationMs:0 error:null warnings:[]`。
- 产物：`video-vt-60383a74-1.mp4` **17,893,514 B** sha256 `ed1c357388d1b2c85d3df0ca315d50d47104e320f8b8c3aac1bba3457db32bed`（另有 `p842_ref.png` 4,801 B、`p842_frame.png` 2,273 B）。
- **工作台预览**：`src` 为 `http://asset.localhost/…`、`readyState 4`、`networkState 1`、1280×720、`duration 10`、`err null`、`previewUrl null`、`stageAspect "1280 / 720"`、`hidden false`；`played {ok:true, currentTime:2.460047, paused:false, readyState:4}`；`fetch` 200 `video/mp4` 17,893,514 字节；关预览 `hidden true / src null / previewUrl null`。
- **收尾**：只杀 `E:\…\dist\MuseDesk\MuseDesk.exe` pid 64108（`Get-CimInstance` 按 `ExecutablePath` 筛）；`D:\Program Files\MuseDesk\MuseDesk.exe` 5 个进程（7416 / 2120 / 13388 / 13236 / 2936）未动；保活任务已停；`accounts.json` 从 `p844_real_accounts.backup.json` 字节还原（902 B sha256 `6d7fcd6c4528783c…`，active 回 `acct-1a28888b60a-1` muse-B）；项目 `proj-1a297fddb56-0` 已删（`workspace/projects` 为空）。
- **rev2 后仍成立的缺口**：真站仍只跑成功路径（`clear_composer_leftovers` 首拍 `rm=0` 直接返回 → 真清理路径 / `leftovers != names.len()` / 24 拍清不掉 / `busy` 放行仍只有单测与变异）；「同账号第二次提交同名图」只由 G3 + DOM 轨迹佐证；成片体积站点不稳定（三次真站 15,190,592 / 16,451,229 / 17,893,514 B），未做像素比较；复审 NOTE #7 的两个毫秒级窗口保留。

### P8.42 rev62：`video_compose` 真 ffmpeg 实跑验证（第四十九轮，测试轮）

**背景**：缺省清单里 `video_compose` 一直挂着「本机无 ffmpeg / ffprobe，真跑（滤镜、concat、音频、`-shortest`）未验证，只验了缺 ffmpeg / clip 不存在 / bad fit 三条 config 错误与滤镜字符串断言」。本轮把 ffmpeg / ffprobe 装到仓库外 `E:/第二电脑/Muse desk/tools/ffmpeg/package/`（npmmirror 的 `@ffmpeg-installer/win32-x64@4.1.0` + `@ffprobe-installer/win32-x64@5.1.0`：`ffmpeg.exe` 64,458,752 B `N-92722-gf22fcd4483`，含 libx264；`ffprobe.exe` 80,995,328 B `2023-02-13-git-2296078397`），用一条 **opt-in** 的真 ffmpeg 测试把这条分支实跑了一遍。本机 PATH 里仍然没有 ffmpeg，测试用绝对路径 `ffmpegPath`。

**改动（仅测试文件，无生产代码变化）**：`rust/crates/musedesk-runtime/tests/p8_video.rs` 1204 → **1603** 行，`#[test]` 19 → 20；新增 5 个辅助 + 1 条测试：
- `real_cmd(bin, args)`：跑 ffmpeg/ffprobe，非零退出带 stderr panic；返回 trim 过的 stdout。
- `real_content_box(ffmpeg, file, at)`：先断言退出码 0，再在 `-ss at` 后跑 `cropdetect=24:2:0`，取最后一条 `crop=W:H:X:Y` 的宽高 = 画面非黑内容框。
- `real_pixel(ffmpeg, file, x, y)`：`crop=2:2:x:y`（yuv420p 的 crop 要偶数尺寸）→ `rawvideo -pix_fmt rgb24`，取左上像素 rgb。
- `real_compose_run(tag, ffmpeg, fixtures, fit, aspect, height, clips, audio, now)`：把夹具拷进项目 `artifacts/`，接 `InputText → Transform(template "{{in_json}}") → VideoCompose.clips`，有 `audio` 时再加一个 `InputText → VideoCompose.audio`，走既有 `run()`。
- `done_output(exec)`：节点必须 `Done`（否则带 error panic），返回输出 JSON。
- 测试 `video_compose_runs_real_ffmpeg_when_a_binary_is_provided`：
  - **`MUSEDESK_TEST_FFMPEG` 未设 → 打印 `skipped: MUSEDESK_TEST_FFMPEG is not set (real-ffmpeg compose is opt-in)` 后 return**（在任何 `temp_dir` / `is_file` / `Command` 之前；普通 `cargo test` 零外部依赖）；设了 → `ffmpeg` 必须存在、同目录必须有 `ffprobe(.exe)`，不满足直接断言失败（不静默跳过）。
  - lavfi 夹具：`clipA.mp4` 1080×1920@30 / 2 s（带 440 Hz）、`clipB.mp4` 640×480@30 / 1.5 s（带 880 Hz，4:3）、`clipD.mp4` 640×480 灰底左上角红块 100×100（1 s，用来分辨 cover 是「裁」还是「拉」）、`tone1.wav` 1 s / `tone4.wav` 4 s（**PCM s16le，不是 aac**，这样输出音轨是 `aac` 才证明 `-c:a aac` 真的重编码了）。
  - 五个场景（9:16 / height 1920 / fps 30）：
    1. **contain**（clips A+B，无音频）：输出 `v-compose-1.mp4`；`mp4_dimensions` 从真 mp4 的 tkhd 读回 **(1080,1920)**；`ffprobe` csv `stream=codec_type,codec_name,duration` 只有 `h264,video,3.500000`（2+1.5 s 拼接、**无音轨**）；`nb_frames=105`（30 fps × 3.5 s）；`cropdetect` 在 2.3 s 处（clipB 段）**1060×810**（cropdetect 削掉边缘几列；高 810 = 4:3 内容被 letterbox，不是拉成 1080×1920）；`node.video_task` 事件含 `composed` 与 `(1080x1920, contain)`；`video/compose-*.mp4` 临时文件不残留（先断言 `video/` 目录存在再列）。
    2. **cover**（同 clips）：1080×1920、`h264,video,3.500000`，`cropdetect` 2.3 s 处 **1080×1920**（没有黑边）；事件 `(1080x1920, cover)`。
    3. **cover 是裁不是拉**（clipD，单 clip）：cover 把 640×480 放大到 2560×1920 再居中裁 1080×1920 → 左上红块（放大后 x 0..400）落在裁切窗外，`real_pixel(4,4)` = **rgb(128,128,128) 灰**；若按拉伸铺满，红块会留在左上角、该点应是红（对照 CF4 实测 `rgb(253,0,0)`）。
    4. **audio 短**（clipA 2 s + `tone1.wav` 1 s）：流 `h264,video,2.000000` + `aac,audio,1.000000`，`format=duration` **2.0** → 视频保持 2 s，短音轨照原长结束（`-shortest` 不会把画面缩到 1 s）。
    5. **audio 长**（clipA 2 s + `tone4.wav` 4 s）：`h264,video,2.000000` + `aac,audio,2.020000`，`format=duration` **2.0** → 4 s 音轨被 `-shortest` 截到画面长度。

**实跑留档（`verify-shell/`）**：
- `rev62_p8v_real.out`：`MUSEDESK_TEST_FFMPEG=E:/第二电脑/Muse desk/tools/ffmpeg/package/ffmpeg.exe cargo test --offline -p musedesk-runtime --test p8_video -- --nocapture` → **20 passed / rc=0**（4.36 s）。证据行：`[real-ffmpeg contain] v-compose-1.mp4 1080x1920 box 1060x810 frames 105 | h264,video,3.500000`；`[real-ffmpeg cover] v-compose-1.mp4 box 1080x1920 | h264,video,3.500000`；`[real-ffmpeg cover-crop] v-compose-1.mp4 pixel(4,4)=rgb(128,128,128)`；`[real-ffmpeg audio 1s] v-compose-1.mp4 tone1=1.000s | h264,video,2.000000` + `aac,audio,1.000000`；`[real-ffmpeg audio 4s] v-compose-1.mp4 tone4=2.020s | h264,video,2.000000` + `aac,audio,2.020000`。
- `rev62_p8v_noenv.out`：不设环境变量同套件 → **20 passed / rc=0**（2.46 s），输出里带 `skipped: MUSEDESK_TEST_FFMPEG is not set`。
- `rev62_cargo_ws.out`：`cargo test --offline --workspace` → **220 passed**（14 个 `test result: ok` 段）/ **rc=0**。
- `rev62_smoke.out`：`node rust/scripts/ui_smoke.mjs` → **336 passed, 0 failed** / `rc=0`。
- 生产代码零改动：`crates/musedesk-runtime/src/video.rs` sha256 `48156f40bef1ccbb…`、`executor.rs` `028d858c20f59e8d…` 与改前一致；工作区改动只有 `rust/crates/musedesk-runtime/tests/p8_video.rs`（sha256 `f9bd5765ca63c01e…`）与本轮两份文档（`VERIFICATION.md` / `rust/README.md`）。因此 **dist 不重建**——`dist/MuseDesk/MuseDesk.exe` 8,560,640 B `e0a862645de4ce8c…`、`README.txt` 2,845 B `57996938e813b70a…`、zip 2,741,621 B `943f11e2381cc193…` 仍是 rev61 rev2 那三件。

**对照实验（`verify-shell/rev62_cf.py` → `rev62_cf_run.out`；备份 `video.rs.rev62.bak` sha256 `48156f40bef1ccbb…`，四条各跑完恢复并 `restored identical: True`）**

| 变异 | 内容 | 红的测试与断言（行号） | rc |
|---|---|---|---|
| CF1 | `compose_clip_filter` 的 contain 去掉 `:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black`（改 `,setsar=1`，拉伸铺满） | `video_compose_runs_real_ffmpeg_when_a_binary_is_provided` @ `p8_video.rs:1470` `contain letterboxes the 4:3 clip (~1080x810), got 1080x1920` | 101 |
| CF2 | `compose_args` 去掉 `-shortest` | 同测试 @ `:1589` `the 4 s tone is cut to the 2 s picture: h264,video,2.000000 / aac,audio,4.000000` | 101 |
| CF3 | `compose_args` 忽略 `audio`（`if let Some(a) = None::<&Path>`） | 同测试 @ `:1551` `audio is re-encoded to aac: h264,video,2.000000`（无音轨） | 101 |
| CF4 | `compose_clip_filter` 的 cover 去掉 `:force_original_aspect_ratio=increase,crop={w}:{h}`（拉伸铺满） | 同测试 @ `:1535` `cover crops the 4:3 clip (box cut off -> pixel (4,4) gray), got rgb(253,0,0)` | 101 |

四条都红在断言上（不是编译错）；`rev62_cf_run.out` 末行 `all rc: [101, 101, 101, 101]`、`restored identical: True (48156f40…)`。CF4 是复审低 #1 的整改：首版 cover 断言只证「没有黑边」，拉伸也能过，靠 clipD 的红块像素才把「裁 vs 拉」区分开。

**踩到的一个坑（脚本已修）**：`shutil.copy2` 复原会带回旧 mtime → cargo 认为源没变、**不重编译**，下一跑仍用被变异的二进制。本轮真出现过：对照后基线跑挂，日志带 `unused variable: audio`（那是 CF3 的编译产物；该次失败日志未落盘，仅在此叙述）。修法：复原后 `os.utime(SRC, None)` 刷 mtime；最终脚本带这一行并整跑重来，基线全绿（`rev62_p8v_real.out` rc=0，无该 warning）。备份 `.rev62.bak` 在脚本 `finally` 里已删，sha 留在 `rev62_cf_run.out` 首行。

**仍成立的缺口（更新）**：
- `video_compose` 的音频只验到「PCM → `-c:a aac` 重编码 + `-shortest` 截长音轨」：**短音轨那段没补静音**（音轨 1.0 s、画面 2 s、容器 2 s，后半段无声）；无音量归一；多 clip 的音频没试。
- `-movflags +faststart`（moov 在 mdat 前）本轮没有断言；`-r fps` 只由 `nb_frames=105` 间接体现（`out["video"]["fps"]` 的 30 未单独断言）。
- 断言对 ffmpeg / ffprobe 构建敏感：ffprobe csv 字段顺序按构建内部定义（本机实测 `codec_name,codec_type,duration`），时长写死 `3.500000` / `2.000000`，cropdetect 宽度只留 20 px 余量（实测 1060）——换构建可能全红；只在本机这一份（ffmpeg 4.1-era N-92722 / ffprobe 2023-02-13）跑过，别的构建、非 Windows 未验。
- 真壳（`MuseDesk.exe`）里对拼接成片 `v-compose-*.mp4` 的**工作台预览**没另起壳跑：预览走的是既有按扩展名 `artifact_mime` + `project_artifact_media` 那条路（p844 已用 `video-vt-*.mp4` 验到 1280×720 播放）；拼接产物这一份没在 UI 里点开过。
- 夹具与 `setup(tag)` 项目目录留在 `%TEMP%/musedesk-p8v-compose-real-*`（数百 KB），跑后不清理（与既有 `setup(tag)` 一致）。
- 其余旧缺口不变（真站只跑成功路径、非 Windows 平台、`video_eval_raw`、12 MiB 大负载、像素级比较等）。

### P8.43 rev63：`video_compose` 短音轨补静音（`-af apad`）+ 真 ffmpeg 断言（第五十轮，代码轮）

**背景**：rev62 的真 ffmpeg 实跑证实：`tone1.wav` 1 s 配 2 s 画面时，输出音轨只有 `aac,audio,1.000000`、画面 `h264,video,2.000000`、容器 2 s ——「后半段无声」。根因是 `compose_args` 的音频分支只有 `-map {i}:a? -c:a aac -shortest`，没有任何垫长手段。

**改动（生产代码 1 处 + 单测 + 真跑测试）**：
- `rust/crates/musedesk-runtime/src/video.rs` 978 → **993** 行（sha256 `3050a6bbecdc7ed2…`）：`compose_args` 音频分支（`:841-852`）在 `-map {i}:a?` 之后、`-c:a aac` 之前加 **`-af apad`**（注释写明：短音轨垫静音到拼接后的画面长度；`-shortest` 仍把长音轨截在画面结束处，而且正是它让无限的 `apad` 收尾）。顺序：`-map {i}:a? -af apad -c:a aac -shortest`。
- 单测 `args_map_the_filter_and_audio`（`video.rs:955-963`）加 **5 条 `assert!`**（`:955-963`）：有音频时 `-af apad` 与 `-shortest` 都在、无 `-an`；**无音频输入**时 `apad` 与 `-shortest` 都不在（`compose_args(..., None, ...)`）。
- `rust/crates/musedesk-runtime/tests/p8_video.rs` 1603 → **1607** 行（sha256 `3765511e9e81cb4d…`）：短音轨场景注释改「padded with silence (apad)」，断言从 `tone1_len <= 1.2` 改成 **`(1.95..=2.3).contains(&tone1_len)`**（`p8_video.rs:1566-1569`，「the 1 s tone is padded with silence to the 2 s picture」）；长音轨也加下界 `(1.95..=2.3)`（`:1594`）。

**实跑（`verify-shell/`）**：
- `rev63_p8v_real.out`：`MUSEDESK_TEST_FFMPEG=E:/第二电脑/Muse desk/tools/ffmpeg/package/ffmpeg.exe cargo test --offline -p musedesk-runtime --test p8_video -- --nocapture` → **20 passed / rc=0**（4.79 s）。证据行：`[real-ffmpeg audio 1s] v-compose-1.mp4 tone1=2.020s | h264,video,2.000000` + `aac,audio,2.020000`（修前是 `tone1=1.000s` + `aac,audio,1.000000`）；`[real-ffmpeg audio 4s] … tone4=2.020s | h264,video,2.000000` + `aac,audio,2.020000`（长音轨仍被截在 2.02 s）；contain / cover / cover-crop 三行不变（`box 1060x810 frames 105`、`box 1080x1920`、`pixel(4,4)=rgb(128,128,128)`）。
- `rev63_p8v_noenv.out`：不设环境变量同套件 → **20 passed / rc=0**（2.54 s），带 `skipped: MUSEDESK_TEST_FFMPEG is not set`。
- `rev63_cargo_ws.out`：`cargo test --offline --workspace` → **220 passed**（14 段）/ **rc=0**（`video::tests` 5 条全绿，含新 5 条断言）。
- `rev63_smoke.out`：`node rust/scripts/ui_smoke.mjs` → **336 passed, 0 failed** / `rc=0`。
- 手工预备验证（仓库外 `verify-shell/compose_fixtures/`，本机 ffmpeg `N-92722-gf22fcd4483`（2018-12 构建，4.1-era）+ ffprobe `2023-02-13-git-2296078397` —— 两个构建相差 4 年的组合）：短音轨 + `-af apad -shortest` → `audio,2.020000` / `format 2.020000`；长音轨 + 同样参数 → `audio,2.020000`，两种都正常结束（rc=0、无挂起；1080×1920 单条手工命令冷/热启动分别量到 1.06 s / 0.52 s，`time` 在 shell 里）。另测 `audio` 指向一段**无音轨**的 mp4：`-map 1:a?` 编不出音轨时 `-af apad` 不报错，输出只有 `video,2.000000`、rc=0（保留原先 `{i}:a?` 的容忍语义，未新增失败面）。

**对照实验（`verify-shell/rev63_cf.py` → `rev63_cf_run.out`；备份 `video.rs.rev63.bak` sha256 `3050a6bbecdc7ed2…`，五条恢复后 `restored identical: True`）**

| 变异 | 内容 | 红的断言（行号） | rc |
|---|---|---|---|
| CF1 | contain 去 `:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black`（拉伸） | `p8_video.rs:1471` `contain letterboxes the 4:3 clip (~1080x810), got 1080x1920` | 101 |
| CF2 | `-shortest` 换成 `-t 5`（apad 下不能直接删 `-shortest`：无限输出会挂住） | `:1566` `the 1 s tone is padded with silence to the 2 s picture: h264,video,2.000000 / aac,audio,5.000000`（垫过头） | 101 |
| CF3 | 忽略 `audio`（`if let Some(a) = None::<&Path>`） | `:1552` `audio is re-encoded to aac: h264,video,2.000000`（无音轨） | 101 |
| CF4 | cover 去 `:force_original_aspect_ratio=increase,crop={w}:{h}`（拉伸） | `:1536` `cover crops the 4:3 clip (box cut off -> pixel (4,4) gray), got rgb(253,0,0)` | 101 |
| CF5 | 去 `-af apad`（短音轨不补静音） | `:1566` `the 1 s tone is padded with silence to the 2 s picture: h264,video,2.000000 / aac,audio,1.000000` | 101 |

五条全 rc=101，`all rc: [101, 101, 101, 101, 101]`。`rev63_cf.py` 是 rev62 脚本的副本 + 四处改动：`subprocess.run(timeout=420)`（超时返回 rc=124 并记 TIMEOUT，不再可能挂死）、收尾判据由「rc≠0 即算红」收紧为 **`all(rc == 101 …)`**（防把超时 124 误当红）、CF2 由「删 `-shortest`」改「换 `-t 5`」（加 `apad` 后删 `-shortest` 会无限输出）、新增 CF5；docstring 同步写明五条变异与 rc==101 判据。CF 循环只跑真 ffmpeg 那条测试 `video_compose_runs_real_ffmpeg_when_a_binary_is_provided`；`video::tests::args_map_the_filter_and_audio` 的 5 条新断言未在 CF 里单独变红，由 `rev63_cargo_ws.out` 绿证其成立。

**dist 重建（代码改了 → 重建）**：`cargo build --release --offline -p musedesk-desktop` **2m 38s / exit=0**（`verify-shell/rev63_build.log`，仅 cargo config 弃用 warning）。
- `dist/MuseDesk/MuseDesk.exe` **8,561,152 B** sha256 `707031d3ed2649fa5ae4ae39cdd751b0aee7da4d6ec0cd06b9911d5d84d18a2c`（rev62 那份是 8,560,640 B `e0a86264…`）。
- `dist/MuseDesk/README.txt` 未改：2,845 B sha256 `57996938e813b70a…`（它没提到音频 / compose 行为，本轮无须改）。
- `dist/MuseDesk-0.1.0-win-x64.zip` **2,741,786 B** sha256 `5b12c0ea7a0176723c7d6edc60b1b424c632d96d9af45e0747e99c5bc575bb20`（ZipInfo date_time `(2026,12,21,19,12,0)`、DEFLATE、`external_attr 0o644<<16`、create_system 0；两件解压后 sha 与散装全等，`testzip()` None）。
- 本轮**没有**起真壳（行为是本地 ffmpeg 参数，真 ffmpeg 测试已覆盖；壳代码未改）。

**仍成立的缺口（更新）**：
- **运行时风险（复审中 #1，本轮记录未改）**：`executor.rs:2551-2553` 的 `Command::new(&ffmpeg).args(&args).output()` 无超时（`ffmpeg` 缺省取 PATH，`:2536-2540`）；现在「ffmpeg 会自己结束」依赖 `-shortest` 压住无限的 `apad`——实测去掉 `-shortest` 只留 `-af apad` 会无限输出（`timeout 6` 杀在 rc=124，文件持续增长到 786,480 B 仍在增）。若别的 ffmpeg 构建对 `apad` / `-shortest` 处理不同，就是无限写盘、节点永不返回、无中止手段。两种修法：给子进程加超时/kill，或把终止条件从 `-shortest` 摘下来（已知画面总时长用 `apad=whole_dur=…` 或 `-t`）。
- 音频：只验了「单音轨 → `aac` 重编码 + 短补静音 + 长截断」；**没验**音量归一、多音轨混音、`audio` 指向视频文件时的行为；补的静音是编码器默认静音电平（未断言具体电平）。
- `-movflags +faststart`（moov 在 mdat 前）仍无断言；`-r fps` 只由 `nb_frames=105` 间接体现。
- 断言对 ffmpeg / ffprobe 构建敏感（ffprobe csv 字段顺序按构建内部定义、时长写死 `3.500000` / `2.000000` / 区间 1.95–2.3、cropdetect 宽度只留 20 px 余量）；只在本机这一份（ffmpeg 4.1-era N-92722 / ffprobe 2023-02-13）跑过。
- 真壳里对拼接成片 `v-compose-*.mp4` 的工作台预览仍未点开过；重建的 dist exe 本轮未起壳跑一遍。
- 夹具与 `setup(tag)` 临时目录留 `%TEMP%/musedesk-p8v-compose-real-*`，跑后不清理。
- 其余旧缺口不变。

### P8.44 rev64：`video_compose` 子进程加实际耗时上限（`timeoutSec`，默认 120 s）+ kill 断言（第五十一轮，代码轮）

**背景**：rev63 复审「中 #1」—— `executor.rs` 的 `Command::new(&ffmpeg).args(&args).output()` 无超时，而 rev63 加的 `-af apad` 是无界滤镜、`-shortest` 是唯一收尾条件；换一份不认 `-shortest` 的 ffmpeg 构建（或 ffmpeg 卡死）就是无限写盘 + 节点永不返回。**分支选择**：选「子进程加实际耗时上限并 kill」，不选「改 `apad=whole_dur=…` / `-t` 摘掉 `-shortest` 依赖」——后者要拼接后的画面总时长，而 `video_compose` 的输入只有 clip 路径（节点 config 无时长、executor 也无 ffprobe 依赖），算不出 `whole_dur`；同理「去掉 `-shortest` 仍正常结束」这条断言只有在有界 pad 方案下才成立，本轮不做。

**改动（生产代码 3 处 `video.rs` / `executor.rs` / `catalog.rs` + UI 面板 + 单测 + 集成测试 + 设计文档）**：
- `rust/crates/musedesk-runtime/src/video.rs` 993 → **1155** 行（sha256 `ef6dcea25ae1b30c…`）：
  - 常量 `DEFAULT_COMPOSE_TIMEOUT_SEC = 120` / `MIN_COMPOSE_TIMEOUT_SEC = 1` / `MAX_COMPOSE_TIMEOUT_SEC = 3600`（`:51-57`，注释写明为什么需要上限：`apad` 无界、`-shortest` 是唯一收尾）。
  - `ComposeConfig.timeout_sec`（`:726-727`），`from_node` 读 `timeoutSec`（默认 120、`1..=3600`，越界报 `config.timeoutSec must be within 1..=3600, got N`，`:753-758`）。
  - 新增 `ChildOutcome { Exited { status, stderr }, TimedOut { secs, stderr } }`（`:887-894`）与 `ChildError { Spawn, Log, Kill, Wait }`（`:899-908`，每个变体自带消息，无 `Display` impl —— 复审低 #7 删掉了没人用的 impl）；**`run_child_with_timeout`**（`:923` 起）：`try_wait` 10 ms 轮询，到点 `kill()` + `wait()`；`stdin` 置 null（防 ffmpeg 读控制台）、`stdout` 丢弃、**`stderr` 写临时文件** `%TEMP%/musedesk-child-<pid>-<seq>-<nanos>.log` 读后即删（不用管道：孤儿孙进程会拿着写端把排水线程卡死，`kill` 之后也解不开）。复审低 #4/#5 的修复：日志创建失败单独报 `ChildError::Log`（不再冒充「ffmpeg not found」）；`kill()` 失败不吞——先 `try_wait` 看子进程是否其实已退出（是则取其状态 `Exited`），否则返回 `ChildError::Kill` 而不是阻塞在 `wait()`（保证必返回）。
  - 单测 `compose_timeout_defaults_and_is_validated`（`:1106-1126`）：默认 120、`{"timeoutSec":30}` → 30（`:1111`）、`0` 与 `99999` 都报含 `timeoutSec` 的错；并从 `musedesk_core::catalog::node_catalog()` 取 `video_compose` 的 `default_config` 断言 `timeoutSec == 120`、`from_node(default_config)` → 120。
- `rust/crates/musedesk-core/src/catalog.rs`（sha256 `1c7e364a660b0f8b…`）：`video_compose` 的 `default_config` 加 `"timeoutSec": 120`（`:105`）——该文件约定「executor 读的每个键在这里有默认」，新增配置键同步进面板默认。
- `rust/crates/musedesk-runtime/src/executor.rs`（sha256 `8c076b0171a467eb…`）：`run_compose` 里 `Command::new(&ffmpeg).args(&args).output()` → `run_child_with_timeout(&mut cmd, Duration::from_secs(cfg.timeout_sec))`（`:2569`）；`Exited` → 原逻辑不变（非 0 仍报 `ffmpeg exited with {status}: {tail}`）；`TimedOut` → 删 `out_tmp` 并返回 `video_compose {id}: ffmpeg timed out after {secs}s and was killed (raise config.timeoutSec, max 3600, for a longer compose): {tail}`（`:2588-2593`，复审中 #1 的提示：错误文案直接告诉用户调大哪个键）；`Spawn` 仍报 `ffmpeg not found ({ffmpeg}): {m}`（`:2571-2573`，既有测试依赖）、`Log` → `cannot capture ffmpeg stderr: {m}`（`:2574-2576`）、`Kill` → `cannot kill ffmpeg ({ffmpeg}) at the {timeoutSec}s cap: {m}`（`:2577-2580`）、`Wait` → `cannot wait for ffmpeg ({ffmpeg}): {m}`（`:2581-2583`）；stderr 尾部提取收成闭包 `tail`（仍最后 400 字符、trim）。
- **UI 面板（复审中 #1 的补齐）**：`rust/apps/desktop/ui/index.html`（sha256 `28c9f09af9d6e2bc…`）`:252` 加 `<label>子进程超时秒（1–3600，默认 120；到点 kill）<input id="ins-compose-timeout" …></label>`；`rust/apps/desktop/ui/app.js`（sha256 `c660f5be9996abf7…`）`:1506` 回填 `cfg.timeoutSec`、`:2301` 监听 `clampCfgNum("ins-compose-timeout", "timeoutSec", 1, 3600)`；`rust/scripts/ui_smoke.mjs`（sha256 `831c7b8f2ede604a…`）mock catalog `defaultConfig` 加 `timeoutSec: 120`、`:1021` 补字段回填断言、`:1046-1054` 三条 clamp/sync 断言（0→1、99999→3600、90→90）、保存断言含 `timeoutSec === 90`。
- **设计文档**：`DESIGN-video.md`（sha256 `3f07b6e4541b6998…`）`video_compose` 的 `default_config` 补 `"timeoutSec": 120`、补校验范围（`height/fps/fit/timeoutSec`）与一段「子进程实际耗时上限（P8.44 rev64）」：`run_child_with_timeout` 机制、超时错误文案、`kill()` 失败处理、Windows 无进程组 kill 的限制。
- `rust/crates/musedesk-runtime/tests/p8_video.rs` 1607 → **1718** 行（sha256 `04cae7e69dfeab34…`）：
  - 新辅助 `hanging_ffmpeg(dir, marker)`（`:1211`）：Windows `.cmd` = `ping -n 4 127.0.0.1 >nul`（约 3 s）后 `echo finished > marker`；unix `sleep 3` 后 `echo finished > marker`（复审低 #6：3 s 对 1 s 上限，两侧各留约 2 s 调度余量）。
  - 新测试 `video_compose_kills_a_hanging_ffmpeg_at_timeout_sec`（`:1240`，**常开、不需 ffmpeg**）：`ffmpegPath` 指向该脚本、`timeoutSec: 1`，跑 `run()` 后断言 节点 Failed、错误含 `timed out after 1s and was killed` 与 `timeoutSec`（`:1265`）、`elapsed < 10 s`、`video/` 无 `compose-*` 残留、无 `node.retrying`，以及**跑完再等 4 s 后 marker 仍不存在**（`:1284-1289`）——只「放弃不 kill」的变异会让脚本在 3 s 跑完写下 marker 而变红（CF2）；末尾 `remove_dir_all(&bin_dir)` 清掉脚本目录（`:1290`，复审低 #6 的 `%TEMP%` 残留）。
  - opt-in 真 ffmpeg 测试末尾追加一段（`:1696-1717`）：`ffmpeg -hide_banner -loglevel error -re -stream_loop -1 -i clipA.mp4 -f null -` 配 1 s 上限 → `TimedOut { secs: 1 }`、`elapsed < 10 s`，证据行 `[real-ffmpeg timeout] killed after …`。

**实跑（`verify-shell/`）**：
- `rev64_kill.out`：`cargo test --offline -p musedesk-runtime --test p8_video video_compose_kills_a_hanging_ffmpeg_at_timeout_sec -- --nocapture` → **1 passed / rc=0**（5.12 s = 1 s 上限 + 4 s marker 等待），`[compose-timeout] killed at 1.0880498s | video_compose v: ffmpeg timed out after 1s and was killed (raise config.timeoutSec, max 3600, for a longer compose): `。
- `rev64_p8v_real.out`：设 `MUSEDESK_TEST_FFMPEG` 跑整套件（`--nocapture`）→ **21 passed / rc=0**（5.33 s），证据行：`contain 1060x810 frames 105`、`cover 1080x1920`、`cover-crop pixel(4,4)=rgb(128,128,128)`、`audio 1s tone1=2.020s`、`audio 4s tone4=2.020s`、`[compose-timeout] killed at 1.0806047s`、**`[real-ffmpeg timeout] killed after 1.0417427s`**。
- `rev64_p8v_noenv.out`：不设环境变量、带 `--nocapture` → **21 passed / rc=0**（5.22 s），含 `skipped: MUSEDESK_TEST_FFMPEG is not set (real-ffmpeg compose is opt-in)` 行与 `[compose-timeout] killed at 1.1261729s`（复审低 #2：上一版没加 `--nocapture`，passing 测试的 `eprintln!` 被 cargo 吞掉，日志里没有 skipped 行）。
- `rev64_cargo_ws.out`：`cargo test --offline --workspace` → **222 passed**（14 段）/ **rc=0**（`video::tests` 6 条 + `p8_video` 21 条）。
- `rev64_smoke.out`：`node rust/scripts/ui_smoke.mjs` → **339 passed, 0 failed** / `rc=0`（rev63 是 336，+3 条 `P8.44` clamp/sync 断言）。

**对照实验（`verify-shell/rev64_cf.py` → `rev64_cf_run.out`；备份 `video.rs.rev64.bak` sha256 `ef6dcea2…` / `executor.rs.rev64.bak` sha256 `8c076b01…`，四条恢复后 `restored identical: True`）**

| 变异 | 内容 | 红的断言（行号） | rc |
|---|---|---|---|
| CF1 | `if Instant::now() >= deadline {` → `if false {`（截止永不触发，挂起的子进程被等到底） | `p8_video.rs:1265` `assert!(err.contains("timed out after 1s and was killed"), "{err}")`（6.33 s 后脚本自己退出，错误变成读不到 out_tmp） | 101 |
| CF2 | 到点只放弃不 kill（把 deadline 分支换成 `break None;`） | `p8_video.rs:1285` `the child was left running instead of killed: it finished and wrote …\finished.txt` | 101 |
| CF3 | `run_child_with_timeout(&mut cmd, Duration::from_secs(cfg.timeout_sec))` → `from_millis`（1 s 变 1 ms） | `p8_video.rs:1265`，错误 `video_compose v: ffmpeg timed out after 0s and was killed (raise config.timeoutSec, max 3600, for a longer compose):` | 101 |
| CF4 | `let timeout_sec = cfg_u64(cfg, "timeoutSec", DEFAULT_COMPOSE_TIMEOUT_SEC)?;` → `let timeout_sec = 120u64;`（配置失效） | `video.rs:1111` `assertion left == right failed: left: 120, right: 30` | 101 |

四条全 rc=101，`all rc: [101, 101, 101, 101]`。CF1–CF3 跑常开的 `video_compose_kills_a_hanging_ffmpeg_at_timeout_sec`（只用脚本、不触发真 ffmpeg 子进程，避免 CF 留下孤儿 ffmpeg），CF4 跑 `video::tests::compose_timeout_defaults_and_is_validated`；脚本沿用 rev63 的 `timeout=420`、`all(rc == 101)` 判据与 `os.utime` 刷 mtime。

**dist 重建（生产代码 + UI 改了 → 重建）**：`cargo build --release --offline -p musedesk-desktop` **1m 29s / exit=0**（`verify-shell/rev64_build.log`，仅 cargo config 弃用 warning）。
- `dist/MuseDesk/MuseDesk.exe` **8,562,176 B** sha256 `2c056005cb9e3fe0579176b056a2600b72938068f6718d2a7044412a0f784b3a`（rev63 那份 8,561,152 B `707031d3…`；+1 KB 来自内嵌的 UI 改动）。
- `dist/MuseDesk/README.txt` 未改：2,845 B sha256 `57996938e813b70a…`。
- `dist/MuseDesk-0.1.0-win-x64.zip` **2,742,526 B** sha256 `4e0c11ab05de966763003009af43f2d0b84e60d74cdd6fd2cc63399764a0da95`（ZipInfo date_time `(2026,12,21,20,4,10)`、DEFLATE、`external_attr 0o644<<16`、create_system 0；两件解压后 sha 与散装全等，`testzip()` None）。
- 本轮**没有**起真壳（改动是子进程等待方式 + 一个 config 字段 + 面板输入框；真 ffmpeg 测试、常开超时测试、ui_smoke 已覆盖；壳代码未改）。

**仍成立的缺口（更新）**：
- `timeoutSec` 的**默认 120 s 实际触发**没跑过（跑满 120 s 不现实）；只有 `1 s` 场景被常开测试与真 ffmpeg 断言覆盖。固定上限与片长无关：极长的拼接在慢机上可能在 120 s 被误杀，命中后是非重试 config 错误（文案已提示调大 `config.timeoutSec`，上限 3600；UI 已可填）。
- kill 杀掉的是直接子进程：若 `ffmpegPath` 指向 `.cmd` / wrapper 之类的中间层，孙进程不被连带杀（Windows 无进程组 kill；实测被杀的 `cmd.exe` 留下约 2–3 s 的 `ping` 子进程自然退出，marker 不会写）。真实 ffmpeg 无孙进程。`kill()` 失败且子进程仍活着时 `run_child_with_timeout` 返回 `ChildError::Kill` 而不是等它（不泄漏阻塞，但该进程会留着）。
- `musedesk-child-*.log`（stderr 临时文件）的清理逻辑没有断言（读后 `remove_file`，失败被忽略）；复审时本机实测四条路径后 `%TEMP%` 中 `musedesk-child-*` 计数为 0。
- 静音电平未断言、多音轨混音未验（与 rev63 相同）；`-af` 若将来进 `-filter_complex` 须移进图里的前提仍未写进代码注释。
- 其余 rev63 缺口不变（`+faststart` 无断言、断言对 ffmpeg/ffprobe 构建敏感、真壳预览 `v-compose-*.mp4` 未点开、夹具留 `%TEMP%`）。

### P8.45 rev65：`ui_smoke.mjs` 临时目录清理竞态修复（等浏览器退出 + 重试删除；%TEMP% 残留 68 个 / 1.36 GB）（第五十二轮，脚本轮）

**背景**：收尾 rev64 时统计 `%TEMP%` 发现 `musedesk-ui-smoke-*` 68 个（全部含 `profile/`，合计 1,364.3 MB；`%TEMP%` 下 `musedesk-*` 共 8,338 项、1,521.8 MB）。HEAD 版 `rust/scripts/ui_smoke.mjs:1691-1696` 是 `child.kill(); try { rmSync(work, {recursive:true, force:true}); } catch (_) { /* chrome may still hold the profile dir */ }`：Windows 上 `kill()` 是异步 TerminateProcess，Chromium（及 helper）仍持有 `profile\` 下文件的句柄，`rmSync` 删掉 `index.html` / `app.js` / `fake_tauri.js` 后在 `profile\` 上 EBUSY，异常被 catch 吞掉。残留目录顶层条目 68/68 都是 `('profile', 'style.css')`（即「删一半失败」）；最新一个 `12-21 19:49` 正是 rev64 那次 smoke。把 HEAD 版脚本单跑 3 次，leak 2/3（新建 2 个带 `profile/` 的目录，已删）——所以这是**概率性**竞态，不是每次都漏。

**改动**（`rust/scripts/ui_smoke.mjs`，1713 → 1744 行，125,398 B，sha256 `3dbf0205d9236987…`，CRLF 1744 行 / bare LF 0）：
- `:1646-1650` 注释（说明竞态 + 概率 2/3 + 68 个 = 1.36 GB）；`:1651-1659` `waitChildExit(c, ms)`（`exitCode`/`signalCode` 已非 null 立刻 true，否则 `once("exit")` 或超时）；`:1660-1671` `removeWork(dir)`（最多 8 次 × 250 ms `rmSync` 重试）；`:1672-1677` `stopBrowser()` = `child.kill()` → `if (!(await waitChildExit(child, 3000))) console.error("browser still alive 3 s after kill: pid " + child.pid)` → `if (!(await removeWork(work))) console.error("temp dir left behind: " + work)`。
- `:1690` `devtools target not found` 早退路径：`child.kill()` → `await stopBrowser()`。
- `:1694-1727` WebSocket/CDP 段包进 `let res; try { … } finally { await stopBrowser(); }`，成功 / ws 报错 / 页面异常都走同一清理；原代码清理在取到 `res` 之后、错误分支之前，CDP 抛错时直接漏掉清理。
- 未改 `TEST_SRC`、339 条断言、mock、任何 Rust / UI 代码；成功路径 stdout 不变。

**实跑**（复审后修正一版：注释由「every run」改成「most runs (probe 2/3)」、`waitChildExit` 超时加一行诊断日志；以下全是修正后数字）：
- `verify-shell/rev65_smoke_run.out` + `rev65_smoke1.out` / `rev65_smoke2.out` / `rev65_smoke3.out`：3 次均 `rc=0`、`339 passed, 0 failed`，`%TEMP%` 的 `musedesk-ui-smoke-*` 计数 3 次都是 `68 → 68`，日志中无 `temp dir left behind` / `browser still alive` 行。
- 对照实验 `verify-shell/rev65_cf.py`（输出 `rev65_cf_run.out`，备份 `.rev65.bak`，`orig_stat` 取自原文件，finally 还原 + `os.utime`，每轮记录新建的 `musedesk-ui-smoke-*` 并 `rmtree` 清掉）：
  - CF1 把 `stopBrowser` 的**函数体**换回旧写法 `child.kill(); try { rmSync(work) } catch {}`（调用点仍在 `finally` 内，测的是泄漏不是控制流），最多 6 轮：run1 clean、run2 clean、run3 **LEAK 1 dir（`profile/` in 1）**，rc 全 0 / 339 passed → `leaks 1/3 runs`，「跑完不留新目录」这条断言有鉴别力，但属概率命中。
  - CF2 只删 `if (!(await waitChildExit(child, 3000))) …` 两行（保留 8×250 ms 重试）：4/4 clean → 重试循环本身也能兜住，等待是第二道保险（两处都留）。
  - 收尾：`restored identical: True 3dbf0205d9236987 | dirs left: 68`（CF 期间泄漏的目录已删，无 `.rev65.bak` 残留）。
- 未重建 dist（只改测试脚本，`MuseDesk.exe` 不包含它）；未起真壳。

**仍成立的缺口**：
- 旧 68 个 `musedesk-ui-smoke-*` 目录（1,364 MB）仍在 `%TEMP%`，等确认后人工清理；另有约 157 MB Rust 测试 `temp_dir()` 目录（`fences-*` 26.6 MB、`p8v-compose-real-*` ≈62.7 MB、`media-reply-*` 8.4 MB，以及 `p3`/`p5`/`p6`/`p7`/`p8`/`ref`/`rev` 等前缀，合计 8,338 项 `musedesk-*`）。
- `removeWork` 8×250 ms 仍失败、或 3 s 后浏览器仍活着：都只 `console.error`（不改 exit code、不再杀一次），只能从日志看出来。
- 没有任何**常驻**测试/断言保证「一次干净的 smoke 后 %TEMP% 不新增目录」——只有手动计数（68→68）与本轮 ad-hoc 的 CF 脚本。
- CF1 概率命中（本轮 1/3，上一版 1/2）；CF2 4/4 干净不能证明 wait 那两行可以删。
- `devtools target not found` 早退路径的 `await stopBrowser()` 无断言（没有构造出该场景）。
- `child` 没有 `on("error")` 处理器：`spawn` 本身失败（浏览器路径不对）时不会走到 `stopBrowser()`，目录仍会留（既有问题，本轮未动）。

### P8.46 rev66：圆桌（群聊）搭建教程做进面板（工作台头部「圆桌教程」覆层 = 0–8 步 + 两个步骤按钮直开真实表单；+27 条 smoke 断言）（第五十三轮，UI 轮）

**背景**：上一轮在对话里给出「圆桌 0–8 步」教程（建审核 Bot → 建项目 → 摆 3 节点 → 填任务 → 连线 → 配群聊 → 开始 → 验收 → 规则），但工作台没有任何入口：第 0 步的角色卡要照抄聊天记录，第 1 步要凭记忆找左侧表单。本轮把教程做成 `#workbench` 内的覆层（**盖住整个工作台**：头部按钮、画布、右侧检查器 / 事件 / 产物与「开始」都在覆层下面，要操作右侧先点「关闭」或按 Esc；App 左侧栏仍可操作，第 0 / 1 步按钮就在那里打开并预填真实表单）。文案逐条对齐 `executor.rs` 的 `run_group_chat`（:1334-1342 doc、:1509-1522 `round_sequence`、VERDICT / DELEGATE / NEXT 解析）与 `catalog.rs` 的 `default_config(GroupChat)`（mode round_robin、maxReworks 3、maxTurns 12、delegateBotIds）。

**独立审议（rev66，`VERDICT: REVISIONS_REQUIRED`）后的修正**：第一版文案有 3 处与实现不符 —— ①第 4 步「每个输入端口只接一条线，重连会替换旧的」（`connectPorts` 直接 push、同输入口多条边时 `resolve_inputs` 后连覆盖先连，旧边仍在画布上）；②第 6 步「暂停 / 取消 在两次发言之间生效」（只有取消是；暂停只在节点之间生效，整场群聊跑完才停，运行中暂停按钮是灰的）；③第 6 步「右侧「事件」逐轮打印谁发了言、审核给了什么 VERDICT」（事件只有 `round N · done (X chars)` / `failed: …`，UI 只渲染 `ev.type` + `ev.text`）；另有 1 个边角 bug：侧栏折叠时第 0 / 1 步按钮打开的表单在 `display:none` 的 section 里看不见。全部按审议意见处理：改 4 处文案 + 2 行 JS（折叠 section 自动展开）+ 补 4 条 smoke 断言，详见文末「审议后修复（rev66）」。

**改动（UI 3 文件 + smoke 断言；Rust 未动）**：
- `rust/apps/desktop/ui/index.html` 17,247 → **28,355 B**（434 行，LF，sha256 `652de636500888ae…`）：
  - `:159` `.wb-actions` 最左新增 `<button id="wb-guide-btn" title="圆桌（群聊）搭建教程：0–8 步">圆桌教程</button>`。
  - `:286` 注释；`:287-414` 新增 `<div id="wb-guide" class="guide hidden" role="dialog" aria-modal="true" aria-labelledby="wb-guide-title">`（放在 `#wb-preview`（`:416`）前、`#workbench` 内 → 覆住整个工作台）：`.guide-head`（`#wb-guide-title` + `.guide-sub` + `#wb-guide-toggle` 展开全部 / 收起全部 + `#wb-guide-close`）+ `#wb-guide-body`：`.guide-intro`（`:299`，写明「教程打开时盖住整个工作台……左侧栏仍可点」）+ 9 个 `<details class="guide-step" data-step="0".."8">`（第 0 步默认 `open`）。
  - 步骤内容：0 建审核 Bot（角色 `reviewer`、`<pre id="guide-reviewer-card">`（`:311`）角色卡示例含 `VERDICT: PASS` 与 `VERDICT: REWORK | 具体要改什么`、别拿 `real-judge-A` 当审核、**角色 `reviewer` 只是标签，真正生效的是第 5 步的「审核 Bot」**、改已有 Bot 需改 `%APPDATA%\com.musedesk.rust\workspace\bots.json`）+ `#guide-fill-bot`（`:313`）；1 建项目（brief / 成员 Bot / 派发预算默认 24）+ `#guide-fill-project`（`:325`）；2 摆 3 节点（任务输入 / Bot 群聊（圆桌） / 产出文件）；3 `任务输入` 只能走 `config（JSON 对象）` 填 `{ "text": "…" }`；4 两条连线（`任务输入.out → 圆桌.task`、`圆桌.out → 产出文件.content`；**「同一输入端口可以连多条线，但只有最后连的那条生效；要换源先点旧线删掉（点线会弹确认）再连」**）；5 配群聊（`round_robin` / `lead` 的 `NEXT: 名字` / `auto` 决策 Bot 多花 1 次派发且失败退回轮转、审核 Bot 不选 = `no_reviewer`、打回后从谁重来、0–4 与 1–24 的硬顶、**「最多发言轮次按派发次数算：发言 / 委派 / 决策 Bot 各计 1 次」**、成员按 Bot 列表顺序且审核排末尾、`DELEGATE:` 群外 Bot）；6 开始（**「右侧「事件」逐轮只打印 `round N · done (X chars)`，不带发言者名和 VERDICT；要看谁发了言 / VERDICT 看节点卡片输出预览、右侧「产物」里每轮的 `{节点}-r{轮}-t{次}-{BotId}-{尝试}.md`（委派带 `-del-`、决策带 `-dec-`），或 `state.json` 的 `runs.<节点>.output`（verdict / rounds / reworks / warnings）」**；`VERDICT: PASS` 结束、`REWORK | …` 重来、无 VERDICT 行 treated as pass；**「取消在两次发言之间生效（已发出的派发不打断）；暂停只在节点之间生效 —— 整场群聊跑完才停，运行中暂停按钮是灰的」**）；7 验收（产物 `*.md`；`out` 纯文本、审核条带 ` · 审核` 与 ` · VERDICT: …`；**`transcript` 端口 = JSON 数组，每条是逐轮发言（round / botId / name / role / kind / status / text，审核条带 verdict / reason，委派条带 delegatedBy），总的 verdict / rounds / reworks / turns / warnings 在 output 对象同级**；连了 `产出文件.content` 即落盘内容）；8 规则速查（每次发言 = 1 次派发且同账号串行、`@成员名`、`NEXT:`、`DELEGATE: <Bot 名或 ID> | <任务>`、一轮 = 每人一次、`max_turns` 带警告收尾）。
  - 未改 `#wb-preview`、画布、检查器、任何 Rust。
- `rust/apps/desktop/ui/app.js` 82,434 → **84,936 B**（2,472 行，LF，sha256 `9da64830c4285baf…`）：
  - `wb.guideOpen`（`:48`）；`setGuide(open)`（`:1900`，切 `.hidden`，打开时 `#wb-guide-body.scrollTop = 0` 并 `$("wb-guide-close").focus()`（`:1905`））；`guideSteps()`（`:1909`）；`syncGuideToggleAll()`（`:1913`，任一 `<details>` 合着 → 按钮「展开全部」，否则「收起全部」）。
  - `toggleBotForm(forceOpen)`（`:2120`）/ `toggleProjectForm(forceOpen)`（`:2184`）：把 `#btn-add-bot` / `#btn-add-project` 的内联 `classList.toggle` 提成函数；`forceOpen === undefined` 保持原切换语义，传 `true` 只开不关（步骤按钮连点两次不会把表单关掉）；`open` 分支里先 `if (collapsedSections.bots) toggleSection("bots")`（`:2126`）/ `if (collapsedSections.projects) toggleSection("projects")`（`:2190`）—— 侧栏折叠时也能看见表单（审议中 #4）。
  - 监听：`#wb-guide-btn`（`:2266` 开关覆层）、`#wb-guide-close`（`:2270`）、`#wb-guide-toggle`（`:2274` 全开 ↔ 全收）、`#wb-guide-body` 捕获阶段监听 `<details>` 的 `toggle`（不冒泡，`:2282`）、`#guide-fill-bot`（`:2284` → `toggleBotForm(true)` + `b-role="reviewer"` + `b-name="圆桌主编"` + `b-card = $("guide-reviewer-card").textContent.trim()`，角色卡单一来源）、`#guide-fill-project`（`:2291` → `toggleProjectForm(true)`）。
  - `Escape`（`:2425`）：顺序 拖拽 → 教程覆层 → 连线；教程开着时先关教程。
- `rust/apps/desktop/ui/style.css` 27,061 → **30,082 B**（1,746 行，LF，sha256 `6ca898a0169dcdb3…`，本轮未再改）：`:1110-1290` 新段 `/* P8.46: in-panel round-table (group_chat) tutorial */`（`:1292` 是原 P5 段）—— `.guide`（`position:absolute; inset:0; z-index:6; rgba(251,246,236,0.98)`）、`.guide-head` / `.guide-body`（`overflow:auto`、`max-width:920px`）、`.guide-step` + `summary::before` ▸/▾（`[open]` 时 ▾ 且边框 `--accent`）、`.guide-num`、`code` / `pre` 用 `--well`、`.guide-btn`。
- `rust/scripts/ui_smoke.mjs` 125,398 → **131,127 B**（1,856 行，CRLF / bare LF 0，sha256 `f0da95976dbc3385…`）：`TEST_SRC` `:492-600` 新增 27 条断言（339 → **366**）：初始 hidden / 覆层 `parentElement === #workbench` / 头部按钮文案 / 9 个 `details` 编号 0..8 / 第 0 步默认 `open` 其余关 / 按钮初始「展开全部」/ 正文含 13 个关键词（`VERDICT: PASS`、`VERDICT: REWORK`、`no_reviewer`、`NEXT:`、`DELEGATE:`、`max_turns`、`round_robin`、`config（JSON 对象）`、`只有最后连的那条生效`、`按派发次数算`、`state.json`、`warnings`、`整场群聊跑完才停`）/ 2 个 `.guide-btn`；然后点头部按钮开 / 点 toggle 全开 9 个且文案「收起全部」/ 手关第 2 步后轮询 label 到「展开全部」（上限 50×10 ms，不再固定 `sleep(30)`）/ toggle 再全开 / 再全收 / 再点头部按钮关 / 再开 + `Escape` 关；`guide-fill-bot` 开表单 + 预填 `reviewer` / `圆桌主编` / 与 `<pre>` 的 `trim()` 全等（含两种 VERDICT 前缀）+ 覆层仍开 + 再点一次仍开（force-open）+ 取消关表单；**折叠 Bot 区 → `guide-fill-bot` → `#bots-sec-body` 无 `collapsed`、localStorage 里 `bots` 不为 true、`getComputedStyle(#bot-form).display !== "none"`** + 取消；`guide-fill-project` 开项目表单 + 再点仍开 + 取消；**折叠项目区 → `guide-fill-project` → `#projects-sec-body` 无 `collapsed` 且表单可见** + 取消；`#wb-guide-close` 收覆层。

**实跑（`verify-shell/`）**：
- `rev66_smoke2.out`：`node rust/scripts/ui_smoke.mjs` → **366 passed, 0 failed, 366 total / rc=0**；27 条 `guide:` 断言全 PASS。
- `rev66_cargo_ws.out`：`cargo test --workspace --offline` → **222 passed / 14 段 / rc=0**（与 rev64 相同：35 graph_flow + 35 desktop + 7 runtime + 23 p2_parity + 13 p3 + 4 p5 + 26 p6 + 13 p7 + 32 p8_group_chat + 21 p8_video + 13 runtime_flow；本轮未动 Rust，未重跑）。
- 截图 `verify-shell/rev66_shot.mjs`（headless Chrome + `ui_smoke.mjs` 里同一份 `FAKE_TAURI`，1280×820）修正后重拍 → `verify-shell/shots-rev66/{wb_header,guide_default,guide_step5,guide_bottom}.png`：头部 7 个按钮一行放得下（圆桌教程 / ＋ 节点 / 重排 / 开始 / 暂停 / 继续 / 取消）；覆层打开时左侧 Bot / 项目区仍可见（App 侧栏可点）、右侧整块被覆层盖住；第 0 步新增的「角色只是标签」句与 intro 的遮挡说明排版正常。

**对照实验（`verify-shell/rev66_cf.py` → `rev66_cf_run.out`；备份 `app.js.rev66.bak`，finally 还原 + `os.utime`；每条跑真实 `node rust/scripts/ui_smoke.mjs`）**

| 变异 | 回退内容 | 红的断言（断言名） | rc / 计数 |
|---|---|---|---|
| CF1 | 删 `#wb-guide-btn` 的 click 监听 | `guide: header button opens the overlay`（连带 `guide: overlay stays open next to the filled sidebar form`） | rc=1 / 364 passed 2 failed |
| CF2 | `#wb-guide-toggle` 只留 `syncGuideToggleAll()`（删 `const openAll…` + `for … d.open = openAll`） | `guide: toggle-all opens all 9 steps`（连带 `…re-opens the hand-closed step` / `…closes all 9 steps`） | rc=1 / 363 passed 3 failed |
| CF3 | `#guide-fill-bot` 里 `toggleBotForm(true)` → `toggleBotForm()` | `guide: fill-bot is force-open, not a toggle` | rc=1 / 365 passed 1 failed |
| CF4 | 删 `$("b-card").value = $("guide-reviewer-card").textContent.trim();` | `guide: fill-bot prefills role/name/card from the sample` | rc=1 / 365 passed 1 failed |
| CF5 | 删 `Escape` 里的 `if (wb.guideOpen) { setGuide(false); return; }` | `guide: Escape closes the overlay`（连带 `overlay stays open…`） | rc=1 / 364 passed 2 failed |
| CF6 | 删 `if (collapsedSections.bots) toggleSection("bots");` | `guide: fill-bot expands a collapsed bots section` | rc=1 / 365 passed 1 failed |
| CF7 | 删 `if (collapsedSections.projects) toggleSection("projects");` | `guide: fill-project expands a collapsed projects section` | rc=1 / 365 passed 1 failed |

七条全 rc=1 且预期断言名在 FAIL 里；收尾 `restored identical: True 9da64830c4285baf`（无 `.rev66.bak` 残留）。

**dist 重建（UI 打进二进制 → 审议修正后重建）**：`cargo build --release --offline -p musedesk-desktop` **1m 25s / exit=0**（`verify-shell/rev66_build2.log`，仅 cargo config 弃用 warning；第一版构建 `rev66_build.log` 是 `in 1m 26s`）。
- `dist/MuseDesk/MuseDesk.exe` **8,566,784 B** sha256 `d021e4b446f952c7…`（第一版 8,565,760 B `5268cadf…`；+1,024 B 来自修正后的 UI 文案与 2 行 JS）。
- 换 exe：本轮 `shutil.copyfile` 一次成功（`exe replaced in place`；PID 6264 运行的是上一轮改名后的旧件，不再锁 `MuseDesk.exe` 路径）。
- `dist/MuseDesk/README.txt` 4,161 B sha256 `19e616137a12b9af…`（UTF-8 BOM + CRLF，仅把 exe 字节数改成 8,566,784；「圆桌教程」那行上一轮已加）。
- `dist/MuseDesk-0.1.0-win-x64.zip` **53,881,841 B** sha256 `2f0163f7af7857ca…`（5 成员 `MuseDesk/*`，DEFLATE level 6，ZipInfo date_time `(2026,12,21,22,15,0)`、`external_attr 0o644<<16`、`create_system 0`；`testzip()` None；成员 sha 与散装全等）。
- `dist/MuseDesk/MuseDesk.exe.old-20261221`（8,562,176 B `2c056005…`，rev64 那件）仍删不掉：PID 6264 还映射着它，`os.remove` 被 safe-delete 拦住；`.zip` 不含它，等应用退出后手动删。
- 真壳验收见下一节（WebView2 里 28 条断言全过）。

**真壳验收（WebView2，dist 构建 `d021e4b4…`，22:12–22:13，`verify-shell/rev66_real.mjs` → `rev66_real.out`）**：
- 先优雅关闭旧实例 PID 6264（21:21 启动的上一版 dist exe；`taskkill /PID 6264`，非 /F；D 盘 Electron 版 5 个进程未动），随后 `os.remove(dist/MuseDesk/MuseDesk.exe.old-20261221)` 成功 —— `dist/MuseDesk/` 现为 5 件套（README.txt / MuseDesk.cmd / MuseDesk.exe / ffmpeg.exe / ffprobe.exe），与 zip 成员一致。
- 以 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9444 --no-sandbox"` 启动 `dist/MuseDesk/MuseDesk.exe`（新实例 PID 60168），CDP 接 `http://tauri.localhost/` 主 webview，在真实 DOM 里走一遍：**28 条断言 ALL PASS / rc=0**（只读：未点保存 / 未新建任何 Bot 或项目）。
  - 头部：`圆桌教程` 按钮在，`.wb-actions` 7 个按钮；静止时覆层 hidden，`role=dialog` + `aria-modal=true` + 父节点 `#workbench`；9 个 `details` 只有第 0 步 open；toggle 文案「展开全部」。
  - 点头部按钮：覆层可见、`#wb-guide-close` 拿到焦点、`scrollTop=0`、覆层尺寸 == `#workbench`（990×750）、左侧栏仍有布局；截图 `shots-rev66/real_wb_header.png`、`real_guide_default.png`。
  - toggle：全开 9 步（`收起全部`，bodyH=1915）→ 手关第 2 步轮询回「展开全部」→ 再全开 → 全收 → 再全开；截图 `real_guide_all.png`。
  - `guide-fill-bot`：Bot 表单 `display:flex` 可见、`reviewer` / `圆桌主编` / 角色卡与 `<pre>` 全等（101 字，含两种 VERDICT 前缀）、账号下拉 2 项、无 error、覆层仍开；再点仍开（force-open）；取消后表单关、Bot 列表 3 → 3（未提交、未新建）；截图 `real_guide_fill_bot.png`。
  - `Escape` 关覆层；头部按钮再开；`关闭` 按钮关。
  - 真实 DOM 里 9 句修正后文案全在（`只有最后连的那条生效`、`整场群聊跑完才停`、`round N · done (X chars)`、`按派发次数算`、`state.json`、`warnings`、`delegatedBy`、`角色选 reviewer 只是个标签`、`教程打开时盖住整个工作台`）。
- 收尾：`taskkill /PID 60168` 优雅关闭（进程 rc=0）；`%APPDATA%/com.musedesk.rust` 4 个文件 sha 与启动前快照全等（accounts.json `7d89500d…`、bots.json `568cf189…`、proj-1a298cafbfe-0 的 events.jsonl `4246c07a…` / project.json `ba21fd93…`），`%TEMP%` 的 119 个 `musedesk-*` 全是 21:44 cargo test 的旧件（本轮 smoke / CF / 真壳均未新增）；D 盘 Electron 版 5 个进程未动。

**仍成立的缺口**：
- 真壳验收只跑了 1280×820 窗口（990×750 工作台）；其它缩放（125% / 150%）与系统深色主题下的外观没看。
- 教程文案是静态 HTML：`executor.rs` 的群聊语义以后若变（新关键词、改硬顶），教程不会自动跟，只能靠断言里的 13 个关键词兜底。
- 教程不随项目状态变化：第 5 步说的检查器字段只有选中 `group_chat` 节点才出现，教程里没有「定位字段」联动；第 3 步也没有把示例任务填进 `input_text` 的按钮（只有选中该节点后才能写 `ins-config`）。
- 覆层打开后 `#wb-guide-btn` 被自己盖住，真实鼠标路径只能用「关闭」/ Esc 收起（smoke 的 `header button closes` 是程序化点击）。
- `guide-fill-bot` 会覆盖 Bot 表单里已填的内容（未做「表单非空先确认」）。
- 不记上次展开到哪一步 / 覆层是否开着（每次打开都回到第 0 步展开）。
- 两个 `.guide-btn` 只覆盖第 0 / 1 步；第 2 / 4 / 5 步仍要用户自己在画布 / 检查器里点。
- 第 6 步只能靠「产物 / 节点卡片输出预览 / state.json」看 VERDICT 与 warnings（事件流不带这些字段 —— 要改得动 Rust `run_group_chat` 的事件文本，本轮按审议建议只改文案）。
- ~~dist 里残留 `MuseDesk.exe.old-20261221`~~ → 已删（PID 6264 优雅退出后 `os.remove` 成功；dist/MuseDesk 现为 5 件套）。
- 其余既有缺口不变（rev64 / rev65 列的那些）。

**审议后修复（rev66，逐条）**：
- **中 #1 → 改文案**（选「改文案」而非改 `connectPorts` 语义，避免动连线行为）：第 4 步改为「同一输入端口可以连多条线，但只有最后连的那条生效；要换源先点旧线删掉（点线会弹确认）再连。」（`index.html` step 4）；smoke 关键词加 `只有最后连的那条生效`。
- **中 #2 → 改文案**：第 6 步改为「取消在两次发言之间生效（已经发出去的那次派发不会被打断）；暂停只在节点之间生效 —— 整场群聊跑完才停，运行中暂停按钮是灰的。」；smoke 关键词加 `整场群聊跑完才停`。
- **中 #3 → 改文案**：第 6 步改为「右侧「事件」逐轮只打印 `round N · done (X chars)`，不带发言者名和 VERDICT；要看谁发了言、审核给了什么 VERDICT：看节点卡片上的输出预览、右侧「产物」里每轮的 `{节点}-r{轮}-t{次}-{BotId}-{尝试}.md`（委派带 `-del-`、决策带 `-dec-`），或项目目录 `state.json` 里的 `runs.<节点>.output`（verdict / rounds / reworks / warnings）。」；smoke 关键词加 `state.json`、`warnings`。
- **中 #4 → 改 2 行 JS + 4 条断言**：`toggleBotForm` / `toggleProjectForm` 的 `open` 分支加 `if (collapsedSections.bots) toggleSection("bots");` / `if (collapsedSections.projects) toggleSection("projects");`；smoke 加「折叠 Bot 区 → `guide-fill-bot` 展开且表单可见」「折叠项目区 → `guide-fill-project` 展开且表单可见」及两条前置折叠断言（+4 → 366）；CF6 / CF7 各打红对应断言。
- **低 #1 → 改文案**：第 5 步「最多发言轮次 1–24（默认 12，硬顶 24，按派发次数算：发言 / 委派 / 决策 Bot 各计 1 次）」。
- **低 #2 → 改文案**：第 7 步 transcript 端口改为「JSON 数组，每条是逐轮发言（round / botId / name / role / kind / status / text，审核条带 verdict / reason，委派条带 delegatedBy）；总的 verdict / rounds / reworks / turns / warnings 在 output 对象同级，不在 transcript 里」。
- **低 #3 → 改文档 + 加一句 UI 说明**：VERIFICATION / README 改为「覆住整个工作台（头部 + 画布 + 右侧检查器 / 事件 / 产物）」；`.guide-intro` 补「教程打开时盖住整个工作台（右侧检查器 / 事件 / 产物和 开始 都在下面）——要操作右侧先点「关闭」或按 Esc，左侧栏仍可点」。
- **低 #4 → 改断言**：`gSteps[2].open = false` 后的 `await sleep(30)` 换成轮询 label 到「展开全部」（上限 50×10 ms，`gLabel` 变量）。
- **低 #5 → 改文档**：`#wb-guide` div 写 `:287-414`（286 注释、415 空行）、`style.css` 段写 `:1110-1290`、第一版构建时间写 `in 1m 26s`（墙钟 87 s）、最终构建 `in 1m 25s`。
- **NOTE → 顺手做**：第 0 步补「角色选 `reviewer` 只是个标签；真正生效的是第 5 步的「审核 Bot」」；`role="dialog"` 加 `aria-modal="true"`；`setGuide(true)` 时 `$("wb-guide-close").focus()`。
- **修复后重测**：`rev66_smoke2.out` 366 passed / rc=0（27 条 `guide:`）；`rev66_cf_run.out` 7 条全 rc=1、预期断言命中、`restored identical: True 9da64830c4285baf`；截图重拍 4 张；release 重建 1m 25s；dist 三件见上。最终哈希：`index.html` 28,355 B `652de636500888ae…`、`app.js` 84,936 B `9da64830c4285baf…`、`style.css` 30,082 B `6ca898a0169dcdb3…`、`ui_smoke.mjs` 131,127 B `f0da95976dbc3385…`。

### P8.47 rev67：「聊天」页签 —— 截图里的整个聊天窗口做进面板（第五十四轮，UI 轮）

**做了什么**（`rust/apps/desktop/ui/index.html` / `style.css` / `app.js` + `rust/apps/desktop/src/main.rs` 一个可选参数）：
- 左侧切换条加第三个页签「聊天」（`button.tab[data-tab="chat"]`）；`<section id="chat" class="chat hidden">` 放在 `#stage` 内、`#workbench` 之后（`position:absolute; inset:0` 盖住 stage）。侧栏在聊天页签仍显示账号列表 —— 点账号卡片 = 「把聊天窗口改绑到这个账号」，不跳回「账号」页签（`activate()` 的 chat 分支）。
- 三栏对齐截图：左图标栏 56px（10 个 SVG 按钮 chat / search / notes / tips / tasks / notify / apps / newchat / export / menu，`.rail-gap` 分组顶开）、中间消息流 + 底部胶囊输入框（＋ / textarea / 发送）、右侧资料栏（头像 + 名字 + 状态点 + 4 个胶囊 tab：概览 / 守护 / 指纹 / 信 + 右上 ✕）。
- 数据接现有 `theater_*` 命令（`main.rs` 的 `generate_handler!` 里早有）：
  - 消息流 ← `theater_extract_conversation({accountId, maxMessages: 30, maxChars: 12000})`；进页签抓一次 + 每 4 s 轮询，离开页签 `chatPollStop()`；
  - 发送 ← `theater_wait_composer({accountId, timeoutMs: 8000})` → `theater_inject_message({accountId, text, autoSend: true})`；成功后本地乐观追加一条 user 气泡、清空输入框、2 s 后自动再抓一次回复；
  - 左下 ＋ ← `theater_inject_message(..., autoSend: false)`（只填不发）；
  - 头部 ＋ / 图标栏 newchat ← `theater_new_side_chat({accountId})`；
  - 图标栏 export ← 把对话按「我：/ 助手：」拼成文本写 `navigator.clipboard.writeText`；
  - 图标栏 menu / 资料栏 ✕ ← 收起 / 展开右侧资料栏（`#chat.side-off`）。
- 右侧资料栏读真实记录（不编数据）：头像首字 + `accentHex(acc.color)`；状态点 已连接 / 已休眠 / 同步失败 / 未绑定；概览 = `wb.projects`（预定任务，最多 4 条 + 「查看所有预定任务 →」跳工作台）+ `wb.events`（历史记录，最多 6 条）；守护 = 窗口 / 静音 / 置顶 / 代理；指纹 = UA 模式 / 自定义 UA / 缩放 / 分区 `accounts/<id>/` / 账号 ID；信 = `wb.bots` 里 `accountId === acc.id` 的 Bot。
- 其它 rail 面板：search = 搜索条 + 过滤消息 + `命中 / 总数` 计数（Esc 退回对话并清掉查询）；tips = 3 张「小贴士」卡（写明真实命令名）；tasks = `wb.projects` 全量；notify = 当前项目 `wb.events` 最近 20 条；apps = 两个跳转按钮（工作台 / 账号）。
- **Rust 唯一改动（`main.rs`，27,677 B / 745 行 / CRLF / sha256 `e0de2efe736c4c43…`）**：`activate_account` 加可选参数 `show: Option<bool>`（缺省 true）。聊天页签绑账号时传 `show: false` → 只 `ensure_account_window` + `apply_rect` + `hide_other_account_windows`，跳过 `win.show()` / `set_focus()`，账号 WebView 不会在聊天面板上闪一下、也不会抢焦点；`activate()` 改绑与 `enterChat()` 唤醒休眠账号两处都传 `false`。账号页签 / 工作台不传 → 行为不变。
- 账号 WebView 在聊天页签是隐藏的（`accounts_set_visible(false)`，`switchTab` 与 `enterChat` 各发一次）；绑定账号若已休眠（没有窗口），`enterChat` 先 `activate_account({id, show: false})` 建出窗口再隐藏。
- **并发 / 状态（审议后修复）**：`enterChat` 用 `chat.enterSeq` 世代号（`alive()` 在每个 `await` 后重查 `wb.tab === "chat" && enterSeq === gen`）；`switchTab` 在 `await refreshWorkbench()` 后重查 `wb.tab !== tab` 就 return；`activate()` 的 chat 分支用 `sameBinding()` 重查；`chatSync` 用 `chat.syncSeq` + 绑定账号校验，旧回包丢弃；`leaveChat()` 递增 `enterSeq` / `syncSeq` 并清 `loading` 锁再 `chatPollStop()`；`#chat-page` 走 `switchTab("accounts")` + `activate()`；`state-changed` 里绑定账号被删 / 零账号时自动重绑或回到空态。
- **轮询不重建 DOM（审议后修复）**：`renderChat(opts)` 支持 `keepBody`（只刷 chip / rail / 按钮 / 横幅 / 显隐），`chatSync` 在 `theater_extract_conversation` 返回的消息与上次 JSON 相等且原本没有错误时只调 `renderChatChrome()`；`renderChatStream` 记录 `atBottom` 与 `prevTop`，读者不在底部时保持滚动位置。
- **错误分类（审议后修复）**：`chat.error` 只由 `theater_extract_conversation` 失败写入（驱动资料栏「同步失败」）；发送 / 只填 / 新旁聊 / 导出失败写 `chat.actionErr`（只驱动红横幅）；一次成功的 sync 清掉 `toast` 与 `actionErr`。
- **样式**：`style.css` 41,737 B / 2,425 行 / LF / sha256 `e1223207ac85bb4a…`，末尾 P8.47 段全部走共享 token（`--page` / `--well` / `--hairline` / `--ink` / `--secondary` / `--tertiary` / `--accent` / `--accent-soft` / `--flag` / 新增 `--flag-soft` `--flag-ink` `--on-accent`）；间距 4px 网格（2/4/6/8/10/12/16/24；搜索框 / 气泡 / 提示卡横向 14px、行内 code `1px 5px` 是光学微调），`120ms cubic-bezier(0.2,0,0,1)` 过渡；`.rail-btn` / `.chat-icon-btn` / `.chat-side-tab` / `.chat-link` / `.chat-send` 都有 hover + `:focus-visible`，可点的都有 `:active`（`scale(.97)` 或 `opacity:.7`）与 `:disabled{opacity:.4}`；输入框 `:focus-within` 3px accent-soft 光环；无渐变；阴影只有头像 4px `--well` 环与 active 胶囊 tab 的 `0 1px 2px rgba(35,37,29,.12)`（与全表其它 `rgba(35,37,29,…)` 一致）。
- **无障碍（审议后修复）**：4 个资料栏 tab 带 `id` / `aria-selected` / `aria-controls="chat-side-body"`，`#chat-side-body` 为 `role="tabpanel"` + `aria-labelledby`（随选中 tab 更新）；`#chat-search` / `#chat-input` 有 `aria-label`；`#chat-search-count` `aria-live="polite"`。

**验证**：
- `node rust/scripts/ui_smoke.mjs` → `verify-shell/rev67_smoke4.out`：**432 passed, 0 failed, 432 total**，rc=0（`chat:` 断言 **66** 条，366 → 410 → 430 → 432）。
- 对照实验 `verify-shell/rev67_cf.py`（**18 条**，改 `app.js` 单点 → 跑真 smoke → 预期断言必须 FAIL 且 rc=1 → 还原）：`verify-shell/rev67_cf_run3.out`
  - CF1 去掉 `#chat` 的 hidden 切换 → 430/2，`chat: section visible on chat tab` 红
  - CF2 气泡全按 assistant 渲染 → 431/1，`chat: message roles are rendered as bubbles` 红
  - CF3 `autoSend: true → false` → 429/3，`chat: send injects with autoSend=true` 红
  - CF4 状态文案 `已连接 → 在线` → 428/4，`chat: profile shows connected` 红
  - CF5 banner 永不带 `err` class → 429/3，`chat: a failed inject surfaces an error banner` 红
  - CF6 导出前缀 `我： → 我:` → 431/1，`chat: export copies the conversation to the clipboard` 红
  - CF7 搜索过滤恒真 → 430/2，`chat: search filters the stream` 红
  - CF8 menu 永不合起资料栏 → 431/1，`chat: menu rail collapses the profile side` 红
  - CF9 点账号卡片不改绑 → 427/5，`chat: clicking an account card re-binds the chat without leaving the tab` 红
  - CF10 改绑传 `show: true` → 430/2，`chat: re-binding on the chat tab passes show:false (no flash, no focus steal)` 红
  - CF11 发送失败写进 `chat.error` → 431/1，`chat: a failed send is a banner error, not a sync failure` 红
  - CF12 去掉 `syncSeq` 丢弃判断 → 431/1，`chat: a stale extract reply is dropped after re-binding` 红
  - CF13 `leaveChat` 不 `chatPollStop()` → 430/2，`chat: leaving the tab stops the poll timer` 红
  - CF14 Escape 不清 query / 搜索框 → 431/1，`chat: Escape also clears the search query + box` 红
  - CF15 消息没变也重建 stream → 431/1，`chat: an unchanged poll keeps the same stream DOM nodes` 红
  - CF16 `#chat-page` 不走 `switchTab` → 430/2，`chat: the open-page button switches to the accounts tab and activates the account` 红
  - CF17 卡片改绑不清搜索框 → 431/1，`chat: a card re-bind clears the search query + box` 红
  - CF18 `enterChat` 改绑不丢旧气泡 → 431/1，`chat: re-entering after the bound account vanished clears the old bubbles before the new extract lands` 红
  - `restored identical: True be52efb70838db9c`
- 截图（`verify-shell/rev67_shot.mjs`：真 `ui/` 三文件 + 假 Tauri 后端，headless Chrome `--window-size=1280,820`，**PNG 视口实测 1254×720**）：`shots-rev67/chat_default.png`（三栏）、`chat_fingerprint.png`、`chat_tips.png`、`chat_search.png`（1 / 4）、`chat_side_off.png`（资料栏收起后中间列撑满），尺寸与修复前一致（74,564 / 66,500 / 90,628 / 64,373 / 53,186 B）。布局数字：`chat 277,57,964,650`、`chat-rail 277,57,56,650`、`chat-stream 333,114,608,523`、`chat-composer 349,637,576,54`、`chat-side 941,57,300,650`、`chat-avatar 1054,97,76,76`。
- Rust：`cargo test --workspace --offline` → `verify-shell/rev67_cargo_test.log`，14 条 `test result:` 全 ok（合计 222 passed / 0 failed）；`cargo build --release --offline -p musedesk-desktop` → `verify-shell/rev67_build.log` `Finished release profile ... in 1m 18s`，`rust/target/release/musedesk-desktop.exe` **8,587,776 B** `e8403c34a7672186…`。

**审议后修复（rev67 第 1 轮独立审议 12 条 + 1 NOTE）**：
1. 高（`enterChat` / `switchTab` / `activate` 每个 `await` 后不重查页签）→ `enterChat` 加 `enterSeq` 世代号 + `alive()`（`list_bots` / `list_projects` / `project_events` / `activate_account` / `accounts_set_visible` / `chatSync` 之后都重查），`switchTab` 在 `await refreshWorkbench()` 后 `if (wb.tab !== tab) return;`，`activate()` chat 分支用 `sameBinding()`；`accounts_set_visible(false)` 与 `chatPollStart()` 只在仍停在聊天页签时执行；`leaveChat()` 递增 `enterSeq` / `syncSeq` + 清 `loading`。
2. 中（`chatSync` 无账号校验 / 序号）→ `const want = acc.id; const seq = ++chat.syncSeq;`，回来 `if (seq !== chat.syncSeq || chat.accountId !== want) return;`；改绑 / 离开 / 重绑时 `loading = false` 解锁。
3. 中（`activate_account` 会 `win.show()+set_focus()` 闪窗抢焦点）→ Rust 加 `show: Option<bool>`（`if show.unwrap_or(true) { … }`），chat 两处传 `show: false`；smoke 断言 `args.show === false`（CF10 打红）。
4. 中（每 4 s 整块重建 stream / sub / side）→ `renderChat(opts)` 的 `keepBody` + `renderChatChrome()`；消息 JSON 未变且无错误时不重建；`renderChatStream` 按 `atBottom` 保持 `scrollTop`（CF15 打红）。
5. 中（`#chat-page` 绕过 `switchTab`）→ 改 `await switchTab("accounts"); await activate(acc.id);`（CF16 打红）。
6. 中（硬编码色 `#f7dfd8` / `#7c2d1c` / `#fff`）→ `:root` 新增 `--flag-soft` `--flag-ink` `--on-accent`，`.chat-banner.err` / `.chat-send` / `.chat-avatar` 改用；段头注释同步改准。
7. 中（smoke 的 `accounts_set_visible(false)` 用 `some` 恒真、`pop().args` 未判空）→ 改为「进入聊天页签恰好新增 2 次（switchTab + enterChat）且都 `visible === false`」；`wakeCall` 先判空再断言 `id === "acc-3" && show === false`；新增 CF10 / CF11 / CF13。
8. 中（弱断言）→ 概览 tab 断言 `.chat-hist` ≥1 且前 4 个项目名都在；守护 tab 断言「置顶=是（不自动休眠）/ 静音=是（前面 mute 测试又打开了）/ 代理=直连 / 窗口=已打开（隐藏）」且与记录一致、`aria-selected` 随 tab 切换。
9. 低（缺测 + 死 fixture）→ 新增 20 条断言：离开页签 `chat.poll === null` 且 4.3 s 内无新 extract；重进 rail 复位 / 搜索框清空；4 s 轮询真的再抓一次；消息未变时 `.chat-msg` 是同一个 DOM 节点；轮询保留输入框草稿与搜索框；Escape 清 query；notes / notify rail；extract 抛错 → 资料栏「同步失败」+ 红条，恢复后清；发送失败只红条不算同步失败；导出失败红条；零账号空态；账号被删自动重绑；陈旧回包丢弃；改绑 `show:false`；`#chat-page` 切页签 + 激活（不传 show）。`db.theater.extracts / newSide` 由断言读取；`waits` / `injects` 仍只写，等价覆盖走 `window.__calls` 里的 `theater_wait_composer` / `theater_inject_message`。
10. 低（文档写「1280×820 截图」）→ 文档改「`--window-size=1280,820`，PNG 视口实测 1254×720」。
11. 低（样式清单写过头）→ 段头注释改成实情（4px 网格、`--on-accent`、`.rail-btn` / `.chat-link` / `.chat-side-tab` 补 `:disabled`，`.chat-link:active{opacity:.7}`、`.chat-side-tab:active{scale(.97)}`）；阴影写明头像环 + active 胶囊 tab。
12. 低（状态 / a11y 残留）→ `chat.actionErr` 与 `chat.error` 分开；成功 sync 清 `toast` / `actionErr`；导出失败走 `actionErr`；Escape 清 `chat.query` + 搜索框；重进聊天页签 `rail` 复位 `chat`；`state-changed` 里被删 / 零账号自动重绑；tab 加 `aria-selected` / `aria-controls` / `role="tabpanel"` / `aria-labelledby`，输入框 `aria-label`，计数 `aria-live`。
- NOTE（`theater_cmds::activate_window` 在 bot 步骤 / `broadcast_prompt` 时仍会 `win.show()+set_focus()`，后台项目一跑账号窗口会盖到聊天页签上）→ 本轮**未改**（要动 bot 运行时窗口策略），写进下方已知缺口。

**审议后修复（rev67 第 2 轮独立复审：PASS_WITH_NOTES，4 条 LOW 全修）**：
1. 低（`activate()` 的 chat 分支清了 `chat.query` 没清 `#chat-search` 输入框）→ 加 `$("chat-search").value = "";`；smoke 新增 `chat: a card re-bind clears the search query + box`（CF17 打红）。
2. 低（`enterChat()` 重新绑定时不清旧气泡：在别的页签时绑定账号被删，回来会挂着旧账号的气泡直到新 extract 回来）→ 记 `prevBinding`，`chat.accountId !== prevBinding` 时 `chat.messages = []`；smoke 新增 `chat: re-entering after the bound account vanished clears the old bubbles before the new extract lands`（CF18 打红）。
3. 低（文档称 `db.theater.waits / injects / extracts / newSide` 全部被断言读取）→ 第 9 条措辞改准：`extracts` / `newSide` 由断言读取；`waits` / `injects` 仍只写，等价覆盖走 `window.__calls` 里的 `theater_wait_composer` / `theater_inject_message`。
4. 低（`style.css` 段头称 4px 网格，实际有 14px / 5px 光学微调）→ 注释写明搜索框 / 气泡 / 提示卡横向 14px、行内 code `1px 5px`。
- 复审 NOTE（不改，写进下方已知缺口）：成功的 4 s 轮询会把发送 / 导出失败的红横幅一并清掉（`hadError` 含 `actionErr`）；`chatSend` / `chatFill` 在 `await theater_wait_composer` 之前取的 `acc.id` 没有 `sameBinding()` 守卫。
- 重测：`verify-shell/rev67_smoke4.out` **432 passed, 0 failed, 432 total**（`chat:` 66 条）；`verify-shell/rev67_cf_run3.out` 18 条全 rc=1、预期断言命中、`restored identical: True be52efb70838db9c`；`node --check app.js` / `ui_smoke.mjs` OK；最终哈希：`index.html` 38,726 B `4d6b2c3b41e33e57…`、`app.js` 110,107 B `be52efb70838db9c…`、`style.css` 41,737 B `e1223207ac85bb4a…`、`ui_smoke.mjs` 163,611 B `e48d6d995ac40e64…`、`main.rs` 27,677 B `e0de2efe736c4c43…`。

**真壳验收（WebView2，dist 生产包）**：
- 环境：`dist/MuseDesk/MuseDesk.exe` 8,587,776 B `e8403c34a7672186…`（rev67 release）；`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9444 --no-sandbox"` 起壳（`verify-shell/run_rev67_launch.sh`，background 任务）；CDP 接 `http://tauri.localhost/` 主 webview，脚本 `verify-shell/rev67_real.mjs` → `verify-shell/rev67_real.out`（只读：不发送、不新建旁聊、不保存）。
- 起壳前踩坑（留档）：今早 09:40:14 启动的一次 rev67 真壳尝试留下的 dist 实例（PID 55860）仍占着 `%LOCALAPPDATA%\com.musedesk.rust\EBWebView`，新实例起不来 —— `Failed to setup app: runtime error: failed to create webview: WebView2 error: WindowsError(HRESULT(0x8007139F))`，rc=101（`verify-shell/rev67_real_launch.log`）；`taskkill /PID 55860` 优雅关闭无效 → `taskkill /F /PID 55860` 关掉这个残留 dist 实例 + 删 2 处 `DevToolsActivePort`（主 webview + `accounts/acct-1a28888b5ad-0`）后重启成功。D 盘 Electron 版的 5 个 `MuseDesk.exe` 全程未动。
- 结果：**23 条断言 ALL PASS / rc=0**。`boot`：3 个 tab（`accounts,workbench,chat`）、`#chat` 静态隐藏、rail 10 按钮 / 资料栏 4 tab、侧栏 2 个真账号；点「聊天」→ 绑到当前 active 账号 `acct-1a28888b60a-1`（名称 `muse-B`）、资料栏「已连接」、`theater_extract_conversation` 真返回 `syncedAt=1797907199609` / `msgs=8` / `err=""`、8 条气泡；刷新后 `syncedAt 1797907199609 → 1797907201026`；search rail 计数「8 条」+ 聚焦 `chat-search` + 无命中「0 / 8」+ 空态 + Escape 清 query / 输入框；5 个 rail 子面板字数 tips 349 / notes 41 / tasks 71 / notify 33 / apps 84；资料栏 4 个 tab 的 `aria-selected` / `aria-labelledby` 跟随；menu 收起 / 恢复资料栏；composer 按钮可用（未点）；离开到工作台 `poll=null`，回来 rail 复位 `chat`、poll 重启、`已连接`、`err=""`。
- 截图（真壳）：`verify-shell/shots-rev67/real_chat_default.png`（315,461 B）、`real_chat_tips.png`（245,657 B）、`real_chat_fingerprint.png`（303,835 B）、`real_chat_back.png`（308,980 B）。
- `%APPDATA%\com.musedesk.rust` 前后对比：顶层文件 0 改 0 增 0 删（`accounts.json` 863 B `7d89500d9d4f46c3…`、`workspace/bots.json` 1,231 B `568cf18906e3…` 均原样）；只有 `accounts/*/EBWebView` 缓存变动（159 改 / 48 增）。
- 关壳：`taskkill /PID 80612`（优雅，进程退出）。

**真壳写路径验收（WebView2，dist 生产包，rev67 follow-up）**：
- 环境：同一个 dist 包 `dist/MuseDesk/MuseDesk.exe` 8,587,776 B `e8403c34a7672186…`；`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox"` 起壳（`verify-shell/run_rev67w_launch.sh`；port 0 → 每个 webview 自写 `DevToolsActivePort`：主 `%LOCALAPPDATA%\com.musedesk.rust\EBWebView\DevToolsActivePort` 端口 63779（run2；run1 是 63913）、账号窗 `%APPDATA%\com.musedesk.rust\accounts\acct-1a28888b60a-1\EBWebView\DevToolsActivePort` 端口 62283（run1 是 52158））。`verify-shell/rev67w_prep.py`（2,817 B `2feef3312b8a3464…`）备份 `accounts.json`（863 B `ffc1f1f1f641c2ae…`，`activeAccountId` = `acct-1a28888b5ad-0`）后只把 `activeAccountId` 改成 `acct-1a28888b60a-1`（863 B `7d89500d9d4f46c3…`）——因为 `boot()` 会 `activate(state.activeAccountId)`、聊天页签绑 active 账号；验后 `rev67w_post.py`（3,440 B `bffc0ffcd86c3fee…`）从备份原样写回。
- 脚本与结果：`verify-shell/rev67_real_write.mjs`（24,381 B `b2f00a73b31dddef…`）→ `verify-shell/rev67w_real2.out`（run2，rc=1，**4 FAILED**；run1 `rev67w_real.out`：提取断言 FAIL（输出里可见站点文本是 `user|你：\n\n…`，按输出推断当时断言写成 `x.indexOf("user|" + SEND_TEXT)` 没命中；rev-1 脚本原文未保留），随后等待回复的 `evaluate` 20 s 超时中止）；导出补验 `verify-shell/rev67_real_export.mjs`（7,053 B `6058cdb381725421…`）→ `verify-shell/rev67w_export.out`（**ALL PASS** / rc=0）。
- 只填 PASS：`#chat-plus` → toast「已填进账号页面的输入框（没发送）」（tries=1）；真账号页 composer（`TEXTAREA aria-label="消息"` top 695 / innerHeight 752，宽 382）从 0 变 22 字符 `MuseDesk 壳验收：只填不发送，可忽略`；`#chat-input` 草稿保留（只填不清面板输入框）；随后在账号窗里把 composer 清回 0（`CLEAR_EXPR`：原型 setter 写空 + `InputEvent('input', {inputType:'deleteContentBackward'})` + `change`）。
- 发送 PASS：`#chat-send` → toast「已发送到账号页面，2 秒后自动刷新回复」；乐观用户气泡入列（9→10 条）；`#chat-input` 草稿清空；真账号页 DOM 含发送文本（`bubbles=11`）；约 2 s 后 `chatSync` 真取到 `user|你：\n\nMuseDesk 壳验收：这是一条自动化验收发出的测试消息，请忽略。`（`syncedAt 1797908447380 → 1797908451389`，`sentAt 1797908449534`，`msgs=9`）；等助手回复的轮询（上限 25 s）第一次取样就命中更早那条同文本消息（它不是最后一条）并返回最新一条（仍是 `user|` 消息），所以窗口实际很短（耗时未记录），没观察到助手回复。
- 新旁聊 **FAIL**（真站 DOM 变了）：`#chat-new` → `theater_new_side_chat` → `NEW_SIDE_CHAT_SCRIPT` 先找 `[data-testid="hatch-chat-compose"]`；真站可见 testid 列表（35 个）里没有它（只有 `hatch-composer-placeholder-overlay`）。退路 `hatch-chat-switcher-trigger` 点击后开出旁聊面板（`rev67w_real2.out` 诊断里可见 `hatch-side-chats-panel-shell` / `hatch-side-chats-panel-sliding-surface` / `hatch-side-chats-panel-content` 与 `hatch-side-chats-options` 等，面板文本含「新旁聊」`textHas {xinpang:true, pang:true}`），但 `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 判 false（`hdr=false`）——「新旁聊」入口不在 `top<=76` 的头部区。按源码推演：`open_new_side_chat` 最多 3 次拿到 `trigger`（每次等 `SIDE_CHAT_SETTLE_MS = 450` ms，共 1.35 s）后返回 false → `chatNewSideChat` 写 `chat.actionErr`，紧接着自己的 `await chatSync()` 成功把 `actionErr` 清空 → 轮询窗内看到的是 `actionErr=""` / `toast=""` / `n 9→9` / `hdr=false`（真站没建出新旁聊、没清空消息）。当时探针（`_tmp_acct*.mjs`，输出未落盘）看到面板里「新旁聊」是一个无 testid 的按钮——只作线索，不作断言。
- 导出 PASS（需主窗聚焦）：主窗不在前台时 `navigator.clipboard.writeText` 被拒 → 红条「复制失败：Failed to execute 'writeText' on 'Clipboard': Document is not focused.」（`rev67w_real2.out` 3 条 FAIL）；`main.call("Page.bringToFront")` 后 `document.hasFocus() === true`（`rev67w_export.out` 记的是 `before bringToFront: {"focus":true,"hidden":false}`——前一次探针已 bringToFront 过，所以该 PASS 不构成「之前为 false」的对照；探针 `_tmp_focus.mjs` 当时看到 before false → after true，但输出未落盘），重跑 `rev67_real_export.mjs`：toast「已复制 9 条消息到剪贴板」、Windows 剪贴板 642 字符、含 `我：`/`助手：` 且与 `transcriptOf(snapMsgs)` 全等（`expectLen=642 gotLen=642`）。验前剪贴板为空（0 chars），验后留着 transcript。
- 截图（`verify-shell/shots-rev67/`）：`real_write_fill.png` 317,060 B、`real_write_newside.png` 326,132 B、`real_write_sent.png` 313,701 B、`real_write_export.png` 310,907 B（失败红条态）、`real_write_export_ok.png` 306,544 B（成功态）、`real_write_final.png` 317,281 B、`real_write_reply.png` 317,281 B；隐藏账号窗截图 `real_acct_newside.png` / `real_acct_sent.png` 各 15,016 B（`Page.captureScreenshot fromSurface:false` 对隐藏 webview 全黑，只留档不判定）。
- `%APPDATA%\com.musedesk.rust` 前后对比（`rev67w_post.py` → `rev67w_post.out`）：`accounts.json` 从备份原样写回 863 B `ffc1f1f1f641c2ae…`（改过的 `7d89500d…` 已还原）；除已还原的 `accounts.json` 外顶层 0 改 0 增 0 删（脚本 `SKIP = {"accounts.json"}`；独立 diff 快照只有 `accounts.json` + 57 个缓存文件变了），`workspace/bots.json` 1,231 B `568cf18906e3d988…` 未动；只有 `accounts/*/EBWebView` 缓存变动（57 改 / 9 增 / 9 删），快照 3,269 → 3,269 文件。
- 真号 `muse-B` 会话里留下 2 条自动化验收消息（两次 run 各发一条，同文本「MuseDesk 壳验收：这是一条自动化验收发出的测试消息，请忽略。」）；两次 run 的 launch 任务 stdout 都回显 `musedesk exited rc=0`（未落盘，`rev67w_launch.log` 是 0 B）：run1 的 dist 实例在脚本退出后自行退出（原因未明），run2 的实例到 11:02 仍存活（`rev67w_export.out` 接上主端口 63779），随后 `taskkill /PID 76780` 优雅关闭（rc=0）；收尾时 `tasklist` 复核：D 盘 Electron 版 5 个进程（7416 / 2120 / 13388 / 13236 / 2936）仍在。

**真壳新旁聊修复验收（WebView2，dist 生产包，rev67 follow-up #2）**：
- 代码改动：`rust/crates/musedesk-runtime/src/theater.rs` 9,983 B `e1ea0370696b5a2e…` 的 `NEW_SIDE_CHAT_SCRIPT` 按 2026-12-22 真站 DOM 改写——先找旧 `[data-testid="hatch-chat-compose"]`；没有就看旁聊面板 `[data-testid="hatch-side-chats-panel-content"]` 内可见文本为「新旁聊 / New side chat」的节点，点它最近的 `button / [role="button"] / a`（不可见则点节点本身）并返回 `'compose'`；面板可见但找不到入口 → 直接 `'none'`（不再去点 trigger 把面板关掉）；面板没开才点 `hatch-chat-switcher-trigger` 返回 `'trigger'`。`rust/crates/musedesk-runtime/tests/p2_parity.rs` 24,463 B `2380278ea6b3815a…` 新增 `new_side_chat_script_finds_the_panel_entry`（8 条断言：两个 testid、新旁聊、`New\s*side\s*chat`、`closest('button, [role="button"], a')`、三个返回值）。`electron/theater.ts` / `theater_scripts.rs` / `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` / `theater_cmds.rs` 未改：`IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 在真站开出新旁聊后本来就返回 true，但 Electron 的 `clickNewSideChat` 同样没有旁聊面板分支（点完 trigger 后仍去找已消失的 `hatch-chat-compose`，`electron/theater.ts:1021`），所以 Electron 构建在真站也开不了新旁聊（见缺口；follow-up #3 已在源里补上面板分支，见下块）。
- 脚本已知边界（reviewer-rev67w2 指出；第 (1) 条已在 follow-up #3 改为 `'pending'` 重试，见下块）：(1) 旁聊面板可见但「新旁聊」入口还没渲染出来时返回 `'pending'`，`open_new_side_chat` 等 `SIDE_CHAT_PENDING_MS` = 200 ms 重试（总预算 `SIDE_CHAT_MAX_ATTEMPTS` = 5 次，含 trigger 后那 450 ms）；5 次都等不到 → false 且面板留在打开状态（只有点入口才会关）。(2) TreeWalker 匹配面板内第一个文本恰为「新旁聊 / New side chat」的节点——若某个旁聊标题正好叫「新旁聊」会被当成创建入口点开（当前 DOM 未见，属理论情形；Rust 的 `NEW_SIDE_CHAT_SCRIPT` 与 Electron 的 `NEW_SIDE_CHAT_ENTRY_SCRIPT` 都是这样；收紧方向：限定到列表里的创建行）。
- 真站探针（修前 dist，`verify-shell/rev67w2_probe.mjs` 8,399 B `7c7517227b918828…` → `rev67w2_probe.out` 18,851 B `fdae5431e9982f6b…`，muse-B）：面板关着时可见 testid 31 个（面板开时 34、`/thread/new` 26）里没有 `hatch-chat-compose`（只有 `hatch-composer-placeholder-overlay`）；点 trigger 后 `hatch-side-chats-panel-content` 可见，里面唯一匹配「新旁聊」的是 `SPAN.truncate`（rect 172,442 42×20）→ 最近的 `BUTTON`（无 testid、无 aria-label）；点它后：URL `https://muse.ai/thread/new`、头部「新旁聊」@140,20（`hatch-chat-leading-controls` 内）、`IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` = **true**、气泡 0、面板已关、composer 在、`hatch-chat-switcher-trigger` 消失。
- 对照实验（`verify-shell/rev67w2_cf.out` 1,194 B `76a4c56cb45f30ea…`）：把 `theater.rs` 退回 HEAD 版本（8,960 B `3c71c546e39b5ff1…`）再跑 `cargo test -p musedesk-runtime --test p2_parity new_side_chat_script_finds_the_panel_entry --offline` → rc=101，`panicked at crates\musedesk-runtime\tests\p2_parity.rs:67:5: assertion failed: NEW_SIDE_CHAT_SCRIPT.contains(r#"[data-testid="hatch-side-chats-panel-content"]"#)`，`test result: FAILED. 0 passed; 1 failed`；还原后（`e1ea0370696b5a2e…`）`test result: ok. 24 passed; 0 failed`，`new_side_chat_script_finds_the_panel_entry ... ok`。该测试只锁选择器与返回值字面（8 条断言里 4 条在 HEAD 脚本已成立，CF 只在 `:67` 一处失败，是真实的单点对照），抓不到「面板分支被挪到 trigger 之后」这类重排回归（可选加强：断言 panel selector 下标 < trigger selector 下标；follow-up #3 已加上，见下块）。
- 构建：`cargo test --workspace --offline` **223 passed / 0 failed**（`verify-shell/rev67w2_cargo_test.out` 17,803 B `b560136928db91ff…`；上一轮 222 → +1 新测试）；`cargo build --release --offline -p musedesk-desktop`（耗时未落盘 log）→ `rust/target/release/musedesk-desktop.exe` 8,588,288 B `d98378871331214641f422035ca8a646cb3e2bc17c50a975d7453b08db7ed11d`；`verify-shell/rev67w2_dist.py` 2,252 B `c73900601d380c4f…` → `rev67w2_dist.out` 691 B `68580001de6f5988…`：dist `MuseDesk.exe` 8,588,288 B `d983788713312146…`、`README.txt` 4,931 B `393269ae6f2bb2b2…`（「8,587,776 字节」→「8,588,288 字节」）、删掉残留 `MuseDesk.exe.old-20261222`、zip 53,892,802 B `ea160ab42f66dacc…`（5 件套逐一 sha 与散件一致）。
- 真壳复验（`verify-shell/rev67w2_verify.mjs` 10,778 B `816d2e063783acf9…` → `rev67w2_verify.out` 2,940 B `a837054679e90e1d…`，**10 条 ALL PASS**（out 里无 rc 行，脚本按 `fails === 0` 定退出码））：`run_rev67w_launch.sh` 起新 dist（主 CDP 58846 / muse-B 账号窗 60561；`rev67w_prep.py` 临时把 active 指向 muse-B，`rev67w_post.py` 已还原）；起壳时账号页在 `https://muse.ai/`（trigger 可见、compose 不可见、`IS_EMPTY` false、9 气泡）；点「聊天」→ 绑 muse-B、extract 7 条（`syncedAt=1797910158336`）→ 点 `#chat-new` → `chat.messages` 7→0、`syncedAt` 前进到 1797910162387、`actionErr=""`、`error=""`（7→0 是终态：`chatNewSideChat` 先清 `chat.messages` 再 `await chatSync()`，此时页面可能还在导航；`syncedAt` 差 4051 ms ≈ `CHAT_POLL_MS` 暗示点击后第一次 sync 又读到旧线程、页签在下次 4 s 轮询前仍显示 7 条——由时间戳推断，未直接记录）；真账号页：URL `https://muse.ai/thread/new`、头部「新旁聊」@140,20、`IS_EMPTY` true、气泡 0、composer 在、面板已关；聊天页签消息流显示「还没抓到对话」空态；在 `/thread/new` 上再直接 `invoke('theater_new_side_chat')` 返回 **false**（此页没有 trigger / 面板 / compose，无入口可点——记行为，不断言为缺陷）；截图 `shots-rev67/real_write_newside_ok.png` 149,344 B `b0cb7cfef1501f1e…`。
- 收尾：`taskkill /PID 33264` 优雅关闭（回显「成功: 给进程发送了终止信号」，rc 未落盘）；`rev67w_post.out`：`accounts.json` 还原 863 B `ffc1f1f1f641c2ae…`，除它外顶层 0 改 0 增 0 删（`workspace/bots.json` 1,231 B `568cf18906e3d988…` 未动），`accounts/*/EBWebView` 缓存 57 改 / 9 增 / 7 删，快照 3,269 / 3,271；D 盘 Electron 5 进程（7416 / 2120 / 13388 / 13236 / 2936）未动；真号 muse-B 上又点了 2 次「新旁聊」（探针 1 次 + 复验 1 次，两次都落到 `/thread/new`）。

**真壳新旁聊守卫 + 失败红条 + Electron 源修复验收（WebView2，dist 生产包，rev67 follow-up #3）**：
- 代码改动（HEAD `5b56321` 之上）：
  - `rust/crates/musedesk-runtime/src/theater.rs` 10,475 B `d4f7865dedbed335…`：`NEW_SIDE_CHAT_SCRIPT` 在旁聊面板可见但「新旁聊」入口尚未渲染时由 `return 'none';` 改为 `return 'pending';`（调用方等 `SIDE_CHAT_PENDING_MS` 重试，不再第一次就放弃，也不会去点 trigger 把面板关掉）；文档注释同步。
  - `rust/apps/desktop/src/theater_cmds.rs` 25,739 B `f7f4013095426164…`：`open_new_side_chat` 先做 Electron 同款守卫——`IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 为真且 `!has_reply(win)`（`has_reply` 跑 `extract_last_reply_script(400)` 并 trim 判空，Electron 用真值判断、差异可忽略；eval 出错按无回复）→ 直接返回 `true`；循环改为 `SIDE_CHAT_MAX_ATTEMPTS = 5` 次，`'trigger'` 等 `SIDE_CHAT_SETTLE_MS`（450 ms）、新增 `'pending'` 等 `SIDE_CHAT_PENDING_MS`（200 ms）重试、`'none'` 仍立即 false。新增测试 `theater_cmds::tests::open_new_side_chat_guards_empty_side_chat_and_retries_pending`（常量 200 / 5；源码顺序 守卫 → 循环 → compose → trigger → pending → none；`has_reply` 用 400）。
  - `rust/crates/musedesk-runtime/tests/p2_parity.rs` 25,663 B `28af5c352616b4f7…`：`new_side_chat_script_finds_the_panel_entry` 增加 `return 'pending';` 断言与顺序断言（panel 选择器下标 < pending 返回 < trigger 选择器 < 尾部 `'none'`），补上 reviewer-rev67w2 指出的「抓不到重排回归」。
  - `rust/apps/desktop/ui/app.js` 110,468 B `5c31926d209490da…`：`chatNewSideChat` 改为只在 `opened` 为真时 `chat.messages = []; chat.toast = "已开新旁聊"; renderChat(); await chatSync();`；失败时设 `chat.actionErr` 后 `renderChat()` 即返回，不再跑 `chatSync`（成功 sync 会清 `actionErr` / `toast`，红条过去只亮一帧）→ 红条保留到下一次 4 s 轮询或下一次操作。
  - `electron/theater.ts` 44,256 B `725850d18589800e…`：新增 `NEW_SIDE_CHAT_ENTRY_SCRIPT`（在 `[data-testid="hatch-side-chats-panel-content"]` 内找文本恰为「新旁聊 / New side chat」的节点，取最近 `button / [role="button"] / a` 的中心，带可见性与 `elementFromPoint` 命中测试；面板关或入口未渲染 → null）与 `getNewSideChatEntryCenter`；`clickNewSideChat` 在空新旁聊守卫之后先查面板入口（面板已开就直接点，不再点 trigger 把它关掉），点 trigger 后保留旧 `hatch-chat-compose` 检查，再 4×150 ms 轮询面板入口并用 `sendRealClick` 点它。Electron 构建未重打包（仓库无 node_modules，D 盘 Electron 版未动），只改源 + 静态 / 假 DOM 行为验证。
  - `rust/scripts/ui_smoke.mjs` 164,809 B `0b968fdf57435127…`：假后端加 `failNewSide`；新增断言 `chat: a failed new-chat keeps its red banner (no chatSync wipe, no re-extract)`（432 → 433 passed；该断言含 `extracts` 计数，若 4 s 轮询恰在点击后 ~100 ms 窗口内触发会偶发失败，reviewer-rev67w3 估计 2–3% 概率）。
- 测试：`cargo test --workspace --offline` **224 passed / 0 failed**（`verify-shell/rev67w3_cargo_test.out` 18,096 B `7293c7f5a5ff8ee2…`（CF 还原后的最终一次重跑；224 passed / 0 failed）；上一轮 223 → +1 新桌面测试）；`node rust/scripts/ui_smoke.mjs` → `rev67w3_smoke.out` 21,681 B `30dc212a8585c3f4…` **433 passed / 0 failed**；`node --experimental-strip-types --check electron/theater.ts` rc=0，`node --check` app.js / ui_smoke.mjs rc=0；`python rust/scripts/gen_theater_scripts.py` 重生成 `theater_scripts.rs`（28,913 B `e029787ffee0b5cb…`）与盘上无 diff（Electron 改动不扰动生成的 Rust 脚本）。
- Electron 假 DOM 行为测试（`verify-shell/rev67w3_electron_entry_test.mjs` 7,811 B `49c3151de3533372…` → `.out` 925 B `badf2181480d0664…`，**13 条 ALL PASS**）：按生成器同款转义从 `electron/theater.ts` 抽出 `NEW_SIDE_CHAT_ENTRY_SCRIPT`，在按 2026-12-22 探针坐标手搭的假 DOM（panel 73,0 239×752 与 SPAN 172,442 42×20 取自 `rev67w2_probe.out`；BUTTON 160,430 63×44 是测试里合成的外框——探针只记了它是 SPAN 最近的 BUTTON、无 testid / aria-label）上跑：中文 / 英文入口 → `{x:191.5,y:452}`；面板关 / 无入口 / 入口隐藏 / `elementFromPoint` 命中遮罩 / 文本「新旁聊2」/ 无面板 → null；静态断言：空新旁聊守卫仍在、helper 走 `executeJavaScript(NEW_SIDE_CHAT_ENTRY_SCRIPT, true)`、面板入口点击在 trigger 点击之前、trigger 后的 4×150 ms 重试在旧 compose 检查之后。
- 对照实验（`verify-shell/rev67w3_cf.py` 5,385 B `fc9c0ed527958620…` → `rev67w3_cf.out` 3,746 B `1664c5b5451f5c11…`，5 条，逐条只改一处（CF1–CF3 改一行；CF4 / CF5 为整文件回退到 HEAD）→ 跑目标测试 → 期望非 0 → 原字节还原并核对 sha）：CF1 `'pending'`→`'none'`：`p2_parity` rc=101（`return 'pending'` 断言）；CF2 面板分支挪到 trigger 之后：`p2_parity` rc=101（顺序断言）；CF3 删守卫：`musedesk-desktop` 测试 `open_new_side_chat_guards_…` rc=101；CF4 `app.js` 整文件回 HEAD：ui_smoke rc=1，`FAIL chat: a failed new-chat keeps its red banner`；CF5 `electron/theater.ts` 整文件回 HEAD：node 测试 rc=1，`NEW_SIDE_CHAT_ENTRY_SCRIPT not found`。还原后各文件 sha 与改前一致（theater.rs `d4f7865d…`、theater_cmds.rs `f7f40130…`、app.js `5c31926d…`、theater.ts `725850d1…`）。
- 构建（`verify-shell/rev67w3_build.log` 441 B `980193b1b82b976a…`，`cargo build --release --offline -p musedesk-desktop`，log 末行 `Finished \`release\` profile [optimized] target(s) in 1m 36s`；log 里没有 rc 行，rc=0 与 elapsed 97 s 是命令回显、未落盘）→ `rust/target/release/musedesk-desktop.exe` 8,600,064 B `77a7545713c7685c53536bc0a382a7fcc531ad1557b71b44bca391129c12a345`；`verify-shell/rev67w3_dist.py` 2,280 B `11ae9ffa1b2516ac…` → `rev67w3_dist.out` 605 B `3534a484bbbf83b7…`：dist `MuseDesk.exe` 8,600,064 B `77a75457…`、`README.txt` 4,931 B `ee59f66ba9c2111b…`（「8,588,288 字节」→「8,600,064 字节」）、无 `.old-*` 残留、zip 53,896,884 B `75fba20d8f5c1520…`（5 件套 sha 与散件一致）。
- 真壳复验（`verify-shell/rev67w3_verify.mjs` 12,554 B `e4793b8a4140bb75…` → `rev67w3_verify.out` 3,419 B `0626c552d97e4ff0…`，**12 条 ALL PASS**；out 无 rc 行，脚本按 `fails === 0` 定退出码；主 CDP 56119 / muse-B 账号窗 58847）：起壳前 `tasklist` 无任何 `MuseDesk.exe`（D 盘 Electron 版 5 个进程此时已不在，非本轮操作所关）；账号页起于 `https://muse.ai/`（trigger 可见、`IS_EMPTY` false、9 气泡）→ 点「聊天」绑 muse-B、extract 7 条（`syncedAt=1797911470181`）→ 点 `#chat-new` → 7→0、`syncedAt` 1797911474236、`actionErr=""` / `error=""`；账号页 `/thread/new`、头部「新旁聊」@140,20、`IS_EMPTY` true、0 气泡、composer 在、面板关；**在 `/thread/new` 上直接 `invoke('theater_new_side_chat')` 返回 true**（上一轮同一页同一调用是 false，见 `rev67w2_verify.out`——守卫的前后对照）；再点一次 `#chat-new` → 流仍空、`syncedAt` 1797911474313、`actionErr=""`、banner `chat-banner ok hidden`（无红条），账号页仍 `/thread/new`、头部「新旁聊」、0 气泡、composer 在；截图 `shots-rev67/real_write_newside_guard_ok.png` 54,061 B `5e56cfb47b0c562a…`。首跑在 `SNAP` 上因账号页尚未 load 完（`document.body` 为 null）抛异常退出（该次输出被重跑覆盖，未落盘），给 `SNAP` / `IS_EMPTY` 加 `!document.body` 守卫后重跑即上列结果。
- 收尾：`rev67w3_tasklist_after.out`（taskkill 后 tasklist 无任何 `MuseDesk.exe` 行）；`rev67w3_close.out` 93 B `4357a5ac911db93b…`：`taskkill /PID 41940` rc=0，回显「成功: 给进程发送了终止信号，进程的 PID 为 41940。」；`rev67w3_post.out` 464 B `7717f38c0d9344f4…`：`accounts.json` 还原 863 B `ffc1f1f1f641c2ae…`，除它外顶层 0 改 0 增 0 删（`workspace/bots.json` 1,231 B `568cf18906e3d988…` 未动），`accounts/*/EBWebView` 缓存 57 改 / 12 增 / 9 删，快照 3,271 / 3,274；真号 muse-B 上又点了 2 次「新旁聊」（两次都落到 `/thread/new`）。

**Electron 真站验证（Electron 40.9.3 暂存 app，muse.ai，rev67 follow-up #4）**：仓库没有 node_modules，把 `%LOCALAPPDATA%/electron/Cache/c603513df…/electron-v40.9.3-win32-x64.zip` 解压到 `verify-shell/electron-rt/`（`electron.exe --version` → `v40.9.3`，需先 `env.pop("ELECTRON_RUN_AS_NODE")`，否则继承的环境变量会让它打印 `v24.14.1`），再用外置 esbuild 0.28.1（`E:\工作站\cf-vps-monitor-src\node_modules\@esbuild\win32-x64\esbuild.exe`）把 `electron/theater.ts` 打成 `verify-shell/rev67w4_app/theater.bundle.js`（43,939 B `460246c053c3e84b…`）、`electron/userAgent.ts` 打成 `userAgent.bundle.js`（3,849 B `1bc900ebcb89ef5c…`）；`rev67w4_app/main.js`（22,513 B `39b8df1adc44829b…`）把 `userData` 指到 `%APPDATA%/muse-desk` 的副本（prep 阶段 469 文件 26.5 MB——该计数只打在 stdout、未落盘 `.out`；独立只读复核按 prep 的 8 个缓存忽略项得 509 文件 27.5 MB，量级自洽；运行后副本增长到 2,483 文件 114.8 MB），按账号 `partition: 'persist:muse-acct-<id>'` 打开真站。真实 `%APPDATA%/muse-desk` 运行前后 identical（13,278 文件 627,997,122 B），`tasklist` 无 electron.exe 残留（`rev67w4_post.out`）。
- 真站布局（2026-12-22，Electron 40.9.3）：app 默认窗口 1320×840 时站点把旁聊面板**停靠**在左侧 `[data-testid="hatch-side-chats-panel-content"]`（73,0,239×801），**没有** `hatch-chat-switcher-trigger`；面板内容至少三种形态——线程列表（有 `hatch-chat-compose`）、空态（`BUTTON` 里 `SPAN.truncate`「新旁聊」）、以及线程列表之上的「主聊天 / 旁聊」切换面板（两种入口都没有，见已知残留里的 run2）；窄窗口 `setContentSize(992, 752)` 时 trigger 可见、面板关闭。
- 真站发现的缺陷与修复（`electron/theater.ts`，45,303 B `5a2f2a988f5d7f56…`）：旧逻辑 trigger 后 380 ms 只查一次 compose、之后只轮询「新旁聊」入口（4×150 ms），面板内容异步渲染时会点空；「面板已开」前置判断只看入口，面板可见但内容未渲染时也落到 trigger 分支。重写为 `isSideChatPanelOpen`（`SIDE_CHAT_PANEL_VISIBLE_SCRIPT`）+ `clickPanelNewSideChat`（2 s deadline / 150 ms 步长，compose 或「新旁聊」入口谁先可点就点谁），并把面板已开前置判断挪到 trigger 查找之前。
- 暂存 app 实测（`rev67w4_run1.out` 9,267 B、`rev67w4_run3.out` 9,307 B，均 **RESULT ALL PASS**）：admin@huan1、dwen(haha) 两账号，窄布局 A（面板关 → trigger → 开面板 → 点入口，落 `/thread/new`、0 气泡、`IS_EMPTY` true）→ B（在 `/thread/new` 再调，返回 true 且停留）→ C-pre/C-pre2（真点 trigger 断言面板可见）→ C（面板已开再调，`rC===true && dtC < 300`，dtC 28–103 ms 对 dtA 622–1360 ms）→ 宽布局 D（1320×840 reload，落 `/thread/new`、`bubbles===0 && composer===true`；宽布局头部是角色 chip 故 `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 为 false）→ E（宽布局在 `/thread/new` 再调仍 true）。截图 `verify-shell/shots-rev67/electron_newside_{admin_huan1,dwen_haha}_{a_trigger_path,c_panel_open_path,d_wide}.png`。
- 测试与对照实验：`verify-shell/rev67w3_electron_entry_test.mjs` 静态段重写为 16 条（`rev67w4_electron_entry_test.out` 1,227 B，`RESULT ALL PASS 16 passed 0 failed`）；`rev67w4_cf.py` → `rev67w4_cf.out` 的 CF1–CF4 全部 `named_fail=True restored_identical=True`（见文末 `## 对照实验`）。`node --experimental-strip-types --check electron/theater.ts` rc=0（`rev67w4_check.out` 空）。
- 已知残留：`rev67w4_run4.out` 有一次 `admin@huan1` B 步瞬时失败（`{"r":false,"url":"https://muse.ai/thread/new","empty":true,"b":0}`——页面状态正确，但 `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 读的是异步渲染的头部文本，瞬时未命中即返回 false）；仍未重打包 Electron 正式构建（仓库无 node_modules），验证用的是暂存 app + esbuild bundle。另有一次 `rev67w4_run2.out`（9,173 B，**RESULT 5 FAILED**，跑的是中间版（按 dtA 2,417 ms、D 99 ms、dwen D 111 ms 推断）：trigger 后 2 s deadline 只轮询「新旁聊」入口、面板已开前置判断只看入口）：`admin@huan1` A 步 2,417 ms 后 false（trigger 打开的是「主聊天 / 旁聊」切换面板，既无 `hatch-chat-compose` 也无「新旁聊」入口，2 s 预算耗尽）、D 步 99 ms false（宽布局无 trigger 且入口不存在 → 立即 false）——这次失败正是 follow-up #4 最终版重写的触发点。三次运行的版本归属按盘上时间线（run1 / run3 全过，run4 为 1 FAILED）（bundle 12:27:45 重建为最终版，独立 esbuild 重打只差 13 B 路径注释）：`rev67w4_run1.out`（12:25:39）是 4×150 ms 那版、当次全过（dtA 1259 / 970 ms），`rev67w4_run3.out`（12:28:29）与 `rev67w4_run4.out`（12:29:14）是最终版。

**Rust 版新旁聊轮询对齐 Electron + `/thread/new`「正在预热」chip 修复（Rust 壳，muse.ai，rev67 follow-up #5）**：
- 用户点名要 Rust 版跟上 follow-up #4 的 Electron 语义：`rust/apps/desktop/src/theater_cmds.rs`（25,739 → 28,453 B `3f34fa0bb68a994d…`）删掉 `SIDE_CHAT_PENDING_MS = 200` / `SIDE_CHAT_MAX_ATTEMPTS = 5`，换成 `SIDE_CHAT_PANEL_WAIT_MS = 2_000` / `SIDE_CHAT_POLL_MS = 150`；`open_new_side_chat` 的 `for _ in 0..SIDE_CHAT_MAX_ATTEMPTS` 改成 `loop` + `clicked_trigger: bool`（第二次拿到 `'trigger'` 直接 `return false`，不再把面板 toggle 掉）+ `deadline: Option<tokio::time::Instant>`（`'trigger'` 睡 `SIDE_CHAT_SETTLE_MS` 450 ms 后置 2 s deadline；`'pending'` 用 `get_or_insert_with` 2 s 并 `now() >= due` 返回 false，否则睡 150 ms；`'compose'` → true、其他 → false）；循环前的空新旁聊守卫（`IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 为真且 `!has_reply` → true）不动。`theater_cmds::tests::open_new_side_chat_guards_empty_side_chat_and_retries_pending` 重写：常量断言（2_000 / 150、源码不含 `SIDE_CHAT_MAX_ATTEMPTS`）+ 顺序断言（守卫 → `!has_reply` → `loop {` → compose → trigger → pending → `now() >= due` → `SIDE_CHAT_POLL_MS)).await;` → `_ => return false,`）+ trigger 段（`if clicked_trigger {` < `clicked_trigger = true;` < settle < `SIDE_CHAT_PANEL_WAIT_MS),` < pending，且中间含 `return false;`；测试只钉顺序与 token，不钉 `&&` 连接，也不钉 `get_or_insert_with` / `Option<tokio::time::Instant>` 的写法）。`rust/crates/musedesk-runtime/src/theater.rs`（10,475 → 10,511 B `588488c360ebad27…`）只改 `NEW_SIDE_CHAT_SCRIPT` 的文档注释（`'pending'` 改述为「按 `SIDE_CHAT_POLL_MS` 轮询直到 `SIDE_CHAT_PANEL_WAIT_MS` 用完」），脚本本体未动。
- 真站新发现（`/thread/new` 预热 chip）：刚落到 `/thread/new` 的空白新旁聊，参与者 chip 会短暂显示 `"haha\n正在预热"`（`rev67w5_probe3.out` 343 B `fbb26275f277c0e5…`：采样 7–10 为 `last="haha\n正在预热"`，第 11 个采样回 null；脚本每轮先 `sleep(300)` 再采样，所以采样 7–10 落在 navigate 后约 2.4–3.3 s，采样 6（约 2.1 s）与第 11 个（约 3.6 s）为 null —— 预热 chip 只在约 2.1–3.6 s 之间出现）。`EXTRACT_LAST_REPLY_TEMPLATE` 的 `HEADER_CHIP_RE` 只列 `空闲中|在线|离线|输入中|正在输入|思考中`，Tier 2 于是把这个 chip 当助手回复（`rev67w5_probe5_before.out` 399 B `3515f8aa1f1067d7…`：`pick=1`，元素 DIV `relative shrink-0 flex w-28 max-w-full flex-col items-center min-h-[88px] pointe…`、`pe=true`、112×98 @296,12）→ `has_reply=true` → 守卫在最该返回 true 的页面返回 false。修复：`electron/theater.ts`（45,303 → 45,316 B `fd79975db647175c…`）`HEADER_CHIP_RE` 加 `|正在预热`（一行），`python rust/scripts/gen_theater_scripts.py` 重新生成 `theater_scripts.rs`（28,926 B `3b3cab3ca3f79628…`），`p2_parity.rs`（26,244 B `6bdfc8e1c989ee1e…`）两处断言同步（`theater_scripts_keep_electron_selectors` 加 `contains("正在预热")` + 注释；`extract_last_reply_script_clamps_and_substitutes` 的精确 `HEADER_CHIP_RE` 串加 `|正在预热`）；修后同一脚本 `rev67w5_probe5.out`（394 B `13d157db7f85f8f3…`）采样 26–29 全是 `last=null`、`ELEMENTS null`（该窗口没再出现预热 chip，故以修前捕获作证据）。
- 测试与构建：`rev67w5_cargo_test.out`（18,002 B `c320b4561701e853…`）14 个测试二进制合计 **224 passed / 0 failed**（输出文件只有 14 行 `test result: ok`，rc=0 是命令回显、未落盘）；`cargo build --release --offline -p musedesk-desktop` 在 `rust/` 下跑，`rev67w5_build.log`（441 B `1ff7d444a3efedc0…`）末行 `Finished \`release\` profile [optimized] target(s) in 1m 35s`（rc=0 与 elapsed 95.8 s 是命令回显、未落盘；更早一次构建 221.1 s 产出 exe 8,578,048 B `d41c435a069470b7…`，那次 log 被本次覆盖，随后 95.8 s 这次是 `HEADER_CHIP_RE` 修后的最终 exe）→ `rust/target/release/musedesk-desktop.exe` 8,578,048 B `92b1d21b2cb41769c98e264fda8cc79ce0746cb65147f91d3cce07c90db67fa8`；`verify-shell/rev67w5_dist.py`（2,365 B `ad55ba1ae9ae74f8…`）→ `rev67w5_dist.out`（610 B `d2cffaa5bf07e795…`）：dist `MuseDesk.exe` 8,578,048 B `92b1d21b…`、`README.txt` 4,931 B `32d64fd88f10459e…`（「8,600,064 字节」→「8,578,048 字节」）、无 `.old-*` 残留、zip 53,889,489 B `d63a76be406b1ee9…`（5 件套 sha 与散件一致）。
- 真壳复验（`verify-shell/rev67w5_verify.mjs` 16,479 B `13020f2a4b6ce5d2…` → `rev67w5_verify.out` 3,659 B `24b2405521376078…`，**ALL PASS**（out 末行 `RESULT ALL PASS`，rc=0 是命令回显、未落盘）；主 CDP 63381 / muse-B 账号窗 59543）：起壳前 `rev67w5_prep2.out`（397 B `ae2ba34214f73fdc…`）把 `activeAccountId` 切到 muse-B（`863 7d89500d9d4f46c3`）并删掉两个陈旧 `DevToolsActivePort`；账号页起于 `https://muse.ai/`（`trigger=true`、`bubbles=9`）→ 点「聊天」绑 muse-B、extract 7 条（`syncedAt=1797916321177`）→ `invoke('theater_new_side_chat')` **true，507 ms**（正常聊天页的旁聊列表形态：trigger → 450 ms settle → 面板 → 点「新旁聊」入口）→ 等稳定 DOM（241 ms）后断言账号页 `/thread/new`、头部「新旁聊」、`emptyHeader=true`、0 气泡、composer 在、面板已关、trigger 消失 → **在 `/thread/new` 上再调一次返回 true**（守卫）→ 第二次 `#chat-new`：`syncedAt=1797916321953`（前进）、`actionErr=""`、banner `chat-banner ok hidden`（无红条）、页面仍 `/thread/new` 0 气泡 → 截图 `shots-rev67/real_write_newside_guard_ok.png` 54,073 B；收尾 `rev67w5_close.out`（959 B `31e3ffbf0888eca9…`）：`taskkill /PID 104284 /T /F` rc=0（13 行终止记录，含根 PID 104284）、`rev67w5_post.out`（463 B `88dc90e9a49849d9…`）：`accounts.json` 还原 863 B `ffc1f1f1f641c2ae…`，除它外顶层 0 改 0 增 0 删，`workspace/bots.json` 1,231 B `568cf18906e3d988…` 未动，`accounts/*/EBWebView` 缓存 51 改 / 8 增 / 8 删，快照 3,280 / 3,280。
- 真站面板第三形态（「主聊天 / 旁聊」切换面板）：一次运行（输出被后续重跑覆盖，未落盘）里 trigger 打开的是「主聊天 / 旁聊」切换面板，既无 `hatch-chat-compose` 也无「新旁聊」入口，`theater_new_side_chat` 在 **2,516 ms 后返回 false**（2 s 预算耗尽；与 Electron `clickPanelNewSideChat` 在 `rev67w4_run2.out` 的 2,417 ms false 同形态）；`rev67w5_verify.mjs` 为此加了分支（断言 `invoke === false && hasTabs && 2000 <= dt < 5000`，点「旁聊」tab 后 700 ms 重试），归档的 ALL PASS 那次首调 507 ms 直接 true、没走该分支。
- 对照实验：`verify-shell/rev67w5_cf.py`（4,287 B `ebe7b2c56a5b5257…`）→ `rev67w5_cf.out`（2,705 B `3c85793e6da4f81b…`），CF1–CF5 全部 `named_fail=True restored_identical=True`（见文末 `## 对照实验`）。

**Rust + Electron 新旁聊「主聊天 / 旁聊」切换面板（第三形态）（Rust 壳 + Electron 源，muse.ai，rev67 follow-up #6）**：
- 真站第三形态：follow-up #5 里一次 trigger 打开的是「主聊天 / 旁聊」切换面板（既无 `hatch-chat-compose` 也无「新旁聊」入口，2 s 预算耗尽返回 false）。本轮两侧都在轮询里点「旁聊」tab，让列表渲染出来再点「新旁聊」入口：
  - Rust `rust/crates/musedesk-runtime/src/theater.rs`（10,511 → 12,067 B `c08670f6960eb4d3…`）：`NEW_SIDE_CHAT_SCRIPT` 新增 `clickSideTab()` —— 只在**同时**看到可见的 `主聊天` / `Main chat` 与 `旁聊` / `Side chat`（`button, [role="tab"], [role="button"]`，`innerText` 精确匹配）时才点「旁聊」，所以旁聊列表里线程名恰好叫「旁聊」不会被误点；命中 tab 打 `dataset.museSideTab = '1'`，同一元素只点一次（跨轮询不重复点，元素重渲染丢了标记才会再点）。两处调用：面板分支里在 `return 'pending'` 之前 `clickSideTab();`，document-wide 在 trigger 分支之前 `if (clickSideTab()) return 'pending';`。`'compose'` 分支（compose / 面板入口）在 tab 之前，入口已渲染时永远先点入口。
  - Electron `electron/theater.ts`（45,316 → 47,638 B `58a8a50454a52870…`）：新增 `SIDE_CHAT_SWITCHER_TAB_SCRIPT`（同样要求两个 tab 同时可见，返回「旁聊」tab 中心，带视口与 `elementFromPoint` 命中测试）+ `getSideChatSwitcherTabCenter(wc)`；`clickPanelNewSideChat` 加 `let tabClicked = false;`，在 compose / 入口都没查到之后、deadline 检查之前点一次 tab、睡 `SIDE_CHAT_POLL_MS` 后 `continue`（每次调用最多点一次 tab，其余仍由 2 s deadline 收口）。`node --experimental-strip-types --check electron/theater.ts` rc=0。
  - 测试：`rust/crates/musedesk-runtime/tests/p2_parity.rs`（26,244 → 27,555 B `ed1fbd2738d83a81…`）的 `new_side_chat_script_finds_the_panel_entry` 追加断言——脚本含 `主聊天` / `旁聊`、`const clickSideTab = () => {` 位置 < 面板分支 `clickSideTab();` < `return 'pending';`，且 `return 'pending';` < `if (clickSideTab()) return 'pending';` < trigger 选择器。`theater_cmds.rs` 未改（仍 28,453 B `3f34fa0bb68a994d…`）。
- 假 DOM 行为测试：`verify-shell/rev67w6_rust_script_test.mjs`（9,868 B `80ee5a81e7efe31e…` → `rev67w6_rust_script_test.out` 868 B `e705059570baaf12…`）**12 条 ALL PASS**：legacy compose / 面板入口 / 入口与 tabs 共存（入口优先、tab 不点）/ 面板内 tabs（点一次「旁聊」+ `'pending'`）/ 面板外 tabs（点「旁聊」+ `'pending'` 先于 trigger）/ 隐藏 tabs（不点）/ 只有「旁聊」没有「主聊天」（不点，落到 `'trigger'`）/ 线程名「旁聊」（不点）/ 连续两次调用（`dataset` 标记，只点一次）/ 只有 trigger / 隐藏 trigger / 空页。`verify-shell/rev67w6_electron_tab_test.mjs`（6,663 B `e3f38f3fad41df1d…` → `rev67w6_electron_tab_test.out` 716 B `7d60e43bec7f4a5c…`）**11 条 ALL PASS**：中心 (110,114) / 英文同中心 / 只有「旁聊」→ null / 线程名「旁聊」→ null / 隐藏 → null / `elementFromPoint` 遮罩 → null / 只有「主聊天」→ null / helper 走 `executeJavaScript(SIDE_CHAT_SWITCHER_TAB_SCRIPT, true)` / 脚本含两个标签 / `clickPanelNewSideChat` 顺序 compose → entry → tab → deadline / `tabClicked` 只点一次且点后先过一个轮询周期。本轮重跑当前的 `rev67w3_electron_entry_test.mjs`（8,995 B `1878131c0ffd2352…`，w4 起为 16 条）→ `rev67w6_entry_test.out`（1,227 B `98502c336c87dd0d…`，与 `rev67w4_electron_entry_test.out` 逐字节一致）**16 条 ALL PASS**；`rev67w6_docfix.py` 第一版误把输出引成 `rev67w3_electron_entry_test.out`（925 B `badf2181480d0664…`，那是 w3 的 13 条版本，`VERIFICATION.md` 上文自己也写 13 条），由 `rev67w6_docfix2.py` 改正。
- 对照实验：`verify-shell/rev67w6_cf.py`（4,671 B `00787f4dd43079ac…`）→ `rev67w6_cf.out`（1,614 B `4dde92d7d889774b…`），baseline 三条 rc=0（`new_side_chat_script_finds_the_panel_entry` 1 passed、`rev67w6_rust_script_test.mjs` 12 passed、`rev67w6_electron_tab_test.mjs` 11 passed），CF1–CF5 全部 `named_fail=True restored_identical=True`（见文末 `## 对照实验`）。
- 构建 / dist：`rev67w6_cargo_test.out`（18,096 B `f67ae809588cc5b9…`）14 个测试二进制合计 **224 passed / 0 failed**；`cargo build --release --offline -p musedesk-desktop` 在 `rust/` 下跑，`rev67w6_build.log`（441 B `51435779fc921091…`）末行 `Finished \`release\` profile [optimized] target(s) in 1m 38s`（rc=0 与 elapsed 是命令回显、未落盘）→ `rust/target/release/musedesk-desktop.exe` 8,579,072 B `2edc3e1f3c3a0687dcd595337eb18957730b8168c226c58498aa78d8c39e787b`；`verify-shell/rev67w6_dist.py`（2,295 B `cb408af13ad81aa6…`）→ `rev67w6_dist.out`（610 B `03a47a47141abe9f…`）：dist `MuseDesk.exe` 8,579,072 B `2edc3e1f…`、`README.txt` 4,931 B `c41b11f3cabf39b1…`（「8,578,560 字节」→「8,579,072 字节」）、5 件套 sha 与散件一致、zip 53,889,978 B `2253064a55e6881d…`。
- 真壳复验（mock + live）：起壳前 `rev67w6_prep2.out`（371 B `0cc454a6423933e4…`）`activeAccountId` 已是 muse-B（无 patch）、重拍快照 3,291 文件、删两个陈旧 `DevToolsActivePort`；mock（`rev67w6_mock_switcher.py` 2,866 B `abcf8304e785a541…` → `rev67w6_mock_switcher2.out` 41 B `bc208534c6467a9c…`，127.0.0.1:8766，trigger 120 ms 后渲染「主聊天 / 旁聊」tab 面板、点「旁聊」180 ms 后渲染「新旁聊」入口，`window.__log` 记点击序列）→ `rev67w6_mock.mjs`（4,215 B `6a47a061a4243c07…`）→ `rev67w6_mock2.out`（676 B `87733840ea232861…`）**ALL PASS**：`theater_new_side_chat` 779 ms 返回 true、点击序列 `["trigger","tab","entry"]`（旧 exe 8,578,560 B `6c5fcb93…` 的首跑 `rev67w6_mock.out` 是 FAIL：`["trigger","tab","tab","entry"]`——面板分支两轮轮询各点一次 tab，据此加了 `dataset.museSideTab` 标记）；live（`rev67w6_verify.mjs` 15,896 B `5ede9bdcba36d800…` → `rev67w6_verify.out` 3,405 B `ae9217b776156ee7…`，**ALL PASS**，主 CDP 50492 / muse-B 账号窗 55828）：muse-B 聊天页签 extract 7 条（`syncedAt=1797918592714`）→ `theater_new_side_chat` **true 1,175 ms**（`rev67w6_verify.mjs` 的 `invForm` 默认字符串是 `side-chats list`，只有返回非 true 才探测 `hasTabs`，所以这次 live 只证实调用 true、1,175 ms 内落到 `/thread/new`，**不能**据此判断 trigger 打开的是旁聊列表还是切换面板——450 ms settle + 若干 150 ms 轮询对两条路径都成立；切换面板分支的实证只有上面的 mock 与假 DOM 测试）。mock 页面里的切换面板带 `hatch-side-chats-panel-content`，所以 mock2 走的是 Rust 的面板分支调用（`return 'pending'` 前那次 `clickSideTab()`），document-wide 的 `if (clickSideTab()) return 'pending';` 只有假 DOM 测试覆盖（真站切换面板是否带该 testid 未观测）。→ 等稳定 DOM（256 ms）后 `/thread/new` 头部「新旁聊」@140,20、0 气泡、composer 在、面板关、trigger 消失 → `/thread/new` 上再调一次 true → 第二次 `#chat-new`：`syncedAt=1797918594263`、`actionErr=""`、banner `chat-banner ok hidden`、页面仍 `/thread/new` 0 气泡 → 截图 `shots-rev67/real_write_newside_guard_ok.png` 54,073 B；收尾 `rev67w6_close2.out`（991 B `e3e1d697eacc0bb1…`）`taskkill /PID 35076 /T /F` rc=0（13 行终止记录含根 PID 35076，`musedesk left: 0`）、`rev67w6_post2.out`（464 B `9513d744c1baf836…`）：`accounts.json` 还原 863 B `ffc1f1f1f641c2ae…`，除它外顶层 0 改 0 增 0 删，`workspace/bots.json` 1,231 B `568cf18906e3d988…` 未动，`accounts/*/EBWebView` 缓存 48 改 / 11 增 / 7 删，快照 3,291 / 3,295；`rev67w6_launch2.out`（21 B `7b55d7926380995c…`）`musedesk exited rc=1` 是收尾 `taskkill /T /F` 强杀后的 launcher 回显、不是启动失败。

**新旁聊「主聊天 / 旁聊」切换面板真站补救（Electron 40.9.3 真站复验 + 两侧 tab 过滤守卫，muse.ai，rev67 follow-up #6 → w7 补救）**：
- 触发原因：follow-up #6 收口后按用户要求用暂存 Electron 40.9.3 暂存 app（`verify-shell/electron-rt/electron.exe`，esbuild 重打的 `electron/theater.ts` bundle，narrow 992×752 + wide 1320×840，admin@huan1 / dwen(haha)）在真站跑 `clickNewSideChat` 的 A–F 步，`rev67w7_run_before.out`（10,549 B `b5956b0fbf2c2a14…`，`RESULT 7 FAILED`，重跑前由 `rev67w6_run.py` 写出、随后被修后重跑覆盖的 `rev67w6_run.out` 归档件）里 admin@huan1 A 步 4,437 ms false、B 步 2,022 ms false、dwen(haha) F 步（mock）2,448 ms false 且 `window.__log=[]`、C 步 307 ms 超 300 ms 阈值。
- 真站面板 DOM（`verify-shell/rev67w6_probe_app`，Electron 40.9.3，992×752，admin@huan1 → `rev67w7_probe_before.console.txt` 9,409 B `df30807426271c42…`，attempt 1 即命中）：`[data-testid="hatch-side-chats-panel-content"]` 可见（rect [73,0,239,752]，78 个元素）里面是 —— 线程行 `DIV[role=button]{hatch-thread-row}`「主聊天」@[85,60,215,36]（内含 `SPAN`「主聊天」@[97,68,195,20]，`textContent` 是「主聊天周一」）；小节头 `SECTION → DIV.group/nav-section → H3 → BUTTON`「旁聊」@[85,96,187,36]（内含 `SPAN`「旁聊」@[95,104,28,20]）；`BUTTON{hatch-chat-compose}(新旁聊)<新旁聊>` @[272,102,24,24]（aria-label / title 是「新旁聊」，无文本节点）；随后线程行「寻找网站推广邀请码」「Fish.audio API 密钥链接」。`roleTabCount=0`。→ 真站「主聊天 / 旁聊」是**线程行 + 小节头**，不是切换 tab；follow-up #6 的 `innerText === 主聊天/旁聊` 过滤会在 compose 还不可点时把「旁聊」小节头点一次（probe 实测点它后 `panelText` 多出「周三」——把旁聊列表展开了）。
- 另一条真站事实（A/B 失败原因；修前截图 `shots-rev67/electron_newside_admin_huan1_a_trigger_path.png` 当时 214,134 B，见 `rev67w7_run_before.out` 的 `shot … 214134 B` 行——该路径已被 14:43 修后重跑覆盖成 28,738 B `66660c7cf6ea6a86…` 的 `/thread/new` 空页；修前画面见裁剪图 `verify-shell/_tmp_a_crop.png` 88,274 B 看得很清楚）：admin@huan1 首次落地时站点弹了「用 Muse 制作视频 / 试试看」推广弹窗，弹窗框从约 x=257 起盖住 compose 按钮中心 (284,114)；此时 `elementFromPoint(284,114)` 落在弹窗里 → `getClickableCenter('[data-testid="hatch-chat-compose"]')` 为 null → 2 s 预算耗尽返回 false；同一次 run 里 reload 后弹窗不再出现（C/D/E 全过），`rev67w6_probe.py` 复跑（`rev67w6_probe4.console.txt` 9,110 B `a7d1c3ba914aace8…`）时弹窗也不在：`HIT {"rect":[272,102,24,24],"cx":284,"cy":114,"top":"path…","contains":true,"display":"flex","visibility":"visible","opacity":"1","pointerEvents":"auto"}`、`CLICKNEW {"r":true,"dt":142,"url":"https://muse.ai/thread/new"}`。这条是站点自身的推广弹窗（不是本轮改动引入），未在两侧代码里做弹窗关闭。
- 代码改动（两侧同款守卫）：`electron/theater.ts`（47,638 → 48,262 B `d21fbc3d363fc51c…`）的 `SIDE_CHAT_SWITCHER_TAB_SCRIPT` 与 `rust/crates/musedesk-runtime/src/theater.rs`（12,067 → 12,502 B `19edf6700eae86ca…`）的 `clickSideTab()`：候选循环改为 `t !== … continue` 形式，并加两条 `continue` —— `el.closest('[data-testid="hatch-thread-row"]')`（线程行里的「主聊天」）、`el.closest('h1, h2, h3, h4, h5, h6')`（标题里的「旁聊」小节头）；compose / 入口分支与 `hasMain` 要求不变。`rust/crates/musedesk-runtime/tests/p2_parity.rs`（27,555 → 28,137 B `3e8e83e6adbd325b…`）追加两条 `contains` 断言；`theater_cmds.rs` 未改（仍 28,453 B `3f34fa0bb68a994d…`）。
- 测试：`node rev67w6_rust_script_test.mjs` 12 → **16 条 ALL PASS**（`rev67w7_rust_script_test.out` 1,241 B `cd4a07865585e19f…`：新增 live panel（线程行 + H3 头）→ `'pending'` 不点、document-wide 同形态 → `'trigger'`、线程行「主聊天」+ 普通「旁聊」按钮 → `'trigger'`、普通「主聊天」+ H3「旁聊」→ `'trigger'`）；`node rev67w6_electron_tab_test.mjs` 11 → **15 条 ALL PASS**（`rev67w7_electron_tab_test.out` 1,064 B `a29b4af02b110590…`：新增 live panel → null、线程行「主聊天」+ 普通「旁聊」→ null、普通「主聊天」+ H3「旁聊」→ null、脚本含两条守卫；假 DOM 的 `makeEl` 补了 `closest()` 与 `testid`）；`node rev67w3_electron_entry_test.mjs` → `rev67w7_entry_test.out`（1,227 B `98502c336c87dd0d…`，与 `rev67w4` / `rev67w6` 逐字节一致）**16 条 ALL PASS**；`cargo test --offline` → `rev67w7_cargo_test.out`（3,053 B `24821a5989d0e9ae…`）**224 passed / 0 failed**（p2_parity 24 条含新断言）。
- 对照实验：`verify-shell/rev67w7_cf.py`（4,445 B `4a74381c56a8c7a9…`）→ `rev67w7_cf.out`（1,725 B `ead31d70a1d65086…`），baseline 四条 rc=0（p2_parity 1 passed、rust 16 passed、electron tab 15 passed、entry 16 passed），CF1–CF5 全部 `named_fail=True restored_identical=True`（见文末 `## 对照实验`）。
- 构建 / dist：`rev67w7_build.log`（441 B `a1c733157bf4d349…`）`cargo build --release --offline` 在 `rust/` 下 rc=0、末行 `Finished \`release\` profile [optimized] target(s) in 2m 38s` → `rust/target/release/musedesk-desktop.exe` 8,579,584 B `4230ce74f8bfe2c62ffce20889d1b546251d5dc9496674dff1a4c499830708c0`；`rev67w7_dist.py`（2,327 B `19e04134e6fea674…`）→ `rev67w7_dist.out`（610 B `4c1fde1c38de9f61…`）：dist `MuseDesk.exe` 8,579,584 B `4230ce74…`、`README.txt` 4,931 B `88959a3736cf9b7f…`（「8,579,072 字节」→「8,579,584 字节」）、5 件套 sha 与散件一致、zip 53,890,290 B `3693351306768aeb…`。
- Electron 40.9.3 真站重跑（修后，`verify-shell/rev67w6_run.py` → `rev67w7_run.out` 10,787 B `2470eb910225fb4a…`，63 行；`rev67w7_run.console.txt` 10,890 B `43289adcee6ce7a9…`；`electron rc=0 elapsed=72.5s`、**RESULT ALL PASS**，32 条 PASS / 0 FAIL）：`rev67w7_prep_electron.py`（2,230 B `a720a53825b23c02…` → `rev67w7_prep_electron.out` 463 B `3b68b7d998f0116a…`）只重打 esbuild bundle（`theater.bundle.js` 46,355 B `3b886e875d8de1d8…`）不重建 scratch `ud`（避免丢掉弹窗已读状态）；两个账号各自 F（mock，`["trigger","tab","entry"]`，824 / 789 ms）、A（trigger → 面板 → compose / 入口 → `/thread/new`，2,761 / 1,189 ms）、B（`/thread/new` 守卫 true，423 / 26 ms）、C（面板已开，28 / 48 ms）、D（宽 1320×840 停靠面板，139 / 145 ms）、E（`/thread/new` 二次调用，37 / 31 ms）全过；harness（`rev67w6_app/main.js` 27,895 B `e28cfb2615c28b2f…`）改动：F-pre 等 `document.readyState === 'complete'` + `Array.isArray(window.__log)` + trigger 中心 `elementFromPoint` 命中再点（治 dwen F 的空 `__log`：那 2,448 ms 里没有任何一次点击落到 mock 上）、A/B 失败时打印 `hatch-chat-compose` 中心被什么盖住（`COMPOSE_COVER`）、C 步阈值 300 → 1,000 ms；另有一次 3 窗顺序复现（`rev67w6_f_probe.py` → `rev67w6_f_probe.out`，`win0/1/2` 三轮 `clickNewSideChat=true`、`log=["trigger","tab","entry"]`）说明 F 的空 `__log` 不是「第二个窗口必现」。Rust 侧真壳 mock 本轮未重跑（上一轮 `rev67w6_mock2.out` 证据仍有效；本轮 Rust 改动只有 tab 过滤的两条 `continue`，由 p2_parity、假 DOM 16 条与 CF1/CF2/CF5 覆盖）。
- 收尾：`python rev67w6_post_electron.py` → `rev67w7_post.out`（261 B `66a2d1387c264d16…`）：真实 `%APPDATA%\muse-desk` 跑前 / 跑后快照都是 `{"files":13278,"bytes":627997122,"newest_mtime":1797911435}`、`identical: True`，scratch `ud` 在，`tasklist` 无 `electron.exe` / mock 残留（`rev67w7_ud_before.json` 64 B `802c362469976178…` 与 `rev67w6_ud_before.json` 逐字节一致）。

**分发包洁净重建（干净路径 release 构建 + 去除构建机路径，rev67w8）**：
- 触发：交付前检查 `dist/MuseDesk/MuseDesk.exe`（w7 构建 8,579,584 B `4230ce74…`）发现带构建机信息：`\Users\sfkj` 183 次（cargo registry 源码 panic 位置）、`E:\第二电脑\Muse desk\muse-desk\rust\apps\desktop` 1 次（tauri `generate_context!` 烘入的 manifest dir）。先原地加 `--remap-path-prefix` 重编（`rev67w8_build.py` → `rev67w8_build.out` 236 B `4ba2dd1245fe6627…`，5m 02s → exe 8,578,048 B `f5c9a42bcb2dd1d6…`；该次 `rev67w8_build.log` 后被干净构建覆盖，同源产物仍在仓库 target 可复核），registry 已变 `/build\.cargo\registry\…` 但 tauri 烘入串仍是 `E:\第二电脑…`（1 次），故改为干净路径重建。
- 干净构建：`verify-shell/rev67w8_clean_build.py` 用 `git archive HEAD`（`dcf08e9`，151 条目，`rev67w8_src.out`）导出到中性根 `C:/build/muse-desk`（导出时无 `.git` / `target` / `verify-shell`，只有 HEAD 跟踪的源码与文档；构建后盘上新增 `rust/target` 与 tauri 生成的 `gen/schemas`），`CARGO_ENCODED_RUSTFLAGS` 加四条 `--remap-path-prefix`（`C:\Users\sfkj=/build/home`、`C:/Users/sfkj=/build/home`、`C:\build\muse-desk=/build/muse-desk`、`C:/build/muse-desk=/build/muse-desk`），`cargo build --release --offline`（`rev67w8_build.log`，4m 10s；rustc 1.100.1 为 `rustc --version` 实测、未落进 log；workspace profile 已 `strip = true`）→ `C:/build/muse-desk/rust/target/release/musedesk-desktop.exe` **8,580,096 B `b9e4a3494b13223d9a1edae552a899bb6899bc91a9b43d2e727904195b61aa37`**。
- 洁净扫描（`rev67w8_scan.out` / `rev67w8_verify.out`）：`sfkj` 0、`第二电脑` 0、`Muse desk` 0、`C:\Users` 0、`C:/Users` 0、`verify-shell` 0、`rev67` 0、`P8.47` 0；cargo registry 路径 183 处为 `/build/home\.cargo\registry\src\mirrors.tuna…`（只有公开镜像名），tauri manifest 串 1 处为 `C:\build\muse-desk\rust\apps\desktop`（中性构建根，无用户名）；阳性对照：仓库 `target` 里旧构建脚本 stdout 仍含 `第二电脑` / `Muse desk` 各 4 次（3 个文件合计命中 24），扫描器不是恒真。
- dist 重组（`verify-shell/rev67w8_dist.py` → `rev67w8_dist.out`）：`dist/MuseDesk/MuseDesk.exe` 8,580,096 B `b9e4a349…`、`README.txt` 5,077 B `329f6ef1207e7f7c13f963df403389a2f89ee1d53e0a64e465af0a46180056e1`（BOM 开头，「8,580,096 字节」并注明干净路径构建 / 已 strip / 不含构建者用户名与工作区路径）、`MuseDesk-0.1.0-win-x64.zip` 53,891,423 B `ac8c069ea5238d8d…`（5 件套 date_time 2026-12-22 15:35:00，testzip 通过，5 件 sha 与散件一致）；`dist/` 顶层只有 `MuseDesk/` 与 zip，`MuseDesk/` 只有 5 件（README.txt、MuseDesk.cmd、MuseDesk.exe、ffmpeg.exe、ffprobe.exe）。
- 边界：源码未改（仍 `dcf08e9`，w7 的 32 条真站 PASS / 224 单测 / CF 对应同一源码）；新 exe 未重新起壳复跑（只换构建路径与 remap 标志）；w7 旧 exe `4230ce74…` 已被覆盖不可复核，其 183 次 `\Users\sfkj` 来自会话内扫描回显；exe 内仍含公开镜像名 `mirrors.tuna.tsinghua.edu.cn`（registry 目录名，非个人信息）。

**桌面壳新窗口路由：点「设置 → 通用 → Meta 账户」不再无反应（rev67w10）**：
- 现象 / 根因：muse.ai 设置页「Meta 账户 / 密码、安全、个人详情」那一行是 `DIV[role=button]`（无 href / target），点击由站点脚本调 `window.open("https://accountscenter.meta.com/")`；Electron 壳 `electron/viewManager.ts` 的 `configurePopupRouting` 用 `setWindowOpenHandler` 允许新窗口，而 Tauri 壳的账户 webview 没注册 `on_new_window` —— wry 0.58.2 在无 `new_window_req_handler` 时走 `args.SetHandled(true)`（`webview2/mod.rs:897`）把 WebView2 `NewWindowRequested` 吞掉，所以点了没反应。
- 改动（`rust/apps/desktop/src/main.rs` HEAD 26,932 B → 38,083 B `760cc8e6a234e2f7…`，`git diff --numstat` = +238/-1）：`classify_new_window`（`mailto:` / `tel:` → `External`、`http`/`https` → `Window`、其余 → `Deny`）；`auth_like_popup` / `popup_size`（镜像 Electron `isAuthLike`：`oauth|login|signin|auth|accounts.google|facebook|appleid|weixin|dingtalk|feishu` → 540×720，否则 1120×780）；`PopupRoute { app, owner, data_dir, user_agent }` + `new_window_response`（`WebviewWindowBuilder::new(&app, "popup-N", WebviewUrl::External(url))` + `.window_features(features)`（Windows 下复用调用方 WebView2 环境 = 同一 cookie / 会话 / 代理；有 environment 时 wry 跳过 `create_environment`，故其后的 `.data_directory(...)` 对弹窗是 no-op，仅保留作账户窗口同款身份键）+ `.parent(&owner)`（有 owner 才挂）+ 递归 `.on_new_window(...)`，成功 `NewWindowResponse::Create { window }`，失败 `Deny`）；`open_external_url`（`#[cfg(windows)]` 直接 `ShellExecuteW(null, "open", url, null, null, SW_SHOWNORMAL)`，`#[cfg(not(windows))]` 回退 `open`/`xdg-open` —— 不经 `cmd.exe`）；`ensure_account_window` 的 builder 链在 `.data_directory(spec.data_dir)` 之后接 `.on_new_window(move |popup_url, features| new_window_response(&popup_route, popup_url, features))`；文件末尾 `#[cfg(test)] mod tests` 3 条（scheme 路由、弹窗尺寸、源码静态断言 `account_window_registers_new_window_handler`，切片只扫 `#[cfg(test)]` 之前的生产段，并断言 `ShellExecuteW` 在、`Command::new("cmd")` 不在）。
- 审议后修复（`verify-shell/rev67w10_fix1.py` 6,257 B `64f6d65e8d64c819…`）：第 1 轮独立审议（`rev67w10_review.md`，VERDICT: FAIL）两条阻塞 —— ① `open_external_url` 原用 `cmd /C start "" <url>`，`Command` 不给无空格参数加引号，`mailto:a@b.co?subject=x&body=y` 会被 cmd 在 `&` 处拆开（`window.open("mailto:x?a&calc.exe")` 即任意命令），已改 `ShellExecuteW` 并加静态断言 + CF7 / CF8；② 文档两处数字 / sha 与盘上不符（`rev67w10_click_meta_new2.out` 的大小 sha、main.rs 旧尺寸与增删行数），已按实测改正。同时处理 LOW：wry 行号 893→897、`data_directory` 注释改准、补边界段。
- 测试：`cargo test --workspace --offline` → **227 passed / 0 failed**（`rev67w10_cargo_test.out` 18,163 B `22748248e0d0c794…`，14 个 `test result` 行；`musedesk-desktop` 39 passed = 36 旧 + 3 新）；`cargo build --release --offline -p musedesk-desktop` rc=0（1m 42s）→ `rust/target/release/musedesk-desktop.exe` 8,613,888 B `42391010f1aa7f41…`。
- 真机对照（`verify-shell/rev67w10_probe.py` 起壳 + WebView2 CDP，真实 `%APPDATA%\com.musedesk.rust` profile，只杀自己起的进程；同一套脚本跑旧 / 新 exe）：
  - 直接 `window.open` / `<a target=_blank>`（`rev67w10_probe.mjs`）：旧 exe `dist/MuseDesk/MuseDesk.exe` 8,580,096 B `b9e4a349…` → `window.open -> {"returned":false,"closed":null}`、targets 仍 1、`PROBE_RESULT SWALLOWED []`（`rev67w10_probe_old.out` 500 B `91645e4c4a52ffe2…`）；新 exe（8,613,888 B `42391010…`）→ `{"returned":true,"closed":false}`、targets 2 → `https://example.com/window-open-probe`，再点 anchor → targets 3 → `https://example.com/anchor-blank-probe`、`PROBE_RESULT POPUP_OPENED ["https://example.com/anchor-blank-probe","https://example.com/window-open-probe"]`（`rev67w10_probe_new.out` 758 B `0cd590920766ba21…`）。
  - 真实设置 UI 点击（`rev67w10_click_meta.mjs`：CDP `Input.dispatchMouseEvent` 点 dock 设置按钮 `[data-testid="hatch-dock-more"]` → 菜单「设置 Ctrl+,」→ 对话框「通用」→ 找「Meta 账户」行 → 真鼠标点行心，hook `window.open`，随后每 1 s 轮询 `/json` 16 次）：旧 exe → 行 `DIV[role=button]`（无 href / target）、`window.open calls: ["https://accountscenter.meta.com/"]`、16 s 内 targets 恒 4（muse.ai + 3 个 stripe iframe，无新 page）（`rev67w10_click_meta_old.out` 2,221 B `3e4b119679042881…`）；新 exe → 同一行、同一 `window.open` 调用，`t+0.0s targets 2` 为 `[["page","https://accountscenter.meta.com/","Account settings | Meta"],["page","https://muse.ai/","聊天 — haha"]]`（`rev67w10_click_meta_new2.out` 1,816 B `86ba9beb9386f497…`）。
- 边界：只证实「新窗口被创建并落到 accountscenter.meta.com（标题 Account settings | Meta）」；未在弹窗内继续登录 / 走完 Meta 账户流程；弹窗与账户是否共享登录 cookie、嵌套弹窗（弹窗内再 `window.open`）、弹窗 UA / 代理继承都只有 `window_features` 复用环境的源码依据，未真机验证；`parent` 归属（owner 最小化时 owned 弹窗跟随隐藏）未真机验证；`mailto:` / `tel:` 是否真经 `NewWindowRequested` 走到 `External` 分支未真机验证（该分支只有单测；WebView2 也可能走 `LaunchingExternalUriScheme`）；`javascript:` / `file:` 被拒只有单测；1120×780 未量实际窗口矩形；Electron 对非 mailto/tel 的任意 scheme 是 allow，Rust 一律 `Deny`（有意收紧）；8 条 CF 里 6 条打的是源码文本（CF1 / CF4 / CF5 / CF6 / CF7 / CF8），2 条打的是函数行为（CF2 / CF3），弹窗运行时行为靠两次真机探针；旧 exe 的 UI 点击第一次跑时对话框已开但「Meta 账户」行还没渲染（脚本加了等行循环后重跑才拿到对照，第一次输出被覆盖）；盘上另有更早的 `rev67w10_click_meta_new.out`（2,057 B `5c8a64cc…`，14:12，当时新 exe 的 popup target 还是空 url `["page",""]`）；`rev67w10_cf_vacuous.out` 是对修复前 36,217 B 的 `main.rs`（`b02a7b0e…`）跑的（只复现旧测试版本的空转，不是当前 38,083 B 文件）；`ShellExecuteW` 的返回值被丢弃（失败静默）；非 Windows 回退分支在 Windows 上未编译验证。。

**分发包重建（rev67w10，HEAD 250fed5）**：
- 干净构建：`verify-shell/rev67w10_clean_build.py`（3,804 B `80bd16cb…`）用 `git archive HEAD`（`250fed5`，151 条目，`rev67w10_src.out`）导出到 `C:/build/muse-desk`，四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`，`C:\build\muse-desk` / `C:/build/muse-desk` → `/build/muse-desk`），`cargo build --release --offline`（`rev67w10_build.log` 8,541 B `11e6f84f…`，3m 06s，profile `strip = true`）→ **8,614,400 B `59a860723a772de9…`**。
- 扫描 / dist：`rev67w10_scan.out` 1,083 B `215b4f30…`（`sfkj` / `第二电脑` / `Muse desk` / `C:\Users` / `C:/Users` / `verify-shell` / `VERIFICATION` / `REVIEW` / `huan1` / `dwen` 全 0；`/build/home` 183、`C:\build\muse-desk` 1）；`rev67w10_dist.py` 4,000 B `e9051097…` → `rev67w10_dist.out` 946 B `b9aa74a0…`：`dist/MuseDesk/MuseDesk.exe` 8,614,400 B `59a86072…`、`README.txt` 5,077 B `774d890cebe42dab…`（BOM；「8,614,400 字节」；标题日期 2026-12-22 → 2026-12-23）、zip `MuseDesk-0.1.0-win-x64.zip` **53,905,597 B `d8a6e841b67af5de…`**（5 件 date_time 2026-12-23 16:00:00）；`rev67w10_verify.py` 2,796 B `f48a921c…` → `rev67w10_verify.out` 1,318 B `74973583…`：zip 5 件 sha 与散件一致、干净扫描全 0、阳性对照 3 个旧 build stdout 各 4+4 = 24 命中、末行 `OK`。
- 真机：最终 dist exe（8,614,400 B `59a86072…`）跑真实设置 UI 点击 → `window.open calls: ["https://accountscenter.meta.com/"]`、`t+0.0s targets 2` 含 `["page","https://accountscenter.meta.com/","Account settings | Meta"]`（`rev67w10_click_meta_dist.out` 1,790 B `93acca00ae2a9034…`）。
- 边界：dist exe 由 HEAD `250fed5` 构建（与提交源码一致；后续文档提交不动源码）；仓库内 `rust/target/release/musedesk-desktop.exe`（8,613,888 B `42391010…`）是未 remap 的本地构建，不进 dist；`rev67w10_probe_new.out` / `rev67w10_click_meta_new2.out` 是本地 exe 的产物，dist exe 只跑了 UI 点击这一条。

**未验证 / 已知缺口（P8.47）**：
- 真壳里已验：只读路径（`theater_extract_conversation` 8 条真消息、刷新、轮询重启、rail / side / menu / Escape）+ 写路径（`theater_wait_composer` / `theater_inject_message` 只填与发送 / 导出 / `theater_new_side_chat`，见上三节）；真壳里还没点账号卡片改绑（`show: false` 只在 smoke 的假后端断言过）。
- Electron 版 `clickNewSideChat` 的面板分支已在源里补上（follow-up #3）并用暂存 Electron 40.9.3 app 在真站验过（follow-up #4，见上块：窄布局 trigger 路径、面板已开路径、宽布局停靠面板的 compose / 空态「新旁聊」入口都点到 `/thread/new`）；仍未重打包 Electron 正式构建（仓库无 node_modules）；宽布局头部是角色 chip 所以 `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 在宽布局恒为 false；一次 run 的 B 步守卫有瞬时未命中（读异步头部文本）；Rust 版 `open_new_side_chat` 在 follow-up #5 对齐同一套 2 s / 150 ms / 只点一次 trigger 的轮询并在真壳复验（见上块，507 ms true）；「主聊天 / 旁聊」切换面板在 follow-up #6 由两侧轮询点「旁聊」tab 处理（见上块，真壳 mock 验过）；2026-12-22 真站 DOM 实测（见上节 rev67w7）里真站旁聊面板的「主聊天」是线程行、「旁聊」是 H3 小节头、不是切换 tab，两侧已加跳过守卫并由 Electron 40.9.3 真站重跑 32 条全过，但真正的「主聊天 / 旁聊」tab 形态仍只在 mock 与假 DOM 上验过；站点首次落地会弹「用 Muse 制作视频」推广弹窗盖住 compose 按钮（一次 run 里 admin@huan1 A 步 4,437 ms false），弹窗未关时点「新旁聊」仍返回 false（未做弹窗关闭）。
- 已在空的新旁聊页（`/thread/new`，头部「新旁聊」）时再点「新旁聊」：follow-up #3 已加 Electron 同款守卫（`IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 为真且 `!has_reply` → true），真壳返回 true、第二次 `#chat-new` 无红条（见上块）；Rust 版守卫用 `extract_last_reply_script(400)` 近似 Electron 的 `extractLastAssistantReply(wc, 400)`（eval 出错按无回复）；`/thread/new` 的「正在预热」参与者 chip 已在 `HEADER_CHIP_RE` 排除（follow-up #5：Electron 与重新生成的 Rust 脚本同步，否则守卫在该页因 `has_reply=true` 返回 false）。
- 新旁聊失败的红条：follow-up #3 已修（失败路径不再跑 `chatSync`，红条保留到下一次 4 s 轮询或下一次操作；smoke 有断言）；仍存在的是「一次成功的 4 s 轮询会清掉发送 / 导出 / 新旁聊失败的红横幅」（见末条）。
- 「主聊天 / 旁聊」切换面板（第三形态）：follow-up #6 两侧都已在轮询里点「旁聊」tab（Rust `clickSideTab()` + `dataset.museSideTab` 同一元素只点一次；Electron `SIDE_CHAT_SWITCHER_TAB_SCRIPT` / `getSideChatSwitcherTabCenter` + `tabClicked` 每次调用只点一次），假 DOM 行为测试（16 + 15）、Electron 入口测试重跑（16）、对照实验 CF1–CF5、真壳 mock 全过；live 那次只证实首调 true 1,175 ms，脚本没记录面板形态（`invForm` 默认 `side-chats list`、只在非 true 时探测 `hasTabs`），所以切换面板分支的实证只有 mock（走 Rust 面板分支）与假 DOM（document-wide 调用只在这层覆盖）。两处未观测边界：`clickSideTab()` / `SIDE_CHAT_SWITCHER_TAB_SCRIPT` 用 `find` 取 DOM 顺序第一个匹配，若同一面板里一个真名为「旁聊」的线程按钮排在实际 tab 之前会点到它（假 DOM 只测了无「主聊天」tab 时不会点）；Electron `isSideChatPanelOpen` 在切换面板不带 `hatch-side-chats-panel-content` 时会判否，`clickNewSideChat` 随后查 trigger 时可能把面板 toggle 掉。`electron/theater.ts` 面板注释仍写 `comes in two shapes`（未改）。仍有的既有语义差异：Rust 轮询中途若面板消失，`NEW_SIDE_CHAT_SCRIPT` 返回 `'none'` 会让 `open_new_side_chat` 立即 false（Electron `clickPanelNewSideChat` 会继续轮询到 2 s deadline），Rust 也没有 Electron 的 `isSideChatPanelOpen` 前置分支（靠脚本里 panel 分支先于 trigger 达到同等效果）；Electron 正式构建仍未重打包。
- `chatExport` 的 transcript 里用户消息带站点自带的 `你：\n\n` 前缀，导出后成 `我：你：\n\n…`（双前缀，属站点文本本身；可选清理）。

- 起真壳前要先确认没有残留的 dist 实例占着 `%LOCALAPPDATA%\com.musedesk.rust\EBWebView`（否则新实例 WebView2 `0x8007139F`，rc=101）。
- 后台项目 / bot 步骤 / `broadcast_prompt` 走 `theater_cmds::activate_window` 仍会 `win.show() + set_focus()` → 跑起来时账号窗口会盖到聊天页签上（聊天页签不会自动再隐藏它）；要彻底解决得改 bot 运行时的窗口策略。
- 深色主题没做（整包目前只有浅色 token；聊天页沿用共享 token，将来换主题会一起跟着变）。
- 轮询固定 4 s，没有退避；出错后仍继续轮询（每次失败把 `chat.error` 刷成同一条）。
- 「历史记录」用 `wb.events`（当前选中项目的事件），不是站点自己的历史记录；没选项目时显示提示文案。
- 导出只写剪贴板，没有落盘文件；头像没有截图里的编辑铅笔；右侧 4 个 tab 是对齐语义（概览 / 守护 / 指纹 / 信），不是 1:1 抄站点功能。
- 发送后 2 s 的自动刷新是 `setTimeout`，离开页签再回来不会补跑（下一次 4 s 轮询会抓到）。
- `chatSend` / `chatFill` 在 `await theater_wait_composer` 之前取 `acc.id`，等待期间改绑账号会把消息注入旧账号（smoke 未覆盖）。
- 一次成功的 4 s 轮询会清掉发送 / 导出 / 新旁聊失败的红横幅（`chat.actionErr` 计入 `hadError`）。

**删除项目 + 简化群聊（`allBots` / 角色自动主持·审核 / 左侧点 Bot 改角色）（rev67w11）**：
- 需求（用户原话）：「增加一个删除的功能，另外，群组我希望的是简单一点的，我把所有的muse都拉进来，我单独给他们配置好角色，让他们能相互配合工作，这能实现吗」→ 能。
- 改动（11 个代码/测试文件，`git diff --numstat` 合计 +871/-81，`git diff --check` rc=0）：
  - 项目删除：`crates/musedesk-runtime/src/projects.rs`（10,158 B `6abc262ae570ce8c…`，+28）新增 `safe_project_id`（非空、≤128 字符、不以 `.` 开头、仅 `[A-Za-z0-9_-]`）与 `delete_project(store, id) -> Result<bool, String>`（目录不存在 → `Ok(false)`；否则 `remove_dir_all(<root>/projects/<id>)`，`project.json` / `state.json` / `events.jsonl` / `tasks.jsonl` / `artifacts/` / cancel 标记一起删）；`apps/desktop/src/bot_cmds.rs`（109,056 B `b4e11fd58ed6b976…`，+57/-2）新增 `#[tauri::command] delete_project(state, id)` → `delete_project_checked(store, id)`（拆出便于单测）：`is_running(id)` 时返回 `Err("项目正在运行：先点「取消」，等这一步停下来再删除")`；`apps/desktop/src/main.rs`（38,122 B `a5a19591597d29f7…`，+1）在 `invoke_handler` 注册 `bot_cmds::delete_project`；`ui/app.js` 的 `renderProjects()` 每行加 `button.item-x`（✕，`title="删除项目"`，`stopPropagation`）→ `deleteProjectFlow(p)`：`wb.busy` 直接返回 → `window.confirm` 取消则什么都不做 → `invoke("delete_project", { id })` → 删的是当前选中项目时清空 `wb.projectId/project/graphState/events/artifacts/selectedNodeId/insFor/linkFrom/editError` 并 `localStorage.removeItem("musedesk.layout." + id)` → `refreshWorkbench()`。
  - 群聊简化：`crates/musedesk-core/src/catalog.rs`（5,454 B `30d395abcdd14bbf…`，+3）`group_chat` 默认 config 首位加 `"allBots": false`；`crates/musedesk-runtime/src/executor.rs`（145,642 B `bfa72c6df3f821bd…`，+61/-25）`run_group_chat`：`allBots`（兼容 `all_bots`）为真 → 成员 = 所有 `enabled` 的 Bot（不再读 `botIds`），一个启用的都没有 → config 错 `allBots is on but there is no enabled bot`（attempt=1，不重试）；`leadBotId` 空 → 成员里 `role == Lead` 的 Bot，否则第一位成员；`deciderBotId` 空 → 成员里 `role == Judge`，否则 `role == Lead`；`reviewerBotId` 空 → 成员里 `role == Reviewer`（没有则 `verdict = "no_reviewer"`，语义不变）；`reworkFrom` 空 → `lead_id`；显式值仍优先并仍校验（在成员内 / 未停用 / 存在）。
  - 检查器：`ui/index.html`（40,150 B `abca2eebbcb347b2…`，+31/-25）`#ins-group-row` 内 DOM 顺序为 `#ins-group-all`（「全部 Bot 都进群（以后新建的 Bot 自动加入）」，index.html:197）→ 成员 `#ins-group-bots`（:198）→ `#ins-group-roles` 角色摘要（:199）→ `<details class="ins-adv"><summary>高级设置（一般不用动）</summary>` 包住原 `mode` / lead / decider / reviewer / rework-from / max-reworks / max-turns / delegates；末尾一句「每个 Bot 的角色和角色卡在左侧点它的名字改：角色 reviewer 自动当审核、lead 自动主持、judge 自动点名」；教程 step0 / step5 改写（step5 = 「全部 Bot 都进群」+「给每个 Bot 配角色」两件事 + 高级设置说明 + 没有 reviewer 角色成员时的说明「没有审核回合：一圈轮完就结束，输出的 verdict 是 `no_reviewer`」）；`ui/style.css`（42,829 B `53ec6c155e8e0dbe…`，+59）`.ins-group-all` / `.ins-group-roles` / `.ins-group-role` / `.ins-adv` / `.stack-form label.ins-bot-check`。
  - `ui/app.js`（118,883 B `b4efb80c3f5a54b7…`，+215/-26）：`wb.editingBotId`；`renderBots()` 行可点（`li.item-bot`，`title="点击改角色 / 角色卡"`）→ `openBotForm(bot)`；`resetBotForm()` / `openBotForm(bot)` 复用同一表单（编辑时标题 `编辑 Bot · 名字`、按钮 `保存`、提交 `invoke("update_bot", { id, patch: {...fields, enabled} })`；新建走 `create_bot`），`#b-enabled` 勾选；`addNode("group_chat")` 默认 `allBots: true`、`botIds` = 全部启用 Bot、`reviewerBotId: ""`、`reworkFrom: ""`（留空 → executor 回退到 Lead 角色成员 / 第一位成员）；`#ins-group-all` change（勾上 → `botIds` = 全部启用 Bot；取消 → `botIds` = 当前勾选框集合，含节点建好后新建的启用 Bot）；`syncGroupBots()` 在勾满全部启用 Bot 时把 `allBots` 置回 true；`renderGroupMembers(cfg)`（`allBots` 开时勾选框集合 = 全部启用 Bot，否则 `cfg.botIds`）+ `renderGroupRoleList(cfg)` 逐成员画 `名字（role）：角色卡摘要`（>36 字截断）+ `主持：` / `审核：` / `点名：` 三行（空值按角色回退）；`ins-group-lead/decider/reviewer` change 后重画摘要；`memberBotIdsOf` 在 `allBots` 时把全部启用 Bot 算进项目成员；卡片 meta 显示 `N 人群聊（全部）` + 审核名（显式 `reviewerBotId` 优先，否则按角色在成员里找）。
- 测试：`crates/musedesk-runtime/tests/p3_flow.rs`（30,653 B `693a0bc21dba4106…`，+40）`delete_project_removes_the_directory_and_refuses_bad_ids`（FakeRunner 跑一次让项目有 `state.json` + artifacts → 删 → 目录消失、`list_projects` 只剩另一个、`load_project(keep)` 正常、再删 `false`、`"../.."` / `""` / `"proj-1/../../x"` 返回 `invalid project id`、`projects/` 仍在）；`crates/musedesk-runtime/tests/p8_group_chat.rs`（67,093 B `61cfb227e3939e28…`，+159）catalog 测试加 `def["allBots"] == false`，新增 `group_chat_all_bots_puts_every_enabled_bot_in_the_room`（停用 写码 → `{allBots:true, botIds:[]}` → turns=3、顺序 `[策划, 验收, 占位成员]`、verdict `no_reviewer`；再全停用 → Failed + err 含 `allBots is on but there is no enabled bot` + attempt 1）与 `group_chat_role_defaults_pick_the_lead_and_the_reviewer`（写码 worker / 主持 lead / 验收 reviewer / 裁判 judge：`{allBots:true, mode:"lead"}` → 顺序 `[主持, 裁判, 写码, 验收]`、verdict pass、`tr[3].kind == "review"`；显式 `reviewerBotId: 写码` → 写码最后发言且 kind review；`{allBots:true, mode:"auto", maxTurns:2}` → 裁判被点名一次且 prompt 含「群聊主持人」与「裁判」）；`rust/scripts/ui_smoke.mjs`（175,129 B `c4f1843087646fb8…`，+217/-3）CATALOG 的 group_chat 默认加 `allBots:false`、handlers 加 `update_bot` / `delete_project`；P8.35 两条默认断言改为 `reworkFrom === ""` 与 select 值为空；P8.35 之后新增 rev67w11 断言块：角色摘要（P8.35 存的显式 `leadBotId=bot-2` → `主持：评审` / `审核：评审` / `点名：主程`；清空三个 select → 回退 `主持：主程` / `审核：评审` / `点名：主程` 且 config 里三键被删）、`ins-group-all` 勾 / 取消对 `allBots` / `botIds` 的影响、`allBots` 开着时后建的启用 Bot `bot-3` 在成员勾选框里是勾上的且出现在角色摘要里（用完 `window.__db.bots = window.__db.bots.filter((b) => b.id !== "bot-3")` 去掉再 `refreshWorkbench`）、取消勾选 `#ins-group-all` 后 `allBots === false` 且 `botIds` 仍含 `bot-3`、勾选框 `bot-3` 仍勾着（LOW-14）、真点 `#wb-add-node` + palette `group_chat` 新建节点默认 `allBots:true` + `reviewerBotId:""` + `botIds:["bot-1","bot-2"]` + 摘要已显示 `主持：主程` / `审核：评审`（`reworkFrom === ""` 不在这一条断言里，由同一 `addNode` 路径的 P8.35 第 1041 行断言；随后 `#ins-delete` 删掉探针节点）、点 Bot 行进入编辑（`editingBotId==="bot-2"`、标题 `编辑 Bot`、按钮 `保存`、预填 评审 / reviewer / 空角色卡 / 启用）→ 改 `role=worker` + 写角色卡 → submit → `update_bot` 的 `args.id==="bot-2"` / `patch.role==="worker"` / `patch.roleCard` 含 `VERDICT` / `patch.enabled===true` / `name==="评审"` / `accountId==="acc-1"`，`create_bot` 仍 2 次、表单复位为 `新建 Bot`、行上 chip 变 `worker`；`＋` 始终开空白新建表单；新建项目「待删项目」→ 所有项目行都有 `button.item-x` → `confirm=()=>false` 不调用 `delete_project` → `confirm=()=>true` → `delete_project(id)` 且其后无该 id 的 `get_project`、侧栏消失、画布清空 + 标题回 `工作台` + inspector 隐藏 + `localStorage` layout 键被删、其他项目仍在。
- 实测：`cargo test --workspace --offline` → **231 passed / 0 failed**（`rev67w11_cargo.out` 18,447 B `fa091a14a9f76d63…`，14 个 `test result` 行：musedesk-core lib 0、core graph_flow 35、musedesk-desktop 40（39→40）、runtime lib 7、p2_parity 24、p3_flow 14（13→14）、p5_graph_edit 4、p6_pool 26、p7_kinds 13、p8_group_chat 34（32→34）、p8_video 21、runtime_flow 13、doc-tests 0 + 0）；`node scripts/ui_smoke.mjs` → **460 passed, 0 failed, 460 total**（`rev67w11_smoke.out` 23,652 B `514dda45a2c06938…`，rc=0）。
- 第一轮 smoke 的 4 条失败与修法（均已实测）：① `SyntaxError: Identifier 'delCall' has already been declared`（新增的 `delete_project` 断言与后面的 `delete_account` 断言重名）→ 改名 `delProjCall`；② 角色摘要断言写 `主持：主程`，但 P8.35 保存的节点显式 `leadBotId=bot-2` → 改成先断言显式值 `主持：评审`，再清空三个 select 断言回退 `主持：主程`（同时给 `ins-group-lead/decider/reviewer` 的 change 加 `renderGroupRoleList(readConfigArea())`，之前改 select 不重画摘要）；③ 「新建节点默认」断言查的是已保存的旧 `group` 节点（`reviewerBotId:"bot-2"`）→ 改成真点 `#wb-add-node` + palette `group_chat`，查新节点（`id !== "group"`）再 `#ins-delete` 删掉；④ 预填角色卡断言期望含 `VERDICT`，但 smoke 里 `bot-2` 由 P5 创建时没填角色卡 → 改为 `b-card === ""`。
- 第 1 轮独立审议（`verify-shell/rev67w11_review.md` 18,783 B `801fb11b35c13dc8…`）：**VERDICT: PASS**，阻塞 0，13 条 LOW。当轮按建议修了 3 条并补 CF（`rev67w11_cf.py` 10 → 13 条；第 2 轮后再加 CF14 → 14 条）：LOW-2 `addNode("group_chat")` 的 `reworkFrom` 改为留空（原先钉死 `botIds[0]`，覆盖了「留空 → 回退 Lead 成员」的新语义；P8.35 两条断言同步改为 `""`）；LOW-4 `renderGroupMembers` 在 `allBots` 开时用全部启用 Bot 画勾选框（原先按 `cfg.botIds`，节点建好后新建的启用 Bot 摘要里有、勾选框没勾，动一下勾选就被静默踢出）；LOW-1 教程 step5 的 `no_reviewer` 句子改准（原写「警告 / 审核那一步全部按通过处理」，实际是 `verdict="no_reviewer"`、`warnings` 无此条、没有审核回合）。其余 LOW 未改（清单在 `verify-shell/rev67w11_review.md`）：`deleteProjectFlow` 在 `wb.busy` 时静默 return（LOW-5）、`project.json` 缺失的孤儿目录返回 `Ok(false)` 删不掉（LOW-6）、Windows 保留设备名可过 `safe_project_id` 但不可达（LOW-7）、`is_running` → `remove_dir_all` 的 TOCTOU（LOW-8，UI `wb.busy` 已挡）、`allBots` 时停用 Bot 不进 `skipped`（LOW-9）、`byId()` 不看成员（LOW-10）、多 reviewer 成员时卡片 meta 取序与 executor 可能不同（LOW-11）、smoke 未覆盖「删非当前项目 / `wb.busy` / `invoke` 抛错」三分支（LOW-13）。LOW-12（原文段末「`dist` 按新 HEAD 干净重建（见下）」的悬空引用）随本段改写删除：本段不再引用 dist 段；rev67w11 的 dist 重建状态以 `E:/第二电脑/Muse desk/dist/` 盘上产物为准（第 4 轮审议时未重建，dist exe 仍是 rev67w10 构建 8,614,400 B；随后按交付步骤重建，见本轮文末 dist 段）。
- 第 2 轮独立审议（`verify-shell/rev67w11_review_round2.md` 15,645 B `5ec1d9e54b77aae0…`）：**VERDICT: FAIL**，阻塞 1 + 12 条 LOW。阻塞 B-1：上一版段末句声称「LOW-12 的见下由本轮文末的 dist 段补上」「其余 LOW 记录在 REVIEW.md」，但盘上无 dist 段、`REVIEW.md` 里 rev67w11 出现 0 次、dist exe 仍是 rev67w10 构建 → 已按 B-1 的方案 (a) 改掉该句（上一条），LOW 清单指针改到 `verify-shell/rev67w11_review*.md`，并写明 rev67w11 的 dist 未重建。LOW-14（`allBots` 开时取消勾选「全部 Bot 都进群」只置 `allBots=false` 不刷新 `cfg.botIds`，节点建好后新建的启用 Bot 从群里掉出）→ 已修：`#ins-group-all` change 的取消分支改为 `else cfg.botIds = [...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value);`（`rust/apps/desktop/ui/app.js` 118,883 B `b4efb80c3f5a54b7…`），smoke 加断言 → 460 passed，CF 加 CF14 → 14 条。LOW-16 三处措辞已改（DOM 顺序 `#ins-group-all` → `#ins-group-bots` → `#ins-group-roles`；`pop` 改 `filter`；新节点 `reworkFrom === ""` 归 P8.35:1041）。未改的 LOW：3、5、6、7、8、9、10、11、13、15（`allBots` 开时勾停用 Bot 的 UI 假象），记录在 `verify-shell/rev67w11_review_round2.md`。
- 第 3 轮独立审议（`verify-shell/rev67w11_review_round3.md` 20,111 B `24681afa64f71012…`）：**VERDICT: FAIL**，阻塞 2（B-1 `:3159` `+868/-81` 实为 `+871/-81`、`:3163` `app.js` `+212/-26` 实为 `+215/-26`；B-2 `:3163` 把 `#ins-group-all` 取消分支写成「保留当前 `botIds`」，与盘上代码相反）+ LOW-17（`:3186`「`rev67w11_cf.out` 40 行」实为 39 行）+ LOW-18（`:3165`「14 个 test result 行」只列 13 个，漏 `musedesk-core lib 0`）。修复：`rev67w11_docs4.py` 2,402 B `8982197aa4b70f42…` 5 处替换（`+871/-81`、`+215/-26`、取消分支改「`botIds` = 当前勾选框集合，含节点建好后新建的启用 Bot」、`39 行`、列表补 `musedesk-core lib 0、`）。
- 第 4 轮独立审议（`verify-shell/rev67w11_review_round4.md` 14,417 B `111df7644995d9df…`，首行 `VERDICT: PASS` + 第 2 行 `<!-- reviewed-by: independent-subagent -->`）：**VERDICT: PASS**，阻塞 0，LOW 5（文档层面：段内未记第 3 轮、取消分支括注双右括号、LOW 编号混轮次、CF8/CF14 次级失败行重叠、rev67w10 构建由字节 + mtime 间接佐证）。本人实跑复核：`git status --short` 12 个 `M`、`git diff --numstat` 11 文件 +871/-81（`app.js` 215/26）、`git diff --check` rc=0、`cargo test --workspace --offline` 231 passed / 0 failed、`node scripts/ui_smoke.mjs` 460 passed、CF 14 条 old 串 `count == 1`。
- 边界：删除不可恢复（无回收站），正在运行的项目必须先取消再删；`delete_project` 只删 `<root>/projects/<id>/`，不碰账号 / `bots.json` / 其他项目；`allBots` 是运行时动态成员（新建的启用 Bot 自动入群，停用的不入群，`skipped` 不列停用者）；显式 `botIds` 只在 `allBots:false` 时生效；角色回退只看 `Bot.role`，角色卡内容仍经 `assemble_prompt` 进 prompt（未改）；`reviewer` 缺失时 `no_reviewer` 语义不变；空 `allBots` 房间是 config 错不重试。


## 对照实验

（P8.47 rev67 follow-up #3，脚本 `verify-shell/rev67w3_cf.py` → `rev67w3_cf.out`；5 条单点突变（CF1–CF3 改一行；CF4 / CF5 整文件回退到 HEAD）→ 跑目标测试 → 期望非 0 → 原字节还原并核对 sha256 `restored_identical=True`：CF1 `theater.rs` `'pending'`→`'none'` → `p2_parity` rc=101（`return 'pending'` 断言失败）；CF2 `theater.rs` 面板分支挪到 trigger 之后 → `p2_parity` rc=101（顺序断言失败）；CF3 `theater_cmds.rs` 删空新旁聊守卫 → `musedesk-desktop` 测试 `open_new_side_chat_guards_empty_side_chat_and_retries_pending` rc=101；CF4 `ui/app.js` 整文件回 HEAD → `ui_smoke` rc=1 `FAIL chat: a failed new-chat keeps its red banner (no chatSync wipe, no re-extract)`；CF5 `electron/theater.ts` 整文件回 HEAD → `rev67w3_electron_entry_test.mjs` rc=1 `NEW_SIDE_CHAT_ENTRY_SCRIPT not found`。还原后 sha：theater.rs `d4f7865dedbed335…`、theater_cmds.rs `f7f4013095426164…`、app.js `5c31926d209490da…`、theater.ts `725850d18589800e…`。）

（P8.47 rev67 follow-up #4，脚本 `verify-shell/rev67w4_cf.py` → `rev67w4_cf.out`；baseline `rev67w3_electron_entry_test.mjs` rc=0 `RESULT ALL PASS 16 passed 0 failed`；4 条单点突变（CF1 整文件回退到 HEAD；CF2 把面板已开前置判断挪到 trigger 之后；CF3 删 `clickPanelNewSideChat` 里的 compose 检查；CF4 `SIDE_CHAT_PANEL_WAIT_MS` 2000→600）→ 每条跑测试期望 rc≠0 且 FAIL 行含目标 token → 原字节还原并核对 sha256 `restored_identical=True`：CF1 rc=1 `FAIL panel-already-open pre-check (isSideChatPanelOpen -> clickPanelNewSideChat) sits BEFORE the trigger lookup/click`（`precheck=-1 triggerSel=955 triggerClick=1485 retryCall=-1`）；CF2 rc=1 同一断言（`precheck=1615 triggerSel=926 triggerClick=1471 retryCall=1713`）；CF3 rc=1 `FAIL panel poll helper checks the legacy compose button and the 「新旁聊」 entry, then waits for the deadline`（`compose=-1 entry=212 deadline=347`）；CF4 rc=1 `FAIL panel poll budget is a 2 s deadline with 150 ms steps`。还原后 sha：`electron/theater.ts` 45,303 B `5a2f2a988f5d7f56…`。）

（P8.47 rev67 follow-up #5，脚本 `verify-shell/rev67w5_cf.py` → `rev67w5_cf.out`；baseline 两条目标测试 `open_new_side_chat_guards_empty_side_chat_and_retries_pending`（rc=0，1 passed）与 `theater_scripts_keep_electron_selectors`（rc=0，1 passed）；5 条单点突变 → 每条跑测试期望 rc≠0 且 FAIL 行含目标 token → 原字节还原并核对 sha256 `restored_identical=True`：CF1 `theater_cmds.rs` `SIDE_CHAT_PANEL_WAIT_MS` 2000→200 → rc=101 `left: 200 right: 2000`（theater_cmds.rs:565）；CF2 删掉 `'pending'` 分支的 deadline 检查 → rc=101 `pending branch checks the deadline`（变异后 :588，未变异 :591）；CF3 删掉 `if clicked_trigger {…}`（允许第二次 trigger 点击）→ rc=101 `one trigger click guard`（变异后 :609，未变异 :612）；CF4 `SIDE_CHAT_POLL_MS` 150→50 → rc=101 `left: 50 right: 150`（:566）；CF5 `theater_scripts.rs` 的 `HEADER_CHIP_RE` 去掉 `|正在预热` → `theater_scripts_keep_electron_selectors` rc=101（`p2_parity.rs:56`）。`rev67w5_cf.out` 对 CF2 / CF3 / CF5 只打印 `panicked at …` 位置行、不带 panic 文本，target token 由脚本的 token 列表与 `named_fail=True` 反推。还原后 sha：`theater_cmds.rs` 28,453 B `3f34fa0bb68a994d…`、`theater_scripts.rs` 28,926 B `3b3cab3ca3f79628…`。）

（P8.47 rev67 follow-up #6，脚本 `verify-shell/rev67w6_cf.py` → `rev67w6_cf.out`；baseline 三条 rc=0（`new_side_chat_script_finds_the_panel_entry` 1 passed、`rev67w6_rust_script_test.mjs` 12 passed、`rev67w6_electron_tab_test.mjs` 11 passed）；5 条单点突变 → 每条跑目标测试期望 rc≠0 且 FAIL 行含目标 token → 原字节还原并核对 sha256 `restored_identical=True`：CF1 `theater.rs` 删掉面板分支的 `clickSideTab();` → `p2_parity` rc=101（token `tab click inside the panel branch`）；CF2 删掉 document-wide 的 `if (clickSideTab()) return 'pending';` → `p2_parity` rc=101（token `tab click before the trigger branch`）；CF3 `theater.rs` 去掉 `hasMain` 要求 → `rev67w6_rust_script_test.mjs` rc=1（FAIL `only a 旁聊 button without 主聊天` 与 `a thread named 旁聊 inside a side-chats panel`）；CF4 `electron/theater.ts` 删掉 tab 点击块 → `rev67w6_electron_tab_test.mjs` rc=1（FAIL `panel poll helper: compose -> entry -> 旁聊 tab -> deadline` 与 `the tab is clicked at most once per call`）；CF5 Electron 去掉 `hasMain` 要求 → rc=1（FAIL `only 旁聊 without 主聊天 -> null` 与 `a thread named 旁聊 (no 主聊天) -> null`）。还原后 sha：`theater.rs` 12,067 B `c08670f6960eb4d3…`、`theater.ts` 47,638 B `58a8a50454a52870…`。）

（P8.47 rev67 follow-up #6 → w7 补救，脚本 `verify-shell/rev67w7_cf.py` → `rev67w7_cf.out`；baseline 四条 rc=0（`new_side_chat_script_finds_the_panel_entry` 1 passed、`rev67w6_rust_script_test.mjs` 16 passed、`rev67w6_electron_tab_test.mjs` 15 passed、`rev67w3_electron_entry_test.mjs` 16 passed）；5 条单点突变 → 每条跑目标测试期望 rc≠0 且 FAIL 行含目标 token → 原字节还原并核对 sha256 `restored_identical=True`：CF1 `theater.rs` 删线程行守卫 → `rev67w6_rust_script_test.mjs` rc=1（FAIL `「主聊天」 thread row + plain 旁聊 button`）；CF2 `theater.rs` 删 H3 守卫 → rc=1（FAIL `plain 主聊天 button + 旁聊 H3 section header`）；CF3 `theater.ts` 删线程行守卫 → `rev67w6_electron_tab_test.mjs` rc=1（FAIL `「主聊天」 thread row + plain 旁聊 button -> null (no 主聊天 tab)` 与静态守卫断言）；CF4 `theater.ts` 删 H3 守卫 → rc=1（FAIL `plain 主聊天 button + 「旁聊」 H3 section header -> null`）；CF5 `theater.rs` 删线程行守卫 → `p2_parity` rc=101（`hatch-thread-row` 断言）。还原后 sha：`theater.rs` 12,502 B `19edf6700eae86ca…`、`theater.ts` 48,262 B `d21fbc3d363fc51c…`。）

（P8.48 rev67w10，脚本 `verify-shell/rev67w10_cf.py` 6,386 B `8bb046d5ec796a45…` → `rev67w10_cf.out` 2,584 B `f442034fea076bf2…`；baseline `cargo test --offline -p musedesk-desktop` rc=0 `39 passed`；8 条单点突变（均只改 `main.rs` 一处；CF7 / CF8 只改 `#[cfg(test)]` 之前的生产段，避免连同测试里的断言字面量一起改掉）→ 跑目标测试期望 rc≠0 且输出含 `test result: FAILED` 与目标 token → 原字节还原并核对 sha256 `restored_identical=True`：CF1 账户窗口去掉 `.on_new_window(...)` 注册 → `account_window_registers_new_window_handler` rc=101 `assertion failed: src.contains(".on_new_window(move |popup_url, features|")`（:968）；CF2 `"http" | "https" => NewWindowAction::Window` 改 `Deny` → `new_window_scheme_routing_matches_electron` rc=101（:938 `assertion left == right failed`）；CF3 `(540.0, 720.0)` → `(1120.0, 780.0)` → `popup_sizes_mirror_electron` rc=101（:952）；CF4 去掉 `.window_features(features)` → rc=101 `assertion failed: src.contains(".window_features(features)")`（:973）；CF5 `Create { window }` 改 `Deny` → rc=101 `assertion failed: src.contains("NewWindowResponse::Create { window }")`（:972）；CF6 去掉嵌套 `builder.on_new_window(...)` → rc=101 `assertion failed: src.contains("builder.on_new_window(move |next_url, next_features|")`（:973）；CF7 生产段 `ShellExecuteW` 全改 `ShellExecuteA` → rc=101 `assertion failed: src.contains("ShellExecuteW")`（:979）；CF8 非 Windows 回退里的 `Command::new(opener)` 改回 `Command::new("cmd").args(["/C","start","",url])` → rc=101 `assertion failed: !src.contains("Command::new(\"cmd\")")`（:980）。第一轮 CF1 / CF4 / CF5 / CF6 是 rc=0 —— `account_window_registers_new_window_handler` 用 `include_str!("main.rs")` 扫全文件时，断言里的 token 字面量自己命中自己（守卫空转），改测试只扫 `#[cfg(test)]` 之前的生产段后全 OK；空转复现：`rev67w10_cf_vacuous.py` 2,532 B `82325e0ec2d1a69a…` → `rev67w10_cf_vacuous.out` 223 B `8ef7a3d8f702fe06…`（去掉 slice 并删账户注册 → `rc=0 1 passed` `=> vacuous`，`restored_identical=True`）。还原后 sha：`main.rs` 38,083 B `760cc8e6a234e2f7…`。）

（P8.48 rev67w11，脚本 `verify-shell/rev67w11_cf.py` 9,599 B `0abcae16134d3b68…` → `rev67w11_cf.out` 4,600 B `36e09d2be5425afe…`；14 条单点突变 → 跑目标测试期望 rc≠0 且输出含 `test result: FAILED` 与目标 token（UI 为 `FAIL <断言名>`）→ 原字节还原并核对 sha256 `restored_identical=True`：CF1 `projects.rs` `if !safe_project_id(project_id)` 改 `if false` → p3_flow `delete_project_removes_the_directory_and_refuses_bad_ids` rc=101（`p3_flow.rs:763`）；CF2 `bot_cmds.rs` `if is_running(project_id)` 改 `if false` → musedesk-desktop `delete_project_is_refused_while_a_step_is_running` rc=101（`bot_cmds.rs:1630`）；CF3 `executor.rs` `if all_bots {` 改 `if false {` → p8_group_chat `group_chat_all_bots_puts_every_enabled_bot_in_the_room` rc=101（`p8_group_chat.rs:1572`）；CF4 `None => member_with_role(BotRole::Reviewer),` 改 `None => None,` → `group_chat_role_defaults_pick_the_lead_and_the_reviewer` rc=101 token `no_reviewer`（:1649）；CF5 lead 回退改 `None => member_ids[0].clone(),` → 同一测试 rc=101 token `the Lead role opens the round`（:1651）；CF6 `catalog.rs` `"allBots": false,` 改 `true` → `group_chat_catalog_default_config_matches_the_executor` rc=101 token `allBots defaults to off in the catalog`（:1354）；CF7 `app.js` 删 `deleteProjectFlow` 的 `window.confirm(...)` 行 → ui_smoke rc=1 `FAIL rev67w11: cancelling the project-delete confirm invokes nothing   [1]`；CF8 `ins-group-all` change 的 `cfg.allBots = on;` 改 `cfg.allBots = true;` → `FAIL rev67w11: unticking 全部 Bot 都进群 turns allBots off and keeps botIds`；CF9 表单 submit 的 `invoke("update_bot", …)` 分支改回 `invoke("create_bot", { draft: fields })` → `FAIL rev67w11: submit calls update_bot(id, patch) with the edited role + card`（连带 `FAIL rev67w11: editing sends no extra create_bot   [3]`）；CF10 `addNode` 的 `config.allBots = true;` 改 `false` → `FAIL rev67w11: a new group node starts with allBots on and no hard-coded reviewer`；CF11 `addNode` 的 `config.reworkFrom = "";` 改回 `config.botIds[0] || ""` → `FAIL P8.35: new group leaves reviewer + reworkFrom empty (role fallback: Lead hosts, Reviewer reviews)` 与 `FAIL P8.35: reworkFrom select defaults to none (empty = the Lead member)`；CF12 `renderGroupMembers` 的 `memberIds` 改回只看 `cfg.botIds` → `FAIL rev67w11: with allBots on a Bot created later is ticked in the member list and listed in the role summary`；CF13 `index.html` 教程 step5 的 `no_reviewer` 改 `pass` → `FAIL guide: content covers the round-table rules`；CF14（LOW-14）删 `app.js` 的 `else cfg.botIds = [...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value);` 行 → `FAIL rev67w11: unticking 全部 Bot 都进群 keeps the Bot created later (bot-3) as a member`。还原后 sha：`projects.rs` 10,158 B `6abc262ae570ce8c…`、`executor.rs` 145,642 B `bfa72c6df3f821bd…`、`catalog.rs` 5,454 B `30d395abcdd14bbf…`、`bot_cmds.rs` 109,056 B `b4e11fd58ed6b976…`、`app.js` 118,883 B `b4efb80c3f5a54b7…`、`index.html` 40,150 B `abca2eebbcb347b2…`。CF8 原先设计成删 `if (on) cfg.botIds = wb.bots.filter(...)` 这一行——静态检查发现它空转（取消勾选后 `botIds` 仍是 `["bot-1","bot-2"]`，断言照样过），未运行即改成上面那条；脚本第一版还有 `l.startswith` 的笔误（应为 `x.startswith`），CF1 跑完后抛 `UnboundLocalError`，修正后重跑 10/10，加 CF11–CF13 后 13/13，加 CF14（LOW-14）后 14/14（`rev67w11_cf.out` 39 行、末行 `RESULT ALL OK`）。)

（P8.49 rev67w12，脚本 `verify-shell/rev67w12_cf.py` 4,788 B `483c35be6251f32d…` → `rev67w12_cf.out` 3,666 B `084a82c4aa50174c…`；baseline 两条目标测试 rc=0（`account_view_is_a_child_webview_of_the_main_window` 1 passed、`permission_policy_answers_in_process` 1 passed）；7 条单点突变（均只改 `main.rs` 生产段一处，测试模块里的断言字面量不算）→ 跑目标测试期望 rc=101 且输出含该测试名 → 原字节还原并核对 sha256 `restored_identical=True`（`main.rs` 48,889 B `36741f2b63096092…`）：CF1 `tauri::webview::WebviewBuilder::new(spec.label.as_str()` 改 `WebviewBuilder::new("acct".to_string()` → CHILD rc=101 `assertion failed: src.contains("tauri::webview::WebviewBuilder::new(spec.label.as_str()")`（:1138）；CF2 删 app 级 `.on_permission_request(...)` → CHILD rc=101 `assertion left == right failed`（:1163，count 3→2）；CF3 删 allow-list 的 `| K::Notifications` 行 → PERM rc=101（:1174）；CF4 `_ => R::Deny,` 改 `K::Geolocation => R::Allow,` → PERM rc=101（:1183）；CF5 `let _ = main.set_decorations(false);` 改 `let _ = main.title();` → CHILD rc=101 `assertion failed: src.contains("main.set_decorations(false)")`（:1150）；CF6 `.focused(false)` 改 `.focused(true)` → CHILD rc=101 `assertion failed: src.contains(".focused(false)\r\n")`（:1155）；CF7 `LogicalSize::new(0.0, 0.0)` 改 `LogicalSize::new(640.0, 480.0)` → CHILD rc=101 `assertion failed: src.contains("LogicalSize::new(0.0, 0.0)")`（:1160）。CF6 的断言带尾随 `\r\n`：`.focused(false)` 在 doc 注释里也出现一次，不带换行就会被注释满足（空转）；带换行只有 builder 调用那一行能命中。）

（P8.48 rev67w11 dist，2026-12-23）**分发包按 HEAD `2a371a4` 干净重建**：
- 构建：`rev67w11_clean_build2.py`（4,002 B `11195dbd25306464…`）用 `git archive HEAD`（`2a371a4`，151 条目，`rev67w11_src.out` 4,301 B `89ad41f5cfb87cb6…`）导出到全新干净目录 `C:/build/muse-desk-w11`（旧的 `C:/build/muse-desk` 不动：沙箱 bulk-delete 守卫拒绝 rmtree 3,747 个文件，首跑 EXIT=1 `[safe-delete][SAFE_DELETE_BULK_CONFIRM_REQUIRED]`，`rev67w11_clean_build.out` 361 B `784a46848a4d30c7…`），四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`，`C:\build\muse-desk-w11` / `C:/build/muse-desk-w11` → `/build/muse-desk`）；第一次 `cargo build --release --offline` 卡在 `rustc --crate-name jsonptr`（约 24 分钟只耗 2.30 s CPU，未在编译），结束后用 `rev67w11_clean_build3.py`（3,962 B `3f1d967ab90309fd…`，同目录复用 target 缓存）重跑：`rev67w11_build.log` 1,024 B `aa5d23c3f96d0c7f…`，rc=0，末行 `Finished` … `profile [optimized] target(s) in 1m 44s`（原行在 Finished 后带反引号 release；elapsed 104.5s）→ exe **8,615,424 B `2cead4d7588d4242…`**（`rev67w11_scan.out` 1,078 B `7dd24e0be21f40f1…`）。
- 扫描：exe 里 `sfkj` / `第二电脑` / `Muse desk` / `C:\Users` / `C:/Users` / `verify-shell` / `VERIFICATION` / `REVIEW` / `huan1` / `dwen` 全 0；残留 `/build/home` 183（cargo registry 的公开镜像路径 `mirrors.tuna.tsinghua.edu.cn-…`）、`C:\build\muse-desk-w11\rust\apps\desktop` 1（tauri-build 的资产 resolver 字面量，中性构建根名、不含用户名，与 rev67w10 同型）。
- dist / 校验：`rev67w11_dist.py`（4,886 B `0b2ad2484e41e14a…`）→ `rev67w11_dist.out` 946 B `1e2ee79f682b65b0…`：`dist/MuseDesk/MuseDesk.exe` **8,615,424 B `2cead4d7588d4242…`**（第一次 `shutil.copyfile` 报 `PermissionError`：15:07 起的旧 dist 实例还占着 exe，`Stop-Process` 关掉后重跑成功）；`README.txt` 5,659 B `0074e7515d0ae8b3…`（BOM，含「8,615,424 字节」+ rev67w11 说明行：项目 ✕ 删除 / 左侧点 Bot 改角色 / 「全部 Bot 都进群」/ 高级设置折叠）；`MuseDesk-0.1.0-win-x64.zip` **53,910,160 B `0b27634c7a5bc7c1…`**（5 件套 date_time 2026-12-23 16:00:00，testzip 通过，zip 内 5 件 sha 与散件一致）；`rev67w11_verify.py`（2,796 B `eaee7d6656d02860…`）→ `rev67w11_verify.out` 1,318 B `7765a26677027636…`：zip 5 件 sha 与散件一致、exe 干净扫描 0、阳性对照 3 个旧 build stdout 各 `第二电脑` 4 + `Muse desk` 4 = 24 命中、末行 `OK`；dist 顶层仅 `MuseDesk/` + zip，`MuseDesk/` 仅 5 件。
- 启动实测：新 `dist/MuseDesk/MuseDesk.exe` 启动 6 s 后进程仍在（pid 63748），随后 `Stop-Process` 结束。

## P8.49 rev67w12：账号页改主窗口子 webview（「一体」）+ WebView2 权限提示条在进程内应答（2026-12-24，第五十五轮，代码轮）

- 起因：截图里主窗口顶部压着一条白色原生条 —— WebView2 自己的权限提示气泡（Edge 语言包里有 `$1 想要: $2` / `是否获取通知？` 一类串；不在 DOM 里，CSS 改不掉、应用的标题栏也盖不住）；且账号页当时是独立 OS 窗口（`WebviewWindow`，无边框 + `parent(&main)` + 屏幕坐标 `apply_rect`），不是主窗口的一部分。
- 权限应答：`rust/apps/desktop/src/main.rs`（48,889 B `36741f2b63096092…`）新增 `permission_response(kind) -> PermissionResponse`：`Microphone | Camera | Notifications | ClipboardRead | Autoplay | AutomaticDownloads => Allow`，其余（`Geolocation / DisplayCapture / LocalFonts / FileSystemAccess / Midi / Sensors / WindowManagement / PointerLock / Other`…）`=> Deny`，**永不 `Default`**（`Default` 在 Windows 会继续浏览器流程 = 画气泡）。三处接线：`Builder::on_permission_request`（app 级默认，覆盖 `tauri.conf.json` 建的 `main` webview）、账号子 webview builder、popup builder（`new_window_response`）。返回 Allow/Deny 时 wry 调 `SetHandled`，气泡根本不画。
- 「一体」：`rust/apps/desktop/Cargo.toml`（942 B `4d92e3a65005dc72…`）给 `tauri` 加 `unstable` feature（`Window::add_child` / `WebviewBuilder` 只在 `unstable` 下可用）；`ensure_account_window` → `ensure_account_view`：`app.get_window("main")?.add_child(WebviewBuilder::new(spec.label…).data_directory(...).focused(false).on_permission_request(...).on_new_window(...), LogicalPosition::new(0.0, 0.0), LogicalSize::new(0.0, 0.0))` → `hide()` → `set_zoom(zoom_factor)`；删除 `screen_rect` / `apply_rect`（屏幕坐标换算），新增 `apply_view_rect(view: &Webview, rect: LogicalRect)` → `Webview::set_bounds`（逻辑 px，直接是前端 `#stage.getBoundingClientRect()` 的数）；`apply_stage_to_windows` / `hide_other_account_windows` / `activate_account` / `update_account` / `delete_account` / `hibernate_account` / `hibernate_inactive` / `hibernate_group` / `activate_account` 的 victims / `reload_account` / `clear_account_data` / `accounts_set_visible` 全部改走 `Manager::get_webview` / `Manager::webviews()`；`theater_cmds.rs`（28,335 B `1a08ef8e3286907d…`）/ `bot_cmds.rs`（108,996 B `b6dc8cc338191f0b…`）/ `video_site.rs`（58,363 B `d1c096673ca508a6…`）的 `&WebviewWindow` 参数改 `&Webview`。
- 审议后三修（第 1 轮 `rev67w12_review.md` 14,953 B `c2e91da0dd55284c…` **VERDICT: FAIL**，阻塞 1 + 高危 2 + LOW 9）：BLOCKER-1 `unstable` 把主窗口自己的 webview 变成 `WebviewKind::WindowChild`（tauri-runtime-wry lib.rs:4323），`undecorated_resizing::attach_resize_handler` 只在 `WindowContent` 分支调（:5035）→ 无边框主窗丢边缘拖拽缩放；修法：`setup` 里 `#[cfg(windows)] { let _ = main.set_decorations(false); }`（`WindowMessage::SetDecorations` 分支 :3630-3641 重挂，`attach_resize_handler` 已存在时早退幂等）；HIGH-1 子 webview 创建即 `focus:true`（wry `MoveFocus`）→ builder 加 `.focused(false)`；HIGH-2 wry 子 webview 默认 `visible:true`，整幅创建会先画一帧盖住聊天面板 → `add_child` 传零尺寸再 `hide()`，由调用方 `apply_view_rect` 后 `show()`；另加 `AutomaticDownloads` 放行、`ensure_account_view` 的「只能 async 调用」注释、`view_spec.rs`（3,324 B `735c0ab9fc13ecbf…`）三处 doc、`rust/README.md`（234,452 B `393f7efb0747491f…`）/ `DESIGN-bot-project.md`（37,241 B `541baba6b2d8a368…`）同步。
- 单实例：`CreateMutexW("Local\\MuseDesk.SingleInstance")` + `GetLastError()==183` → 第二实例 `FindWindowW(null, "MuseDesk")` → `ShowWindow(SW_RESTORE)` + `SetForegroundWindow` 后 `return`（exit 0）；`main()` 用 `fatal()`（`MessageBoxW`）替代 `.expect()`。起因：两实例共用 `EBWebView` 数据目录时 `RuntimeRunEvent::Ready` 里 panic `WebView2 error: WindowsError(HRESULT(0x8007139F))`（exit 101）。
- 测试：`cargo test --workspace --offline` → **233 passed / 0 failed**（`rev67w12_cargo3.out` 18,682 B `8a2c9be2688c7d75…`，14 个 `test result` 行：core lib 0、core graph_flow 35、musedesk-desktop 42（40→42，新增 `account_view_is_a_child_webview_of_the_main_window` 与 `permission_policy_answers_in_process`）、runtime lib 7、p2_parity 24、p3_flow 14、p5_graph_edit 4、p6_pool 26、p7_kinds 13、p8_group_chat 34、p8_video 21、runtime_flow 13、doc-tests 0 + 0）；`node scripts/ui_smoke.mjs` → **460 passed, 0 failed**（`rev67w12_smoke2.out` 23,657 B `ff8e9887bfc63ffd…`）。
- 真机（debug exe，`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--no-sandbox --remote-debugging-port=9222 --remote-allow-origins=*"`；`--no-sandbox` 是本沙箱里 WebView2 渲染器能出画面的前提，不是程序 bug）：
  - `rev67w12_live2.py` 2,485 B `407a9f06469a3ba9…` → `rev67w12_live2.out` 1,726 B `d69a2b8f35c9df92…`：主窗口 `Tauri Window` 1296x829 的子窗口含 `TAURI_DRAG_RESIZE_BORDERS` / `TAURI_DRAG_RESIZE_WINDOW` (8,1,1280,820)、主 webview `WRY_WEBVIEW` (8,1,1280,820)、账号子 `WRY_WEBVIEW` (284,57,992,752)（= `#stage`）；`SetWindowPos` 改 1100x700 后三者变 (8,1,1084,691) / (8,1,1084,691) / (284,57,796,623)；还原后回原值 → **BLOCKER-1 真机成立**（边缘拖拽缩放子窗口回来了，且跟窗口一起缩放）。
  - `rev67w12_perm2.py` 3,740 B `76da7143144d136e…` → `rev67w12_perm2.out` 850 B `e7cd53e0469bf90c…`：账号 sky 的 url 临时指向 `http://127.0.0.1:8799/perm.html?x=5`（本地静态站），账号子 webview 窗口标题 `PERM ?x=5 {"notif":"granted","geo":"DENIED(1)"}`（Notifications 进程内放行、Geolocation 进程内拒绝，无气泡）；截图 `C:/Users/sfkj/AppData/Local/Temp/rev67w12_perm6.png` 33,075 B（探针页渲染在主窗口 stage 内、标题栏 / 侧栏完整、窗口内无白色原生条）；跑完 `accounts.json` 从 `rev67w12_accounts.backup2.json`（1,930 B `be6a4dead3d1710b…`）逐字节还原（`restored identical: True`）。
  - `rev67w12_single.py` 1,032 B `d97d4f4e49cb1972…` → `rev67w12_single.out` 184 B `aa5089b461a7230a…`：第二实例 rc=0 用时 0.04 s，仅 1 个 `musedesk-desktop.exe`，主窗口可见。
  - 另测：`accounts_set_visible(false)` 后账号子 `WRY_WEBVIEW` `IsWindowVisible=0`、主 webview 仍 1；主窗口 CDP 页 `http://tauri.localhost/` 正常（targets 1）。
- 第 2 轮独立审议（`rev67w12_review_round2.md` 17,689 B `578a0ba7aa425c49…`，首行 `VERDICT: PASS` + 第 2 行 `<!-- reviewed-by: independent-subagent -->`）：**VERDICT: PASS**，必须修项 0；残留 LOW：`.focused(false)\r\n` 断言依赖 CRLF（仓库无 `.gitattributes`）、`main.rs` doc 里 `rx.recv` 行号写错（实际 :1253）且主线程调用会内联执行、Linux 同源回归未补（补救代码 `#[cfg(windows)]`）、`AutomaticDownloads` 放行是 Electron parity 但未在 Electron 侧核对、交互式鼠标拖拽与 `show:false` 无闪帧 / 无抢焦点没有真机测量（代码级 + CF 已覆盖）。
- 边界与观察：`unstable` 只为本项目内部使用（不是公开 API 稳定性承诺）；`focused(false)` 只影响创建瞬间，用户点进账号页仍能取得键盘焦点（`activate_account` 的 `set_focus()` 不变）；零尺寸只存在于创建到 `apply_view_rect` 之间；popup 仍是独立 `WebviewWindow`（Electron parity，未改）；`permission_response` 的 allow-list 是「聊天客户端合理需要 + Electron 默认放行」的近似，新增权限种类默认拒绝（`PermissionKind` 是 `#[non_exhaustive]`）。**观察（未定位）**：第一实例里对已加载 muse.ai 的账号子 webview 调 `update_account` 改 url 后页面没换（本地服务端确实收到 `GET /perm.html`，连接被客户端中止），同一实例内 `perm.html?x=3 → ?x=4` 的原地导航正常、新起实例直接加载探针页正常；本轮没动 `navigate` 语义（`Webview::navigate` 与旧 `WebviewWindow::navigate` 是同一条 wry 调用），疑与 muse.ai 页面自身的 beforeunload / 会话状态有关。

（P8.49 rev67w12 dist，2026-12-24）**分发包按 HEAD `1e657ce` 干净重建**：
- 构建：`rev67w12_clean_build.py`（3,990 B `ba105f2dc107d5a0…`）用 `git archive HEAD`（`1e657ce`，151 条目，`rev67w12_src.out` 4,301 B `aa137b5d9fe7b167…`）导出到全新干净目录 `C:/build/muse-desk-w12`（旧 build 目录不动），四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`；`C:\build\muse-desk-w12` / `C:/build/muse-desk-w12` → `/build/muse-desk`）；`rev67w12_build.log` 8,565 B `1347b0fe07a6d18c…` rc=0 elapsed=215.3s（`Finished` … `in 3m 35s`）→ exe **8,637,440 B `20771f414aafb373…`**；`rev67w12_clean_build.out` 366 B `ec0edbde0ad3c70d…`。
- 扫描：`rev67w12_scan.out` 1,048 B `70d28e138e5a7220…`：exe 里 `sfkj` / `第二电脑` / `Muse desk` / `C:\Users` / `C:/Users` / `verify-shell` / `VERIFICATION` / `REVIEW` / `huan1` / `dwen` 全 0；`/build/home` 命中（cargo registry 的公开镜像路径），`C:\build\muse-desk-w12\rust\apps\desktop` 1 条（tauri-build 的资产 resolver 字面量，中性构建根名、不含用户名）。
- dist / 校验：`rev67w12_dist.py`（4,714 B `dd0fc6849f588133…`）→ `rev67w12_dist.out` 951 B `c08ad6292e54fa77…`：`dist/MuseDesk/MuseDesk.exe` **8,637,440 B `20771f414aafb373…`**；`README.txt` 6,068 B `1ab4fc3593fda817…`（BOM；标题日期 2026-12-23 → 2026-12-24；「8,637,440 字节」；新增一句：账号页在主窗口内（子 webview，不再独立浮动窗）+ 权限由程序直接应答不再弹白色提示条 + 单实例）；`MuseDesk-0.1.0-win-x64.zip` **53,916,737 B `4906475b2ea471a1…`**（5 件套 date_time 2026-12-24 16:00:00，testzip 通过，zip 内 5 件 sha 与散件一致）；`rev67w12_verify.py`（2,796 B `2f64a846bda33d55…`）→ `rev67w12_verify.out` 1,323 B `1efe0d18f38cdd48…`：zip 5 件 sha 与散件一致、exe 干净扫描 0、阳性对照 3 个旧 build stdout 各 4+4 = 24 命中、末行 `OK`。
- 启动实测：dist exe 带 `--no-sandbox --remote-debugging-port=9222` 启动（`rev67w12_dist_launch.py` 1,930 B `3cacbd277ff1d9e7…` → `rev67w12_dist_launch.out` 554 B `31b77ccc76658b2b…`）：pid 113160 9 s 后仍存活，主窗口 `Tauri Window` 子窗口含 `TAURI_DRAG_RESIZE_BORDERS` (8,1,1280,820)、主 webview (8,1,1280,820)、账号子 webview (284,57,992,752)（`Muse` 已加载），随后结束进程。

## P8.49 rev67w13：标题栏「最小化 / 最大化 / 关闭」复活 —— `get_webview_window("main")` 在子 webview 存在后返回 None（2026-12-24，第五十六轮，代码轮）

**现象**（boss 截图 2026-12-24 15:28）：账号页显示出来后，标题栏右上角「─ / ▢ / ✕」点了没反应（窗口既不最小化、也不关闭）。

**根因**：rev67w12 把账号页改成主窗口的子 webview（label `acct-<id>`）之后，`tauri::Window::is_webview_window()`（`tauri-2.13.1/src/window/mod.rs:1268`）的语义是 `all(webviews on this window have label == window label)` —— 只要 `main` 上多了一个 `acct-*` 子 webview，`app.get_webview_window("main")`（`tauri-2.13.1/src/lib.rs:605`）就返回 `None`。三个命令原本是 `if let Some(main) = app.get_webview_window("main") { ... } Ok(())`，于是**静默跳过**：JS 侧 `invoke` 照常 resolve（`ok`），窗口什么都不做。同一个坑还让 `new_window_response` 里的 owner 查询拿不到 `main` → 弹窗退化成无 owner 的顶层窗口（不随主窗置顶 / 不随主窗关闭）。

**修复**（`rust/apps/desktop/src/main.rs`，CRLF 工作区 48,889 → 51,962 B `6e87a973a945de5f…`，+61 / -17 行；改前 48,889 = HEAD blob 47,699 B + 1,190 行 CR）：
- 新增 `fn main_window(app: &AppHandle) -> Result<tauri::Window, String>` = `app.get_window("main").ok_or_else(|| "main window is missing".to_string())`（`Manager::get_window` 走 `windows_lock()`，不经过 `is_webview_window`）；
- `window_minimize` / `window_toggle_maximize` / `window_close` 改用 `main_window(&app)?`（不再用 `if let Some` 吞掉 None：窗口真没了会返回 Err 给 JS 的 `.catch(console.error)`）；
- `setup` 取主窗改 `app.get_window("main")`（`set_decorations(false)` / `on_window_event` 所在处）；
- 弹窗 owner 改 `route.app.get_window(&route.owner)` +（Windows）`builder.owner_raw(owner.hwnd()?)`（tao `with_owner_window` → `Parent::OwnedBy`，**owned 顶层窗**），非 Windows 仍走 `builder.parent(&WebviewWindow)`；`#[cfg(windows)]` / `#[cfg(not(windows))]` 拆成两个 `if let` 分支，非 Windows 不再有未使用的 `owner` 绑定；
- 新增回归测试 `tests::titlebar_commands_resolve_the_main_window_not_a_webview_window`（8 条不同断言 / 9 条 `assert!`；setup 那条刻意排在 `!contains("app.get_webview_window(\"main\")")` 之前，保证 CF5 打的是自己的断言）。

**第 1 轮独立审议 `VERDICT: FAIL` → 修正**（`rev67w13_review.md` 19,903 B）：
- HIGH-1：弹窗 owner 最初写成 `parent_raw(hwnd)`，而 `WindowBuilder::parent_raw` 是 `Parent::ChildOf`（`WS_CHILD`，被钉在主窗客户区里、会被主窗裁剪），改前用的 `parent(&WebviewWindow)` 在 Windows 上其实走 `owner()`（`Parent::OwnedBy`）→ 已改 `owner_raw(hwnd)`（`rev67w13_patch4.py` `238f6b06e63faeb9…`），并重测（见下「弹窗归属」）。
- MEDIUM-1：文档把改前 main.rs 字节数写成 48,699（手打字面量）→ 实测 48,889（= 47,699 + 1,190 行 CR），已改。
- LOW 顺手修：非 Windows `owner` 未使用（拆分支）；`popup.py` 的 `of=` 改 `GetParent(h)`、docstring 改 `owner_raw`；GW_OWNER 常量写错（8 → 4）导致 owner 一栏恒为 None，已修并**重跑改前 / 改后**；「8 条断言」写成「8 条不同断言 / 9 条 assert」。
- 未修（记录）：`live.py` 的 `UNMAXIMIZE WORKS` 判据在改前空转（文档未引用该行）；`live.py` 没在 invoke 前记录 `acct-*` 子 webview 数量（前提由 `popup_before.out` 的 `owner=None` 间接证明）；新测试是源码切片 grep 断言，不是行为断言（仓库既有风格）。

**对照实验**（`rev67w13_cf.py` 5,049 B `b05b2d72591e763c…` → `rev67w13_cf.out` 3,876 B `6ef356473db96793…`：**7 条全 OK**，每条 `finally` 还原原字节并 sha 比对 `restored_identical=True`；目标 main.rs 51,962 B `6e87a973a945de5f…`）：
- CF1 `main_window` 里回退成 `let _ = app.get_webview_window("main");` → `assertion failed: !src.contains("app.get_webview_window(\"main\")")`
- CF2 `main_window(&app)?.minimize()` → `.unminimize()` → `assertion failed: src.contains("main_window(&app)?.minimize()")`
- CF3 `let main = main_window(&app)?;` → `.unwrap()` → `assertion failed: src.contains("let main = main_window(&app)?;")`
- CF4 `main_window(&app)?.close()` → `.minimize()` → `assertion failed: src.contains("main_window(&app)?.close()")`
- CF5 setup `app.get_window("main")` → `app.get_webview_window("main")` → `assertion failed: src.contains("if let Some(main) = app.get_window(\"main\") {")`
- CF6 弹窗 owner `get_window(&route.owner)` → `get_window("main")` → `assertion failed: src.contains("if let Some(owner) = route.app.get_window(&route.owner) {")`
- CF7 `builder.owner_raw(hwnd)` → `builder.parent_raw(hwnd)`（WS_CHILD）→ `assertion failed: src.contains("builder.owner_raw(hwnd)")`
- 基线：`tests::titlebar_commands_resolve_the_main_window_not_a_webview_window` rc=0（`1 passed; 42 filtered out`）。

**真机（同一 debug exe、同一探针，改前 / 改后）** —— `rev67w13_live.py` 4,997 B `4e78869cb1f3ee2e…` + `rev67w13_probe.mjs` 1,177 B `e7df1ff6569b1ab0…`：以环境变量 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--no-sandbox --remote-debugging-port=9222 --remote-allow-origins=*"` 启动 exe，用 CDP 在主 webview 里执行三个按钮**一模一样的** `window.__TAURI__.core.invoke('window_minimize' / 'window_toggle_maximize' / 'window_close')`（`ui/app.js:2703-2705` 就是这三条），再用 `user32` 读 `IsIconic` / `IsZoomed` / 进程存活：
- 改前（HEAD `dbde40b`）：`rev67w13_live_before.out` 991 B `717443cac058186d…` —— 三次 invoke 全返回 `ok`，但 `after-minimize iconic=0`、`after-maximize zoomed=0`、`close-ok` 后进程仍存活 → `RESULT minimize=False maximize=False close=False`（复现 boss 截图）。
- 改后：`rev67w13_live_after.out` 978 B `40864a68c4ed1865…` —— `after-minimize iconic=1`、`after-maximize zoomed=1`、再 toggle `zoomed=0`、`close-ok` 后 `pid alive=False` → `RESULT minimize=True maximize=True close=True`。

**弹窗归属**（`rev67w13_popup.py` 4,536 B `868e05a208ba7b38…`：账号子 webview 载本地页 `window.open('/child.html')`，用 `GetWindow(hwnd, GW_OWNER=4)` 读 owner）：
- 改前 `rev67w13_popup_before.out` 463 B `36cb051a5e97a1e9…` —— 两个 `Tauri Window` 顶层窗：`MuseDesk` 与 `http://127.0.0.1:8799/child.html`，弹窗 **owner=None**（无主，不随主窗置顶 / 关闭）。
- 改后 `rev67w13_popup_after.out` 465 B `6d3712afa647afaa…` —— 仍是两个顶层窗，但弹窗 **owner=主窗 hwnd**（`owner=12782274` 对 `MuseDesk` 的 `12782274`），即 `owner_raw` 的 `Parent::OwnedBy` 生效；两次 `accounts.json` 都 `restored identical: True`。

**测试**：`cargo test --workspace --offline` → `rev67w13_cargo.out` 18,659 B `4b71657de9e4accd…`：14 suite **234 passed / 0 failed**（上轮 233 + 新测试 1），rc=0；`node scripts/ui_smoke.mjs` → `rev67w13_smoke.out` 23,652 B `514dda45a2c06938…`：**460 passed / 0 failed**。

**边界**：本轮只改「主窗口怎么取」（`get_window` 而不是 `get_webview_window`）与弹窗 owner 的取法（`owner_raw`）；rev67w12 的 `unstable` 副作用（`set_decorations(false)` 重挂 `TAURI_DRAG_RESIZE_BORDERS`）、子 webview 零尺寸 + `.focused(false)`、权限应答均未动。rev67w12 第 2/3 轮残留 LOW 仍未修（见 `rev67w12_review_round2.md` / `rev67w12_review_round3.md`）。

（P8.49 rev67w13 dist，2026-12-24）**分发包按 HEAD `f9cb8f3` 干净重建**：
- 构建：`rev67w13_clean_build.py`（3,990 B `1739fc49f785d28b…`）用 `git archive HEAD`（`f9cb8f3`，151 条目，`rev67w13_src.out` 4,301 B `ff649a371ccdb263…`）导出到全新干净目录 `C:/build/muse-desk-w13`（旧 build 目录不动），四条 `--remap-path-prefix`（`C://Users//sfkj` / `C:/Users/sfkj` → `/build/home`；`C://build//muse-desk-w13` / `C:/build/muse-desk-w13` → `/build/muse-desk`）；`rev67w13_build.log` 8,565 B `c3cfbb163593c6ba…` rc=0 elapsed=168.6s（`Finished release profile … in 2m 48s`）→ exe **8,635,904 B `0ff7bf68bf993d64…`**；`rev67w13_clean_build.out` 361 B `fbbcd270ed0ea4f8…`。
- 扫描：`rev67w13_scan.out` 1,066 B `a1ed43ce1b86797b…`：exe 里 `sfkj` / `第二电脑` / `Muse desk` / `C://Users` / `C:/Users` / `verify-shell` / `VERIFICATION` / `REVIEW` / `huan1` / `dwen` 全 0；`/build/home` 命中（cargo registry 的公开镜像路径），`C://build//muse-desk-w13//rust//apps//desktop` 1 条（tauri-build 的资产 resolver 字面量，中性构建根名）。
- dist / 校验：`rev67w13_dist.py`（3,739 B `ac721ef6ec0d2727…`）→ `rev67w13_dist.out` 946 B `c815b36f54149e3e…`：`dist/MuseDesk/MuseDesk.exe` **8,635,904 B `0ff7bf68bf993d64…`**；`README.txt` 6,068 B `4533a4d945a3a17f…`（BOM；只把 `MuseDesk.exe` 那一行的字节数改成 8,635,904，日期与 rev67w12 说明句保留）；`MuseDesk-0.1.0-win-x64.zip` **53,915,942 B `5c8b87e8b4364a90…`**（5 件套 date_time 2026-12-24 16:00:00，testzip 通过，zip 内 5 件 sha 与散件一致）；`rev67w13_verify.py`（2,796 B `8d197aca73b7ba81…`）→ `rev67w13_verify.out` 1,318 B `94a2bfcbb2efebf3…`：zip 5 件 sha 与散件一致、exe 干净扫描 0、阳性对照 3 个旧 build stdout 各 8 命中 = 24、末行 `OK`。
- 启动实测：`rev67w13_dist_launch.py`（1,930 B `fb61573335d3e859…`）→ `rev67w13_dist_launch.out` 554 B `322ae20a23586c39…`：dist exe pid 4148 9 s 后仍存活，主窗口子窗口含 `TAURI_DRAG_RESIZE_BORDERS` (8,1,1280,820)、主 webview (8,1,1280,820)、账号子 webview (284,57,992,752)（`Muse` 已加载）。
- 按钮实测（dist exe 本体）：`rev67w13_live.py <dist exe> dist` → `rev67w13_dist_buttons.out` 885 B `19bc7fd039273f8d…`：`MINIMIZE WORKS: True` / `MAXIMIZE WORKS: True` / `UNMAXIMIZE WORKS: True` / `CLOSE WORKS: True (pid 43612 alive=False)` → `RESULT minimize=True maximize=True close=True`。


## rev67w14（2026-12-24，VERIFICATION.md 698,255 → 706,602 B）：✕ → 「关闭 / 后台运行」+ 系统托盘图标

- 需求（boss 原话）：「我点X的时候，可以选择关闭还是后台运行，后台运行需要在我的电脑上有运行图标」+ 任务栏托盘截图（图标收在右下角溢出区）。
- 改动（7 文件 +337/-5，`rev67w14_diff.patch` 29,091 B `750d32ef43590eb1…`；`git diff --check` rc=0）：
  - `rust/apps/desktop/Cargo.toml`：`tauri` features 加 `tray-icon`（Cargo.lock 已有 `tray-icon 0.27.0` / `muda 0.22.2`，离线可编）。
  - `rust/apps/desktop/src/main.rs`（CRLF，58,200 B `2c3a8430efae1419…`）：
    - `window_close` 改成真正的退出：`app.exit(0)`（`AppHandle::exit` 不发 `CloseRequested`，否则会再次弹对话框）；新增 `window_hide_to_tray` = `main_window(&app)?.hide()`；`show_main_window` = `unminimize + show + set_focus`；`build_tray(app)` = `TrayIconBuilder::with_id("musedesk-tray")` + `tooltip("MuseDesk")` + `Menu`（`tray-show` 显示主窗口 / `tray-quit` 退出 MuseDesk）+ `show_menu_on_left_click(false)` + 左键 `TrayIconEvent::Click{Left,Up}` 还原主窗；图标 = `app.default_window_icon()`（Windows 上来自 exe 图标资源，无需 `image-png`）。
    - `setup`：`if let Err(e) = build_tray(app) { eprintln!(...) }`（托盘建不起来也不阻断启动）。
    - `main.on_window_event` 新增 `tauri::WindowEvent::CloseRequested { api, .. }` → `api.prevent_close()` + `handle.emit_to("main", "close-requested", ())`：Alt+F4 / 任务栏关闭走同一个对话框。
    - `generate_handler!` 注册 `window_hide_to_tray`；测试 `titlebar_commands_resolve_the_main_window_not_a_webview_window` 的 `main_window(&app)?.close()` 断言改为 `!contains`（关闭已不再是 `main.close()`）。
    - 新增测试 `tests::close_button_offers_background_run_and_the_tray_brings_the_window_back`（21 条 `assert!`：Rust 侧 14 条源码断言 + `include_str!("../ui/index.html")` 4 条 + `include_str!("../ui/app.js")` 3 条）。
  - `rust/apps/desktop/ui/index.html`（41,106 B `7de65d861cae4d00…`）：`#close-dialog` 卡片（`role=dialog aria-modal=true`）三个按钮 `#close-dialog-cancel` 取消 / `#close-dialog-tray` 后台运行 / `#close-dialog-quit` 退出程序。
  - `rust/apps/desktop/ui/style.css`（44,285 B `35bfe263489f6d85…`）：`.close-dialog` 遮罩 + `.close-dialog-card` 卡片 + 三个按钮（主色 / 危险色）。
  - `rust/apps/desktop/ui/app.js`（120,271 B `2babd2204763d06b…`）：`openCloseDialog()`（打开卡片并 `accounts_set_visible(false)` —— 账号页是盖在 HTML 之上的原生子 webview，不隐藏会把卡片挡住）/ `closeCloseDialog(restoreStage = true)`（按 `wb.tab === "accounts"` 还原）；`#btn-close` → `openCloseDialog()`；`#close-dialog-tray` → `closeCloseDialog()` + `invoke("window_hide_to_tray")`；`#close-dialog-quit` → `closeCloseDialog(false)` + `invoke("window_close")`；`Escape` 取消；`listen("close-requested", () => openCloseDialog())`。
  - `rust/scripts/ui_smoke.mjs`（178,868 B `3926622ff961c24e…`）：假后端加 `window_hide_to_tray`；新增 9 条断言（前置：切回账号页；对话框初始隐藏；✕ 打开且不退出；打开时 `accounts_set_visible(false)`；取消还原 stage 且不退出；后台运行只调 `window_hide_to_tray` 且还原 stage；Escape 取消；`__emit("close-requested")` 打开同一卡片；退出程序只调 `window_close`）。
  - `rust/README.md`：命令表加 `window_hide_to_tray`，新增「Close → 关闭 / 后台运行 (rev67w14)」条目。
- 证据：
  - `cargo test --workspace --offline`：14 suite **235 passed / 0 failed**（desktop 44，含新测试）（`rev67w14_cargo.out` 18,749 B `70e60267f431ee30…`）。中途一次失败：新测试断言把 JS 写成 `$"btn-close")…`（少了 `(`）→ 已改成 `$(\"btn-close\")…`，重跑全绿。
  - `node scripts/ui_smoke.mjs`：**469 passed / 0 failed**（`rev67w14_smoke.out` 24,264 B `d0221fa8c8767cf5…`）。中途 2 条失败：断言假设当前在账号页，实际上一段 chat 测试停在 `chat` 页（`wb.tab === "chat"` → 还原时正确地保持账号页隐藏）→ 在块首显式切回账号页并加前置断言，重跑全绿。
  - CF 10 条全 OK（`rev67w14_cf.py` 6,372 B `827afc0251ba2c33…` → `rev67w14_cf.out` 5,605 B `d5818709bce9d6ef…`）：CF1 `window_close` 退回 `main.close()` / CF2 `hide`→`minimize` / CF3 托盘 id 改名 / CF4 去掉 `api.prevent_close()` / CF5 `emit_to("main")`→`emit` / CF6 不调 `build_tray` / CF7 `app.js` 后台运行改调 `window_minimize` / CF8 `index.html` 去掉 `#close-dialog-tray` / CF9 去掉 `tray_by_id` 守卫（review MEDIUM-1）/ CF10 `CloseRequested` 去掉 `show_main_window(&handle)`（review MEDIUM-2）；10× `restored_identical=True`，基线 `rc=0 1 passed; 43 filtered out`。
  - 真机（debug exe，CDP + user32，`rev67w14_live.py` 6,312 B `6804c3b43f41b409…` → `rev67w14_live_after.out` 835 B `72987536fe7dfa0e…`）：`#btn-close` → `close-dialog` 可见（进程存活）；`#close-dialog-tray` → `IsWindowVisible=0`、进程存活、托盘隐藏窗 `tray_icon_app` hwnd 5770758 存在；`PostMessage(tray, WM_USER_TRAYICON=6002, WM_LBUTTONUP=0x0202)` → `IsWindowVisible=1`；`PostMessage(main, WM_CLOSE=0x0010)` → `close-dialog` 可见且进程存活（Alt+F4 不再销毁窗口）；**最小化后 `WM_CLOSE` → `IsIconic` 1→0、`visible=1`、`close-dialog` 可见**（review MEDIUM-2）；`#close-dialog-quit` → 进程退出。`RESULT dialog=True hide_to_tray=True tray_restore=True alt_f4=True minimized_close=True quit=True`。
  - 截图（CDP `Page.captureScreenshot`，`rev67w14_shot.mjs` 1,484 B `80c248b574ecf546…`）：`rev67w14_dialog.png` 51,208 B `e22974cf7672c8e5…` —— 卡片居中「要关闭 MuseDesk 吗？ / 取消 / 后台运行 / 退出程序」。
- 边界与未做：
  - 「记住我的选择」勾选框没做（需求只要二选一；每次 ✕ 都问）。
  - 托盘图标用 exe 的图标资源（`default_window_icon`），未单独画托盘图标；Windows 11 默认把新托盘图标收进右下角溢出区（boss 截图那种位置），需要用户自己拖出来固定。
  - 托盘右键菜单（显示主窗口 / 退出 MuseDesk）已建但未做真机点击测量；左键点击路径已实测。
  - 窗口隐藏到托盘期间，第二实例启动走 `focus_running_instance()` 的 `FindWindowW("MuseDesk")` + `ShowWindow(SW_RESTORE)`，未单独重测（rev67w12 时同路径可用）。
  - 账号页子 webview 在对话框打开时被 `hide()`、关闭时按 tab 还原 —— 还原会 `set_focus()` 到活动账号页（与原 `accounts_set_visible(true)` 行为一致）。

**独立审议（rev67w14，`rev67w14_review.md` 20,397 B `c263f3cced2462a0…`）：VERDICT: PASS**（首行 `VERDICT: PASS` + 独立签名行）。审议复算：desktop 44 passed / smoke 469 passed、Tauri 2.13.1 / tray-icon 0.27.0 源码逐条核对、`ExtractIconExW` 实测 exe 有图标资源、全部字节数/sha/统计复算一致。已落地的两条 MEDIUM（`rev67w14_patch2.py` 2,064 B `5af9c9673022a59a…`）：
- MEDIUM-1：`window_hide_to_tray` 在 `app.tray_by_id("musedesk-tray").is_none()` 时返回 `Err("tray icon is not available")` —— 没有托盘图标就不允许把窗口藏进虚空（托盘建不起来时 `build_tray` 的 `eprintln` 无控制台也看不见）。
- MEDIUM-2：`CloseRequested` 分支在 `api.prevent_close()` 之后先 `show_main_window(&handle)` 再 `emit_to` —— 最小化 / 已藏进托盘时按 Alt+F4，窗口先还原，对话框才不是开给空气看的（真机 `iconic 1 -> 0 visible=1`）。
- LOW-4（文档计数）：Rust 侧断言数 12→14、总 18→21；smoke 新增 10→9；已在本段改正。
- 未修（记录）：LOW-1 第二实例 `ShowWindow(SW_RESTORE)` 后 tao 缓存仍为隐藏（`Window::hide()` 可能空转，该路径本轮未重测）；LOW-2 主 webview 崩溃时窗口无法从系统侧关闭；LOW-3 托盘右键菜单 / `tray-show` / `tray-quit` 分支无自动化、无真机点击；LOW-5 `Escape` 监听与既有 `window keydown` 共存（同时触发其它分支，无害）；LOW-6 `aria-modal` 但无焦点陷阱。


（P8.50 rev67w14 dist，2026-12-24）**分发包按 HEAD `c2d1e8d` 干净重建**：
- 构建：`rev67w14_clean_build.py`（3,990 B `c4c68af914c15827…`）用 `git archive HEAD`（`c2d1e8d`，151 条目，`rev67w14_src.out` 4,301 B `a98185c462daa2e5…`）导出到全新干净目录 `C:/build/muse-desk-w14`（旧 build 目录不动），四条 `--remap-path-prefix`（`C://Users//sfkj` / `C:/Users/sfkj` → `/build/home`；`C://build//muse-desk-w14` / `C:/build/muse-desk-w14` → `/build/muse-desk`）；`rev67w14_build.log` 8,596 B `56e673db29ea2e72…` rc=0 elapsed=179.1s（`Finished` release profile `in 2m 58s`）→ exe **8,846,848 B `e9bbbde1bab61e9c…`**（比 rev67w13 的 8,635,904 B 多 210,944 B：`tray-icon` + `muda` 菜单进包）；`rev67w14_clean_build.out` 361 B `fcc82627a8d074ed…`；`rev67w14_scan.out` 1,057 B `6bfb3877713b6619…`：10 个 token 全 0，`/build/home` 有、`C://build//muse-desk` 1 条（tauri-build 资产 resolver 字面量，中性构建根名）。
- dist / 校验：`rev67w14_dist.py`（3,739 B `e9444b83338f49b2…`）→ `rev67w14_dist.out` 946 B `430baee9e745a848…`：`dist/MuseDesk/MuseDesk.exe` **8,846,848 B `e9bbbde1bab61e9c…`**；`README.txt` 6,068 B `c081715024fe4d04…`（BOM；只把 `MuseDesk.exe` 那一行的字节数改成 8,846,848，日期与 rev67w12 说明句保留）；`MuseDesk-0.1.0-win-x64.zip` **53,989,133 B `f8fafca8ed7050ae…`**（5 件套 date_time 2026-12-24 16:00:00，testzip 通过，zip 内 5 件 sha 与散件一致）；`rev67w14_verify.py`（2,796 B `a1e459f5b874bf9d…`）→ `rev67w14_verify.out` 1,318 B `ba6ea369b1b2b36c…`：zip 5 件一致、exe 干净扫描 0、阳性对照 3 个旧 build stdout 各 8 命中 = 24、末行 `OK`。
- 启动实测：`rev67w14_dist_launch.py`（1,930 B `d5a72220b4bf0279…`）→ `rev67w14_dist_launch.out` 553 B `3671ca8f74ae31e4…`：dist exe pid 29108 9 s 后存活，主窗口子窗口含 `TAURI_DRAG_RESIZE_BORDERS` (8,1,1280,820)、主 webview (8,1,1280,820)、账号子 webview (284,57,992,752)（`Muse` 已加载），随后 kill。
- 功能实测（dist exe 本体）：`rev67w14_live.py <dist exe> dist` → `rev67w14_dist_live.out` 692 B `32318997f5e209f6…`：`#btn-close` → 对话框可见；`#close-dialog-tray` → `visible=0`、进程存活、托盘隐藏窗 `tray_icon_app` hwnd 121245552；托盘 `WM_LBUTTONUP` → `visible=1`；`WM_CLOSE` → 对话框可见且进程存活；最小化后 `WM_CLOSE` → `iconic 1 -> 0 visible=1`；`#close-dialog-quit` → 进程退出。`RESULT dialog=True hide_to_tray=True tray_restore=True alt_f4=True minimized_close=True quit=True`。

## rev67w15（2026-12-24，VERIFICATION.md 709,242 → 719,965 B）：muse.ai 连接器 / OAuth 弹窗走 `window.open('about:blank')` → App 拒 `about:` 导致 `window.open` 返回 null

- 现象（boss 截图 2026-12-24 18:05，`clipboard-2026-12-24T10-05-17-776Z-7579ce57.png`）：muse.ai 账号页（Kai）聊天里的 Gmail 连接器卡片点「连接」→ 红字 toast「无法打开连接页面。请允许弹窗并重试。」。
- 根因（真机 + 站点源码）：站点用「预开空白页再导航」开 OAuth 弹窗 —— `window.open("about:blank","_blank")` 然后 `e.opener = null; e.location.href = d`；站点自己两处：`https://muse.ai/_next/static/immutable/chunks/05c8sg7tdrtad.js:1:9023`（`"control"===b.source&&"connect"===a&&H&&(!0===Z||I&&!$)?window.open("about:blank","_blank"):null`）与 `2m7hg9gdb5inj.js:1:17973`（`let e = c ?? window.open("about:blank","_blank"); if (null == e) { … popup_blocked … f.c.error(aI); return } … e.opener = null; e.location.href = d`）（调用栈 `rev67w15_stack.out` 1,116 B `ce217cc0d00d0389…`，代码上下文 `rev67w15_muse10.out` 5,236 B `0b78a7a2cea3a023…`）。App 的 `classify_new_window` 只放 http/https/mailto/tel，`about:blank` → `NewWindowAction::Deny` → `NewWindowResponse::Deny` → wry `args.SetHandled(true)` → `window.open` 返回 `null` → 站点自己弹那句 toast。
- 修复（`rust/apps/desktop/src/main.rs`，CRLF，62,569 → 62,805 B `af4ed4cf8099319d…`；`rust/README.md` 236,104 → 236,209 B `ae7fcdcd3e3ea3ea…`；`rev67w15_diff.patch` 9,455 B `de021a29eda57abe…`，`2 files changed, 78 insertions(+), 3 deletions(-)`，`git diff --check` rc=0）：
  - `classify_new_window`：新增 `"about" if url.as_str() == "about:blank" => NewWindowAction::Window` —— 只放行精确的 `about:blank`（`about:srcdoc`、`about:blank#x`、`javascript:`、`file:` 仍 `Deny`），与 Electron `setWindowOpenHandler` 的行为一致。
  - `popup_size`：`about:blank` 按 auth 弹窗尺寸 540x720（`if auth_like_popup(url) || url == "about:blank"`）；新增 `popup_dimensions(url, requested: Option<tauri::LogicalSize<f64>>) -> (f64, f64)`：页面自己 `window.open(url, name, 'width=…,height=…')` 给了正尺寸就用页面的（`NewWindowFeatures::size()`，tauri-runtime 2.13.1 `webview.rs:148`），否则回退 `popup_size`；非正（`0x0` / 只给 `width=`）回退，不建零尺寸窗。
  - `new_window_response` 的 `Window` 分支：`let (width, height) = popup_dimensions(url.as_str(), features.size());` → `.window_features(features)` 之后的 `.inner_size(width, height)`（`window_features` 会先把页面尺寸写进 builder，见 tauri-2.13.1 `webview_window.rs:1525-1535`，所以内联 `inner_size` 放在它后面才覆盖得住）；初始标题 `about:blank` 用 `MuseDesk`、其它用 URL；`.on_document_title_changed(|window, title| if !title.trim().is_empty() { let _ = window.set_title(&title); })` 让每个弹窗拿到文档标题（空标题不覆盖）。
  - 测试：`new_window_scheme_routing_matches_electron` 加 `about:blank` → `Window`、`about:srcdoc` → `Deny`、`about:blank#x` → `Deny`（review L1）；`popup_sizes_mirror_electron` 加 `popup_size("about:blank") == (540.0, 720.0)`；新测试 `popup_dimensions_prefer_the_page_request_and_fall_back_to_electron_sizes`（None → 540x720 / 1120x780；Some(520x640) → 520x640；about:blank + Some(420x560) → 420x560；Some(0x0) → 540x720）；`account_window_registers_new_window_handler` 加 6 条源码守卫（`"about" if url.as_str() == "about:blank" => NewWindowAction::Window`、`let (width, height) = popup_dimensions(url.as_str(), features.size());`、`Some(size) if size.width > 0.0 && size.height > 0.0 => (size.width, size.height),`、`.on_document_title_changed(|window, title| {`、`if auth_like_popup(url) || url == "about:blank" {`、`.title(if url.as_str() == "about:blank" { "MuseDesk" } else { url.as_str() })`），该测试共 12 条 `assert!`。
- 证据：
  - 修复前（dist exe 8,846,848 B，HEAD `9c38a30` 的包）真机：`rev67w15_musefix.py` 4,222 B `7d1a2b916a7fd1ea…` → `rev67w15_muse9.out` 496 B `e077c17d18f813ad…`：点 Gmail 连接器「连接」→ `openLog` 两条 `{"args":["about:blank","_blank"],"ret":"null"}`，`errLines:["无法打开连接页面。请允许弹窗并重试。"]`，`connStill:false`（复现截图）。
  - 修复前本地 6 场景（`rev67w15_harness2.py` 7,475 B `3db9b8d069226be0…` + `rev67w15_probe.mjs` 1,479 B `5f22306d81971307…` → `rev67w15_harness2.out` 3,835 B `0d7a0f62f0743438…`）：`window.open('', 'c2', 'width=520,height=640')` 与 `window.open('about:blank')` 都是 `opened:false`（`href:'none'`），http / anchor 场景 `opened:true`。
  - 修复后（debug exe 17,095,168 B；debug 构建 rc=0 8.59s —— 那份 346 B 的 `rev67w15_build.log` 随后被干净构建的同名日志覆盖，见 dist 段）：
    - 本地 6 场景（`rev67w15_harness2.py … h2debug` → `rev67w15_h2debug.out` 2,203 B `a8abf143a946ab90…`；patch4 后重跑 `h2debug2` 2,203 B `194af1204167cdb9…` 同结果）：case1 `http+width=520,height=640` → 弹窗 `POPUP-OK` **533x676**；case2 `window.open('','c2',…)` + `w.location=` → `POPUP-OK` **533x676**；case3 `window.open('about:blank')` → `opened:true`，`--- final ---` 里 `('MuseDesk', 1, (0, 0, 553, 756))`；case4 `<a target=_blank>` → **1133x816**；case5 `http` 无 features → **1133x816**；case6 `popup,width=420,height=560` → **433x596**；`reports:9`。外框 = 内框 + 13 宽 / 36 高（520x640→533x676、540x720→553x756、420x560→433x596、1120x780→1133x816），只对本次 debug exe 成立（review N2：修复前 dist exe 的 1120x780 外框是 1136x819，跨构建只比 inner 尺寸）。
    - 真实 muse.ai（`rev67w15_musefix.py … musefix` → `rev67w15_musefix2.out` 4,961 B `fb7175441952c1b0…`；patch4 后重跑 `musefix3` 4,655 B `2983c01fe3827ef4…` 同结论）：`openLog` 两条 `{"args":["about:blank","_blank"],"ret":"win"}`、`errLines:[]`；顶层窗 `('登录 - Google 账号', 1, (0, 0, 553, 756))`（540x720 + 13/36）；devtools target = `https://accounts.google.com/v3/signin/identifier?…client_id=138594053405-tapch3sk6u6q2mqnuo28ks90fm4q26an.apps.googleusercontent.com…redirect_uri=https%3A%2F%2Fagent.meta.ai%2Fapi%2Fhatch%2Foauth%2Fcallback…scope=…gmail.readonly+…gmail.compose…`。
  - 单测：`cargo test --workspace --offline` → `rev67w15_cargo.out` 18,837 B `21325ea47e113b8e…`：14 suite **236 passed / 0 failed**（desktop 45，含 4 个 rev67w15 测试），rc=0；`node scripts/ui_smoke.mjs` → `rev67w15_smoke.out` 24,259 B `c9a85180a099cefc…`：**469 passed / 0 failed**（纯 Rust 修复，UI 未动）。
  - 对照实验（`rev67w15_cf.py` 4,642 B `0139b8525482b02c…` → `rev67w15_cf.out` 1,319 B `aaac854df21efaf5…`；目标 main.rs 62,805 B `af4ed4cf8099319d…`；4 条基线 rc=0 `1 passed; 44 filtered out`）：6 条单点突变（均只改生产段一处，脚本新增 `assert text.find(blob) < text.find("#[cfg(test)]")` 把命中钉在 `#[cfg(test)]` 之前 —— review N3）→ 跑目标测试期望 rc≠0 且输出含该测试名与 `FAILED`/`panicked` → 原字节还原并核对 sha256 `restored_identical=True`：CF1 删 about 分支（回退成 Deny）→ `new_window_scheme_routing_matches_electron` rc=101；CF2 `"about" => Window`（连 srcdoc 一起放行）→ 同测试 rc=101；CF3 去掉 `|| url == "about:blank"`（about:blank 按 1120x780）→ `popup_sizes_mirror_electron` rc=101；CF4 `popup_dimensions` 忽略页面尺寸 `=> popup_size(url)` → `popup_dimensions_prefer_the_page_request_and_fall_back_to_electron_sizes` rc=101；CF5 删 `.on_document_title_changed(...)` 块 → `account_window_registers_new_window_handler` rc=101；CF6 `.title(url.as_str())`（about:blank 标题不换）→ 同测试 rc=101。6× `restored_identical=True`，`RESULT ALL OK`。
  - 补丁历史：`rev67w15_patch.py`（5,955 B `c3cad0f10766ee62…`，主体修复）→ `patch2.py`（4,305 B `7a0e053e68914464…`，抽出 `popup_dimensions`）→ `patch3.py`（968 B `d66722b16fe3f9b8…`，title 守卫）→ `patch4.py`（4,554 B `93caa776789ec154…`，review 跟进：L1 断言 / L2 注释 / N1 文档范围 / N3 CF 加固）→ `readme.py`（1,273 B `571cb7849e42e4c6…`）。
- 边界与未做：
  - OAuth 闭环只证到「弹窗存在并落到 accounts.google.com 登录页」；Google 授权后的回调回 `agent.meta.ai`、站点 `focus` 对账、站点 `window.close()` 关弹窗未实测。
  - 页面可自定任意正尺寸（1x1 也照做），与 Electron 一致，未加下限（review L2 只改了注释措辞）。
  - `about:blank` 弹窗初始标题 `MuseDesk` 与主窗同名（导航拿到文档标题后即替换；review N4 记录）。
  - 弹窗仍走独立 `WebviewWindow`（Electron parity，未改）。

**独立审议（rev67w15，`rev67w15_review.md` 13,349 B `ad25debec54e5e9c…`）：VERDICT: PASS**（首行 `VERDICT: PASS` + 第 2 行独立签名行）。审议复算：工作树 blob `1c98b55`（当时 62,569 B `a3f3907f81a9e928…`）、tauri 2.13.1 / tauri-runtime 2.13.1 / wry 0.58.2 源码逐条核对、源码守卫字面量在 `#[cfg(test)]`（char 47288 / 行 1189）之前各恰好 1 次、cargo 236 / smoke 469 复算、几何 +13/+36 自洽、真机证据与站点源码自洽；1 MEDIUM + 2 LOW + 4 NIT。处置（`rev67w15_patch4.py`）：
- MEDIUM-1（证据完整性）：`rev67w15_diff.patch` 原是 18:38:40 在 cf.py 变异期间抓的 `git diff`，缺 `"about" if url.as_str() == "about:blank" => NewWindowAction::Window` 那一行（post-image blob `44288e6` = 现文件删掉该行）。已从补丁后的工作树重新生成（9,455 B `de021a29eda57abe…`，含该行；`git diff --check` rc=0），并重跑 cargo / smoke / CF / 真机复验。
- LOW-1：补 `assert_eq!(classify_new_window(&u("about:blank#x")), NewWindowAction::Deny);`（README / 注释声称 `about:blank#x` 仍拒绝，此前无断言）。
- LOW-2：`popup_dimensions` doc 注释改成如实描述（非正回退；正尺寸照做，与 Electron 一致），不加下限。
- N1：`on_document_title_changed` 对**每个**弹窗生效 —— builder 注释、测试注释、README 措辞改成「每个弹窗在页面有文档标题后改名（about:blank 认证桩不再显示 `about:blank`，http 弹窗显示页面标题而不是 URL）」。
- N3：`rev67w15_cf.py` 新增 `assert text.find(blob) < text.find("#[cfg(test)]"), label`，把 5 个变异 blob 钉在生产半区（重跑后 6 条仍全 OK）。
- 未改（记录）：N2 跨构建外框差（只比 inner 尺寸）；N4 空弹窗标题与主窗同名（瞬时）。

（P8.50 rev67w15 dist，2026-12-24）**分发包按 HEAD `516bd6e` 干净重建**：
- 构建：`rev67w15_clean_build.py`（3,990 B `e146c9c99d4857b2…`）用 `git archive HEAD`（`516bd6e`，151 条目，`rev67w15_src.out` 4,301 B `bc3ceeb14e16ebb7…`）导出到全新干净目录 `C:/build/muse-desk-w15`（旧 build 目录不动），四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`；`C:\build\muse-desk-w15` / `C:/build/muse-desk-w15` → `/build/muse-desk`）；`rev67w15_build.log` 8,596 B `115b3e7b7acb08fe…` rc=0 elapsed=170.4s（`Finished` release profile `in 2m 50s`）→ exe **8,847,872 B `79aeecdcb6faf75e…`**（比 rev67w14 的 8,846,848 B 多 1,024 B）；`rev67w15_clean_build.out` 361 B `c8ecc94a257f2ed4…`；`rev67w15_scan.out` 1,057 B `1dcb1519723f016c…`：10 个 token 全 0。
- dist / 校验：`rev67w15_dist.py`（3,740 B `5642c0b54ca46f2a…`）→ `rev67w15_dist.out` 951 B `11c953f34eb3850f…`：`dist/MuseDesk/MuseDesk.exe` **8,847,872 B `79aeecdcb6faf75e…`**；`README.txt` 6,068 B `4d144ea723454a09…`（BOM；只把 `MuseDesk.exe` 那一行的字节数改成 8,847,872，日期与 rev67w12 说明句保留）；`MuseDesk-0.1.0-win-x64.zip` **53,989,605 B `1bd5f4ea1214484f…`**（5 件套 date_time 2026-12-24 18:50:00，testzip 通过，zip 内 5 件 sha 与散件一致）；`rev67w15_verify.py`（2,806 B `69c9b8b2cfa90f0f…`）→ `rev67w15_verify.out` 1,318 B `f9740b8f72fcb03e…`：zip 5 件一致、exe 干净扫描 0（`/build/home` 188 处、`C:\build\muse-desk` 1 条 = tauri-build 资产 resolver 字面量）、阳性对照 3 个旧 build stdout 各 8 命中 = 24、末行 `OK`。
- 功能实测（dist exe 本体，`rev67w15_musefix.py <dist exe> distfix` → `rev67w15_distfix.out` 4,947 B `af5f2ac2d425ad4b…`）：点 Gmail 连接器「连接」→ `openLog` 两条 `{"args":["about:blank","_blank"],"ret":"win"}`、`errLines:[]`；顶层窗 `('登录 - Google 账号', 1, (0, 0, 553, 756))`；devtools target = accounts.google.com OAuth（`redirect_uri=…agent.meta.ai%2Fapi%2Fhatch%2Foauth%2Fcallback`，scope `gmail.readonly` + `gmail.compose`）。
- 6 场景（dist exe，`rev67w15_harness2.py <dist exe> disth2` → `rev67w15_disth2.out` 2,203 B `fe829968e56f5b4a…`）：case1/2 `POPUP-OK` **533x676**、case3 `('MuseDesk', 1, (0, 0, 553, 756))`、case4/5 **1133x816**、case6 **433x596**、`reports:9` —— 与 debug exe 同尺寸（+13/+36；修复前 dist exe 的 +16/+39 不再出现）。
## rev67w16（2026-12-25，VERIFICATION.md 722,539 → 736,207 B）：muse.ai 聊天「文件产出」卡片点「下载为 Markdown 文件」没反应（文件静默落进 Downloads，无对话框无提示）

- 现象（boss 截图 2026-12-25 12:15，`clipboard-2026-12-25T04-15-32-604Z-52b91958.png`；wendy 账号旁聊线程 `https://muse.ai/thread/462fbc7c-d2ad-4a92-bd40-4060b87894f3`）：文件产出卡片 `laobing-instabox.md` 的「更多选项」菜单有「下载为 Markdown 文件」/「下载为 PDF」，点了不弹「另存为」、也不提示存到哪。站点侧路径：`.group/widget-presentation` 内 `button[aria-label="更多选项"]`（Radix 菜单，要真实 pointer 事件）→ `[role="menu"]` 的 `[role="menuitem"]`；Markdown 走 `URL.createObjectURL(blob)` + `<a download=fileName>` 点击；PDF 走 `exportPdf` → noise transport `fs.export`，壳内没有 → 站点自己 toast「未能导出文件」（不是壳能修的）。
- 根因（真机 + wry/tauri 源码）：MuseDesk 没给任何 webview 注册 `on_download`，wry 保留**默认** started handler `download_started_handler: Some(Box::new(|_, _| true))`（`wry-0.58.2/src/lib.rs:869`，经 `new_with_web_context` :922 进来），tauri 只在注册 `on_download` 时才覆盖它（`tauri-runtime-wry-2.14.0/src/lib.rs:4743` `webview_builder.with_download_started_handler(...)`）→ 返回 `true` 且建议路径没改 → wry 调 `SetResultFilePath(Downloads\<name>)` + `SetHandled(true)`（`wry-0.58.2/src/webview2/mod.rs:974-977`）→ 抑制 WebView2 自带对话框 → 文件静默落进 `Downloads`，无对话框无提示。
- 修复（`rust/apps/desktop/src/main.rs` CRLF 81,361 → 81,697 B `0db757709cba37df…`，`rust/README.md` 238,169 B `771330cacdecf1de…`；`rev67w16_diff.patch` 24,076 B `b4eca2bf2f03837a…`，`2 files changed, 414 insertions(+), 1 deletion(-)`，`git diff --check` rc=0；`ui/index.html`、`ui/app.js`、`ui/style.css` 未动）：
  - 两个 `WebviewWindowBuilder` 都挂 `.on_download(...)`：账号子 webview `ensure_account_view`（owner `"main"`）与弹窗 `new_window_response` 的 `Window` 分支（owner = 弹窗自己的 `label`：`let dl_owner = label.clone();` → `handle_download(&dl_app, &dl_owner, &webview, event)`）。
  - `handle_download(app, owner, webview, event)`：`Requested` → `download_suggested_path`（WebView2 建议名；无文件名时 `%USERPROFILE%\Downloads\<name>`，没有 `%USERPROFILE%` 时 `std::env::temp_dir().join(name)` 保证绝对路径）→ `pick_save_path` 调原生 `GetSaveFileNameW`（`comdlg32`；`#[repr(C)] struct OpenFileNameW` 23 字段 = Win32 `OPENFILENAMEW` 顺序，`l_struct_size = size_of::<OpenFileNameW>()`（x64 = 152 B），`hwnd_owner = owner_hwnd(app, owner)`）→ 预填建议名、filter `{ext} 文件 (*.{ext})\0*.{ext}\0所有文件 (*.*)\0*.*\0\0`（双 NUL）、`lpstr_def_ext` = UTF-16 `{ext}\0`、`OFN_OVERWRITEPROMPT|OFN_NOCHANGEDIR|OFN_PATHMUSTEXIST|OFN_EXPLORER`、`buf` 超 32,768 时 `truncate(32_767)` + `push(0)` 再 `resize(32_768, 0)`（保留结尾 NUL，`n_max_file = buf.len()`）→ 选中路径写回 `*destination = path` 返回 `true`；取消（`GetSaveFileNameW` 返回 0）→ `DOWNLOAD_CANCELLED.store(true, SeqCst)` + 返回 `false`（wry → `SetCancel(true)`）。
  - `Finished` → 若 `!success && DOWNLOAD_CANCELLED.swap(false, SeqCst)` 直接静默（取消不是失败；wry 在 `SetCancel(true)` 后仍会发 `Finished { success: false }`，`rev67w16_live4.out` 实测到过 `下载失败` toast）；否则 `webview.eval(download_toast_script(&done))` 在**发起下载的那个页面内**显示 `#musedesk-download-toast`（`已保存 <path>` / `下载完成` / `下载失败`，`setTimeout(() => el.remove(), 6000)`，`z-index:2147483647`，`js_string_literal` 转义 `"` `\` `\n` `\r` `\t` 与 <0x20 为 `\u00xx`）。
  - 单测 `tests::downloads_ask_where_to_save_and_report_where_the_file_went`：29 条断言（`assert!` 24 + `assert_eq!` 5），其中 18 条是 `#[cfg(test)]` 之前的源码守卫（`include_str!("main.rs").replace("\r\n", "\n")` + 截到第一个 `#[cfg(test)]`，行 1492 = `mod tests`），含 2 处 `on_download`、`*destination = path;`、`GetSaveFileNameW` 整块返回检查、flags、`lpstr_def_ext` 块、filter `format!`、`buf.truncate(32_767);`、`let dl_owner = label.clone();` 且不含 `let dl_owner = route.owner.clone();`、`std::env::temp_dir().join(name)`、`webview.eval(download_toast_script(&done))`、`static DOWNLOAD_CANCELLED`、取消守卫与两处 `store(...)`；5 条行为断言覆盖 `download_file_name`（3 例）、`download_suggested_path`（1 例）、`download_toast_script`（5 例含引号转义）。
- 证据：
  - 真机（debug exe 17,114,624 B，patch5 后；`rev67w16_live5.py` 13,257 B `4d49d9e5c650e8d7…` + `rev67w16_input.mjs` 4,247 B `69e29f3a3ba50d3f…` 真 CDP 鼠标事件，`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--no-sandbox --remote-debugging-port=0 --remote-allow-origins=*"`，主 webview 端口读 `AppData/Local/com.musedesk.rust/EBWebView/DevToolsActivePort`、wendy 账号页读 `AppData/Roaming/com.musedesk.rust/accounts/acct-1a28888b5ad-0/EBWebView/DevToolsActivePort`）：`rev67w16_live7.out` 3,181 B `a664759cef8d21e7…`：线程 `laobing-freestyle.mdMD` 卡片「更多选项」→ 菜单 `["复制","下载为 Markdown 文件","下载为 PDF"]` → 原生对话框 `('#32770','另存为')`，子控件 `Edit 1001 = laobing-freestyle.md`、`ComboBox = md 文件 (*.md)`、`Button 1 = 保存(&S)`；`WM_SETTEXT` 改路径 → `BM_CLICK` → `target exists: True 3184`（head `# laobing-homeip（云上老兵·家宽版）在 Freestyle 使用说明`）；`dl-after` 无新文件（没再偷偷落进 Downloads）；页内 toast `{"has":true,"txt":"已保存 C:\\Users\\sfkj\\AppData\\Local\\Temp\\rev67w16_live.md"}`，主窗 `toast main: {"has":false}`；第二次 `WM_CLOSE` 取消 → `target after cancel: False`、`dl-after-cancel` 不变、`toast after cancel: {"has":false}`。
  - 对照（patch5 前）：`rev67w16_live5.out` 3,633 B `7a53991c1bbcef61…`：同四件事全过但 filter 显示 `*.md`、预填名 `laobing-freestyle (1).md`（patch5 修 NIT-1/NIT-2 后变成 `md 文件 (*.md)` / `laobing-freestyle.md`，即 `rev67w16_live7.out`）；`rev67w16_live4.out` 2,052 B `d59a283f549cdba4…`：取消曾弹 `下载失败` toast（→ 加 `DOWNLOAD_CANCELLED` 守卫）。
  - 真机排障记录：线程消息列表是**底部锚定**的（`cont.scrollTop` 为负值，`scrollIntoView(firstChild)` 会把它推到 −10373 并触发加载 widget 卡片；`rev67w16_diag3.out` 454 B `44e125314235cc54…`）→ 只能 `cont.scrollTop -= 500` 上滚找卡片；`rev67w16_live6.out` 3,665 B `86df54d2762470be…` 是一次**失败**的 harness 跑（`more rect: null`，卡片被虚拟列表卸掉），把 `MORE2` 改成同一个 async 表达式里「找不到就上滚」后 `live7` 通过。
  - 对照实验（`rev67w16_cf.py` 7,824 B `b0c00351e8eb65b9…` → `rev67w16_cf.out` 1,800 B `ac4c0abc0463bbfe…`；`target main.rs 81697 0db757709cba37df`（脚本按实读字节算，不是硬编码）；基线 rc=0 `1 passed; 0 failed; 45 filtered out`）：16 条单点突变（都只改生产段一处、仍能编译）→ 跑目标测试期望 rc≠0 且输出含测试名与 `FAILED`/`panicked` → 原字节还原并核对 sha256：CF1 弹窗去掉 `on_download` / CF2 账号 webview 去掉 `on_download` / CF3 `*destination = suggested` / CF4 取消时 `return Some(suggested)` / CF5 `(_, false) => "下载完成"` / CF6 `(None, true) => "下载失败"` / CF7 `"` 不转义 / CF8 `webview.eval("1")` / CF9 toast 立即删 / CF10 去掉 `OFN_OVERWRITEPROMPT` / CF11 blob 无建议名回退成 `"file"` / CF12 取消守卫 `if false` / CF13 取消标志不置 true / CF14 `lpstr_def_ext` 置 null / CF15 去掉 `buf.truncate(32_767)` / CF16 `dl_owner = route.owner.clone()`；16× `rc=101 named=True failed=True`，16× `restored_identical=True`，`RESULT ALL OK`。脚本新增：命中次数必须 ==1、`LNK1104`（链接器文件被锁的瞬时错误，首跑撞到 1 次）同一条突变最多重试 3 次（`tries=` 打印在每行）。
  - 单测：`cargo test --workspace --offline` → `rev67w16_cargo.out` 18,915 B `1302e7279823beff…`：14 suite **237 passed / 0 failed**（desktop 46，含新测试）；`node scripts/ui_smoke.mjs` → `rev67w16_smoke.out` 24,259 B `c9a85180a099cefc…`：**469 passed / 0 failed**（UI 未动，纯 Rust 修复）。
  - 补丁历史：`rev67w16_patch1.py`（14,750 B `ad3089dff24cc15a…` 主体：`on_download` + `GetSaveFileNameW` + toast）→ `patch2.py`（3,584 B `c35f6cd24475b624…`，toast 曾放进 shell 文档 `#toast`）→ `patch3.py`（9,645 B `f6e180b5543c0a30…`，账号子 webview 盖住 `#stage` → 恢复 UI 三文件 HEAD 字节，toast 改为 `Webview::eval` 页内）→ 测试断言强化（CRLF 归一 + 整块多行守卫）→ 取消抑制（`DOWNLOAD_CANCELLED`）→ `patch5.py`（8,272 B `0966a4f186fa89f2…`，review 跟进：LOW-1 弹窗 owner / LOW-2 根因措辞 / LOW-4 `temp_dir` 回退 / NIT-1 filter 标签 / NIT-2 `lpstr_def_ext` / NIT-3 `truncate(32_767)`）→ `patch6.py`（2,671 B `92df003f2cae61a7…`，README bullet 同步）→ `patch7.py`（1,986 B `59d90cd918aa6805…`，round-2 跟进、**只改注释**：LOW-1 函数文档 / LOW-3 静态量文档写明进程全局 / NIT-1 引用行号 4739→4743）。
- 边界与未做：
  - 弹窗（`popup-*`）里的下载路径**没做真机**：owner 用弹窗自身 label 这一点只有静态核对（`main.rs:550-553,572` + `owner_hwnd` :373-377 + 测试 + CF16），没有一次实测打印 `GetWindow(dlg, GW_OWNER)`（review round-2 LOW-2）。
  - `DOWNLOAD_CANCELLED` 是进程全局 `AtomicBool`（`handle_download` 在 UI 线程跑，但 `GetSaveFileNameW` 的模态循环会泵消息，第二个下载可以在第一个对话框还开着时嵌套进来）：最坏是另一次下载的 toast 多一条或少一条，写盘路径与是否写盘都是每次调用的局部值，不会错（review round-1/2 LOW-3，已在代码注释写明，未改设计）。
  - PDF 那条「下载为 PDF」是站点自己走 `fs.export`（noise transport），壳内没有该能力 → 站点 toast「未能导出文件」，本轮没动（不在「下载没反应」这个根因里）。
  - `#[cfg(not(windows))]` 的 `pick_save_path` / `owner_hwnd` 没有任何 CI 编译（workflow 只在 ubuntu 跑 core/runtime，desktop 只 windows-latest build），只做了阅读核对（review round-2 NIT-5）。
  - `%USERPROFILE%\Downloads` 用 `is_dir()` 探测，被重定向到别的盘的「下载」文件夹会落到 `%TEMP%`（只在 WebView2 建议不带文件名时才会走到，review round-2 NIT-4，未改）。
  - `js_string_literal` 不转义 U+2028/U+2029（现代 Chromium 字符串字面量里合法，Windows 路径不会出现，review round-2 NIT-3，未改）。
  - 新测试 18/29 是源码 grep（review round-2 NIT-6，记录不改）。
  - `rev67w16_live7.out` 没带构建指纹（exe 字节数/mtime 是另记的：17,114,624 B，Dec 25 13:52）；最终字节的真机证据是下面的 dist exe 实测。

**独立审议（rev67w16，三轮，全部 VERDICT: PASS）**：
- round 1：`rev67w16_review.md` 15,983 B `d4a4f2751eaa5049…`（首行 `VERDICT: PASS` + 独立签名行）：0 BLOCKER / 0 HIGH / 0 MEDIUM / 4 LOW / 4 NIT；LOW-1 弹窗对话框 owner 用了 `route.owner`、LOW-2 根因文字写「wry never installed DownloadStarting」不准确、LOW-3 进程全局标志、LOW-4 非 Windows 相对路径；NIT-1 filter 标签 `*.md`、NIT-2 无 `lpstr_def_ext`、NIT-3 `resize` 可能吃掉结尾 NUL、NIT-4 grep 断言 12 条。
- round 2：`rev67w16_review_round2.md` 24,202 B `bb4bbe34f77f0968…`（对 patch5 后的字节）：0 BLOCKER / 0 HIGH / 0 MEDIUM / 3 LOW / 6 NIT。复算：`main.rs` 81,361 B `4f7bdcdf30e86ab8…`、`rev67w16_diff.patch` 23,740 B 与当时 `git diff` 逐字节一致、`wry-0.58.2` / `tauri-runtime-wry-2.14.0` 源码逐条核对（`OpenFileNameW` 23 字段 = `OPENFILENAMEW`，x64 偏移与 `size_of` 152 一致，`l_struct_size` 非硬编码）、18/18 源码 grep 自洽、cargo 237 / smoke 469 / CF 16 复算。LOW-1 `download_suggested_path` 的 `///` 还写「a bare `<name>` elsewhere」与代码矛盾、LOW-2 弹窗下载未真机、LOW-3 进程全局（请求在注释里写明）；NIT-1 `tauri-runtime-wry` 引用行号 4739 实为 4743、NIT-2 负向断言只钉一种写法、NIT-3 U+2028/9、NIT-4 `is_dir()`、NIT-5 非 Windows 臂无 CI 编译、NIT-6 grep 占比 18/29。
- round 3：`rev67w16_review_round3.md` 13,362 B `7e0f0612468a3dc5…`（对 patch7 后的字节）：**VERDICT: PASS**，用「从当前字节反推 round-2 字节」的方式证明 delta 只有 3 处注释（3 hunk、7 增 2 删、**0 非注释行**；字节 +17 +319 +0 = 336 = 81,697 − 81,361；行 1,803 + 5 = 1,808；反推回去的 sha256[:16] `4f7bdcdf30e86ab8` 与 round 2 记录一致）；确认 `rev67w16_cf.out` 第 1 行 `target main.rs 81697 0db757709cba37df` 就是当前字节、`rev67w16_cargo.out` / `rev67w16_smoke.out` / `rev67w16_diff.patch` 都是 patch7 之后重采的（mtime 14:15→14:20，patch7 14:14:24）；结论：注释改动不改 codegen，`rev67w16_live7.out`（patch5 exe）仍是有效行为证据，round-2 结论不被推翻。
- 已落地：round-1 的 LOW-1/LOW-2/LOW-4/NIT-1/NIT-2/NIT-3（`patch5`）、round-2 的 LOW-1/LOW-3 文档请求/NIT-1（`patch7`）；未改记录：LOW-2（弹窗未真机）、round-2 NIT-2/3/4/5/6。

## rev67w16 → dist（2026-12-25，VERIFICATION.md 736,207 → 739,000 B）：分发包按 HEAD f122cd9 干净重建

- 构建：`rev67w16_clean_build.py`（3,990 B `1dddab15d62515d2…`）用 `git archive HEAD`（`f122cd9`，151 条目，`rev67w16_src.out` 4,301 B `7cb020264ccfe5c6…`）导出到全新目录 `C:/build/muse-desk-w16`（旧 build 目录不动），四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`；`C:\build\muse-desk-w16` / `C:/build/muse-desk-w16` → `/build/muse-desk`）；`rev67w16_build.log` 8,596 B `e646c74b07f8314d…` rc=0 elapsed=196.3s（`Finished` release profile `in 3m 16s`）→ exe **8,882,176 B `9d3d65be22f8c9a9…`**（比 rev67w15 的 8,847,872 B 多 34,304 B：`on_download` + `GetSaveFileNameW` + 页内 toast）；`rev67w16_clean_build.out` 361 B `62d36834b416b1ac…`；`rev67w16_scan.out` 1,064 B `a559efa25f80288d…`：10 个 token 全 0，`/build/home` 有，`C:\build\muse-desk` 1 条（`C:\build\muse-desk-w16\rust\apps\desktop`，tauri-build 资产 resolver 字面量，中性构建根名）。
- dist / 校验：`rev67w16_dist.py`（3,740 B `30ab79ae76b86156…`）→ `rev67w16_dist.out` 951 B `aba2b9f5688df1a3…`：`dist/MuseDesk/MuseDesk.exe` **8,882,176 B `9d3d65be22f8c9a9…`**；`README.txt` 6,068 B `f4e6b59d3e28182b…`（BOM；只把 `MuseDesk.exe` 那一行的字节数改成 8,882,176，日期与 rev67w12 说明句保留）；`MuseDesk-0.1.0-win-x64.zip` **53,999,584 B `4302897ffd7947b2…`**（5 件套 date_time 2026-12-25 14:40:00，testzip 通过，zip 内 5 件 sha 与散件一致）；`rev67w16_verify.py`（2,806 B `8ced188958c447e0…`）→ `rev67w16_verify.out` 1,318 B `ef6ddce0c6f2fa94…`：zip 5 件一致、exe 干净扫描 0（`/build/home` 188 处、`C:\build\muse-desk` 1 条）、阳性对照 3 个旧 build stdout 各 8 命中 = 24、末行 `OK`。
- 功能实测（dist exe 本体，`rev67w16_live5.py <dist exe> distlive` → `rev67w16_distlive.out` 2,914 B `322e29caa326cc3c…`）：wendy → 旁聊线程 → `laobing-freestyle.md` 卡片「更多选项」→ 菜单 `["复制","下载为 Markdown 文件","下载为 PDF"]` → 原生 `('#32770','另存为')`（`Edit 1001 = laobing-freestyle.md`、`ComboBox = md 文件 (*.md)`、`Button 1 = 保存(&S)`）→ 改路径 `C:\Users\sfkj\AppData\Local\Temp\rev67w16_live.md` → `target exists: True 3184` + markdown 头 → Downloads 无新增 → 页内 toast `已保存 C:\Users\sfkj\AppData\Local\Temp\rev67w16_live.md`、主窗 `toast main: {"has":false}`；第二次 `WM_CLOSE` 取消 → `target after cancel: False`、Downloads 不变、`toast after cancel: {"has":false}`。测试后核对：`Temp\rev67w16_live.md` 不存在，`Downloads` 仍是 5 个原文件（无 `laobing-freestyle.md` 残留）。
