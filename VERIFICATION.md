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
