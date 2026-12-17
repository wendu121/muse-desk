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
